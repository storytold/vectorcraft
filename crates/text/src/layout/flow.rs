use super::bidi::{is_rtl, para_bidi_with, visual_order};
use super::breaking::{
    CustomGap, KinsokuRules, Metrics, PUSH_IN_SQUEEZE, Pen, break_line_with_mojikumi, candidates, closes, drawn_after_tab, drawn_width,
    first_word_width, hangs, largest_em, leader_outline, optical_hangs, optical_hangs_rtl, optical_punct, optical_share, roman_share, tab_advance,
    word_width,
};
use super::region::Region;
use super::vertical::{
    EM_CENTER, MojikumiRules, align_share, align_shift, compress_punctuation, dot_quarter, em_along, halve_punctuation, punct_half,
    space_japanese_and_latin,
};
use super::{
    Affine, BidiInfo, Burasagari, CharStyle, Ctx, EPS, FirstBaselineMeasure, Flex, Justify, KinsokuShoriType, LeadingModel, LineFit, LineInfo,
    ListMarker, ParaStyle, Params, Point, Punct, Range, SGlyph, SingleWordJustify, TextObject, VerticalAlign, apply_desired, cap_x_heights, compose,
    fit_line, hyphen_glyph, is_cjk, is_word_space, kashida, mark_word_ends, style_metrics,
};
use crate::justify::{flex_within, is_format_control};
use crate::shape::{
    Turn, hyphen_source, keep_inseparable_pairs, keep_inseparable_sequences, keep_korean_words, repeat_base, repeated_char, shape_range,
};
use std::cell::Cell;

mod mojikumi;

/// Does paragraph `para` push characters in (Kinsoku Shori Type Push In First or Push Out First,
/// with kinsoku on)?
fn pushes_in(para: &ParaStyle) -> bool {
    !KinsokuRules::of(para).is_none() && para.kinsoku_type != KinsokuShoriType::PushOutOnly
}

/// May paragraph `para` push one of glyphs `sg` in onto a line: does it push characters in, and
/// hold a character its kinsoku rules keep off a line's start or end?
pub(super) fn may_push_in(para: &ParaStyle, sg: &[SGlyph]) -> bool {
    let kinsoku = KinsokuRules::of(para);
    pushes_in(para) && sg.iter().any(|g| kinsoku.cannot_start(g.ch) || kinsoku.cannot_end(g.ch))
}

/// Paragraphs longer than this (glyphs) are always broken line by line.
const MAX_COMPOSE_GLYPHS: usize = 200_000;

/// The share of an em the every-line composer counts as the room each CJK gap of a justified line
/// takes, for a paragraph whose Mojikumi preset gives gaps a range: VectorCraft's own amount.
const CJK_SPREAD: f64 = 0.25;

/// The widths tried, halving the difference each time, for the longest break of a line placed again
/// at its own metrics in more room than it was broken in ([`place_flow_line`]).
const REFIT_STEPS: usize = 24;

/// Whether every line of area type in `regions` is as wide however tall it is and wherever it is set:
/// rectangular cells without text wrap.
fn constant_width(regions: Option<&[Region]>) -> bool {
    regions.is_some_and(|r| r.iter().all(|r| (r.rect || r.polys.is_empty()) && r.wraps.is_empty()))
}

/// Whether the lines of `t` in a frame that isn't a rectangle are measured by their cap height
/// ([`Pen::measure_caps`]) whether or not they are its file's. A column of vertical type has no cap
/// height along its frame: it is measured across its full width.
fn measures_caps(t: &TextObject) -> bool {
    t.cap_height_lines && !t.vertical
}

/// Whether how far the inline graphics of `t` reach ([`Metrics::art`]) decides where a line goes in
/// `regions`: some cell is shaped, without wrap objects, and its lines are measured by their cap
/// height, or may be because its file's lines are. Elsewhere a line has room for its full ascent and
/// descent, which hold its graphics.
fn measures_art(t: &TextObject, regions: Option<&[Region]>) -> bool {
    (measures_caps(t) || (t.source_lines.is_some() && !t.vertical))
        && regions.is_some_and(|r| r.iter().any(|r| !r.rect && !r.polys.is_empty() && r.wraps.is_empty()))
}

/// Let the inline graphics of `sg` not decide where a line goes ([`measures_art`]).
fn clear_art(sg: &mut [SGlyph]) {
    for graphic in sg.iter_mut().filter_map(|glyph| glyph.inline.as_mut()) {
        (graphic.reach, graphic.align) = ((0.0, 0.0), 0.0);
    }
}

/// Let the heights of the letters of `sg`'s fonts decide where a cell's first line goes only when
/// `measure`, the first baseline's, is by them.
fn measure_letters(measure: FirstBaselineMeasure, sg: &mut [SGlyph]) {
    if measure == FirstBaselineMeasure::Font {
        for glyph in sg {
            (glyph.d_top, glyph.box_top) = (0.0, 0.0);
        }
    }
}

/// The metrics of a line without characters, of leading `lead`, in the style at byte `at`. They hold
/// the heights of its font's letters when `measure`, the first baseline's, is by them.
fn empty_line(cx: &Ctx<'_>, at: usize, lead: f64, measure: FirstBaselineMeasure) -> Metrics {
    let (face, style) = (cx.face_at(at), cx.style_at(at));
    let (asc, desc, _) = style_metrics(face.as_deref(), style);
    let (cap, xh) = cap_x_heights(face.as_deref(), style);
    let em_top = |top: f64| top * style.size * style.v_scale / 100.0;
    let top = em_top(face.as_ref().map_or(EM_CENTER, |face| face.ideographic_centre()) + 0.5);
    let (d_top, box_top) = match (measure, face) {
        (FirstBaselineMeasure::Font, _) => (0.0, 0.0),
        (FirstBaselineMeasure::Letters, None) => (asc, top),
        (FirstBaselineMeasure::Letters, Some(face)) => {
            let heights = face.letter_heights();
            (em_top(heights.d_top), em_top(heights.box_top))
        }
    };
    Metrics { asc, desc, lead, cap, xh, top, d_top, box_top, art: (0.0, 0.0) }
}

/// Set how Character Alignment moves the inline graphics of `sg` ([`crate::shape::InlineBox::align`]).
fn align_art(cx: &Ctx<'_>, sg: &mut [SGlyph]) {
    for glyph in sg.iter_mut().filter(|glyph| glyph.inline.is_some()) {
        let share = align_share(glyph, cx.style_at(glyph.byte).char_align, cx.vertical);
        if let Some(graphic) = &mut glyph.inline {
            graphic.align = share;
        }
    }
}

/// Advance removed at the start of the current line. A custom gap can add space instead.
/// `before` is the gap between `glyph` and the character before it, when the paragraph's Mojikumi
/// controls it: a mark that no rule for the line's start applies to gets back the space the gap took
/// off it. `vertical`: the line is a column of vertical type ([`punct_half`]).
fn line_start_credit(para: &ParaStyle, glyph: &SGlyph, before: Option<mojikumi::PairSpacing>, rtl: bool, vertical: bool) -> f64 {
    if rtl {
        return 0.0;
    }
    if let Some(credit) = para.mojikumi_set.as_ref().and_then(|set| mojikumi::start_credit(set, glyph, vertical)) {
        return credit;
    }
    // What is left of the bracket's own space: the character before it can have taken some of it off.
    let half = MojikumiRules::of(para.mojikumi).flush_start.then(|| punct_half(glyph, Punct::Opening, vertical)).flatten();
    let own_lead = before.and_then(|gap| gap.own_lead);
    let flush = half.map(|half| (half - glyph.lead.max(0.0)).min(glyph.adv).max(0.0));
    flush.or_else(|| own_lead.map(|lead| lead - glyph.lead)).unwrap_or(0.0)
}

/// Works out how much narrower a line with each glyph alone is set, and the same with room for its mark
/// at full width.
type AloneEnds<'a> = dyn Fn() -> (Vec<f64>, Vec<f64>) + 'a;

/// Every-line composition of paragraph glyphs `sg` if applicable (area text, justified or ragged,
/// in any frame shape, with or without text wrap); `None` falls back to the greedy single-line
/// composer. With `continued`, the paragraph continues from the frame before,
/// and its first composed line is not its first line. `line_end` is how much narrower a line
/// ending with each glyph is set ([`ParagraphData::line_end`]), and `full_line_end` the same on a
/// line with room for its last mark at full width ([`ParagraphData::full_line_end`]). `alone_ends`
/// gives both for a line with that glyph alone, and empty lists without `custom_pairs`.
#[allow(clippy::too_many_arguments)]
fn compose_para(
    cx: &Ctx<'_>,
    sg: &[SGlyph],
    flex: &[Flex],
    custom_pairs: Option<&[Option<mojikumi::PairSpacing>]>,
    (line_end, full_line_end, alone_ends): (&[f64], &[f64], &AloneEnds<'_>),
    para: &ParaStyle,
    pen: &Pen<'_>,
    rtl: bool,
    continued: bool,
) -> Option<Vec<(usize, bool)>> {
    let ragged = matches!(para.justify, Justify::Auto | Justify::Left | Justify::Center | Justify::Right);
    let composer = cx.opts.composer.unwrap_or(para.composer);
    // A paragraph whose commas or full stops may hang is composed line by line (as the Japanese
    // single-line composer does).
    let kinsoku = KinsokuRules::of(para);
    let may_hang = para.burasagari != Burasagari::None && sg.iter().any(|g| hangs(g, kinsoku));
    // So is a paragraph that may push characters kinsoku keeps off a line's ends in onto a line.
    let may_push_in = may_push_in(para, sg);
    // A tab's width depends on where it falls in its line, which the composer's fixed glyph widths
    // can't follow: such a paragraph is broken line by line ([`break_line_with_mojikumi`] measures its tabs).
    // The tab of a list marker is on the first line, with the marker, and has a fixed width.
    let has_tab = sg.iter().any(|g| g.ch == '\t' && g.len > 0);
    let has_soft_break = sg.iter().any(|g| g.ch == '\u{2028}');
    if composer.is_single_line()
        || pen.regions.is_none()
        || sg.len() < 2
        || sg.len() > MAX_COMPOSE_GLYPHS
        || may_hang
        || may_push_in
        || has_tab
        || has_soft_break
    {
        return None;
    }
    let m = Metrics::of(&sg[0]);
    // Line widths are independent of the breaks when every line has the same metrics, or when
    // a line's width does not depend on how far down the frame it is set: rectangular cells
    // without text wrap. In other shapes, or with text wrap, a paragraph whose characters differ
    // in line metrics (type size, font, leading, vertical scale, an inline graphic taller than
    // the text) can have a taller line move the lines below it to where the frame is narrower:
    // each line the composer tries is then placed after the lines it follows (`shaped::Shaped`).
    // The every-line composer's prefix sums follow logical order. A custom RTL gap changes
    // its visual owner, so use the measured line breaker for justified bidi custom sets.
    if !ragged && custom_pairs.is_some_and(|pairs| pairs.iter().any(Option::is_some)) && sg.iter().any(|g| g.level.is_rtl()) {
        return None;
    }
    let (alone_end, full_alone_end) = alone_ends();
    let shaped = !constant_width(pen.regions) && sg.iter().any(|g| Metrics::of(g) != m);
    let total: f64 = sg.iter().map(|g| g.adv).sum();
    // The same rule as the line loop below: an opening bracket starting a wrapped line gives up
    // the space before it.
    let start_credit =
        |i: usize| sg.get(i).map_or(0.0, |glyph| line_start_credit(para, glyph, mojikumi::pair_before(custom_pairs, i), rtl, cx.vertical));
    let mut sim = pen.clone();
    let mut widths = vec![];
    let mut acc = 0.0;
    // A line's width and placement depend on the sum of its indents alone, which the mirrored
    // indents of a right-to-left list ([`line_indents`]) keep.
    while !shaped && widths.len() < sg.len() {
        let first = widths.is_empty();
        let ind_l = para.laid_out_left_indent() + if first && !continued { para.first_line_indent } else { 0.0 };
        // Only the first line's first word is known here. Later lines are placed as the composed
        // lines need: each fits its width, so its first word does too. It is measured as the line
        // loop measures it, with Mojikumi's narrower start and end.
        let word = if first { first_word_width(sg, 0, (line_end, &alone_end), kinsoku, para.burasagari) - start_credit(0) } else { 0.0 };
        let Some((b, x0, x1, _)) = sim.place(m, ind_l, para.right_indent, word) else { break };
        let w = x1 - x0 - ind_l - para.right_indent;
        widths.push(w);
        acc += w.max(1.0);
        sim.settled(b, m);
        sim.pending = 0.0;
        if acc > total * 1.6 + 4.0 * w.max(1.0) {
            break;
        }
    }
    let last = match widths.last() {
        Some(&last) => last,
        None if shaped => 0.0,
        None => return None,
    };
    let width = |k: usize| widths.get(k).copied().unwrap_or(last);
    // Lines from `uniform_from` on are interchangeable (same width).
    let uniform_from = widths.iter().rposition(|&w| (w - last).abs() > EPS).map_or(0, |k| k + 1);
    let cands = candidates(cx.text, sg, para.hyphenate.then_some(&para.hyphenation), kinsoku);
    let justify_last = para.justify == Justify::JustifyAll;
    let hyphen_limit = usize::try_from(para.hyphenation.hyphen_limit).unwrap_or(usize::MAX);
    let balance = ragged && composer.is_balanced();
    let params = |tolerance| Params { justify_last, ragged, tolerance, uniform_from, hyphen_limit, balance };
    // First look for breaks that keep every line within its range (ragged: at most one rag zone,
    // a sixth of the width, left on each line; justified: the Justification options' Minimum and
    // Maximum), then accept any lines that fit, the loosest scored worst. Justified text used to
    // stop at four times its stretch and fall back to the single-line composer; the documented
    // default range (word spacing up to 133%) is narrow enough that most paragraphs would.
    // Balanced lines leave more than a rag zone on each line by design: they need only the second.
    let tolerances: &[f64] = if balance { &[f64::INFINITY] } else { &[1.0, f64::INFINITY] };
    // A line's last character is set narrower, as the line loop sets it. On a justified line a mark
    // that is set full width where it fits starts at that width and can close to its narrow one.
    let (set_end, set_alone) =
        if !ragged && custom_pairs.is_some() && !full_line_end.is_empty() { (full_line_end, &full_alone_end) } else { (line_end, &alone_end) };
    let end_credit = |end: usize| end.checked_sub(1).and_then(|k| set_end.get(k)).copied().unwrap_or(0.0);
    let capacity = custom_pairs.map(|pairs| {
        let set = para.mojikumi_set.as_deref();
        // A justified line is spread over all its CJK gaps, a preset's past their ranges.
        let spreads = !ragged && pairs.iter().flatten().any(|gap| gap.preset);
        let spread = |j: usize| if spreads && closes(sg, j, sg.len()) { CJK_SPREAD * em_along(&sg[j], cx.vertical) } else { 0.0 };
        let mut values = Vec::with_capacity(sg.len());
        for (j, glyph) in sg.iter().enumerate() {
            let pair = pairs.get(j).copied().flatten();
            let start_advance = glyph.adv - start_credit(j);
            // The gap after the glyph is not on a line that ends with it.
            let (start_loss, end_loss) = (mojikumi::narrowing_loss(flex, j, pair.is_some()), mojikumi::narrowing_loss(flex, j, false));
            let start = set.filter(|_| !rtl).and_then(|set| mojikumi::edge_spacing(set, glyph, true, start_advance - start_loss, cx.vertical));
            let first = mojikumi::line_start_gap(pairs, sg, flex, j, start_advance - start.map_or(0.0, |gap| gap.shrink), cx.vertical);
            let room = |gap: Option<mojikumi::PairSpacing>| gap.map_or((0.0, 0.0), |gap| (gap.stretch, gap.shrink));
            // The range of the space at the line's end, for a glyph with `advance` that the end takes
            // `credit` off, or `narrow` where the last mark is set at its narrow width.
            let end_range = |advance: f64, credit: f64, narrow: f64| {
                let end = set.and_then(|set| mojikumi::edge_spacing(set, glyph, false, advance - credit - end_loss, cx.vertical));
                let (stretch, shrink) = room(end);
                (stretch, shrink + (narrow - credit).max(0.0))
            };
            let at = |ends: &[f64]| ends.get(j).copied().filter(|end| end.is_finite()).unwrap_or(0.0);
            let alone = at(set_alone);
            values.push(crate::composer::CustomSpacing {
                pair: pair.map(|gap| (gap.stretch, gap.shrink)),
                spread: if pair.is_none_or(|gap| gap.preset) { spread(j) } else { 0.0 },
                start: room(start),
                start_loss: pair.zip(first).map_or(0.0, |(gap, first)| gap.shrink - first.shrink),
                end: end_range(glyph.adv, end_credit(j + 1), line_end.get(j).copied().unwrap_or(0.0)),
                alone,
                alone_end: end_range(start_advance, alone, at(&alone_end)),
                hyphen: pair.map_or(0.0, |gap| gap.change),
            });
        }
        values
    });
    let custom = capacity.as_deref().unwrap_or_default();
    if shaped {
        // Both passes share the placements tried and one search budget.
        let mirror = mirrors_indents(para, rtl, cx.vertical);
        let mut measure = super::shaped::Shaped::new(sg, (line_end, &alone_end), para, &start_credit, continued, mirror, pen);
        let mut pass = |p: &Params| crate::composer::compose_with(sg, &mut measure, &start_credit, &end_credit, &cands, (flex, custom), p);
        return tolerances.iter().find_map(|&tolerance| pass(&params(tolerance)));
    }
    tolerances.iter().find_map(|&tolerance| compose(sg, &width, &start_credit, &end_credit, &cands, (flex, custom), &params(tolerance)))
}

/// How far a justified line may close glyph `j` of `sg`, whose flexibility on the line is `value`. A
/// glyph that the line's start or end takes `credit` off closes no further than its advance
/// ([`flex_within`]).
fn edge_shrink(value: Flex, (flex, sg): (&[Flex], &[SGlyph]), j: usize, credit: f64) -> f64 {
    if credit == 0.0 {
        return value.shrink();
    }
    let within = flex_within(flex, sg, j, credit);
    value.word.1 + value.letter.1.min(within.letter.1) + value.glyph.1.min(within.glyph.1)
}

/// How far past its room, as a share of the room, a line a file laid out may run and still be kept:
/// a font a file carries has no kerning, so a line the file filled comes out a little wider here.
pub(super) const SOURCE_LINE_OVERRUN: f64 = 0.01;

/// How much of its room a line a file laid out may leave after its next word and still be kept: the
/// rag zone of the every-line composer ([`compose_para`]).
const SOURCE_LINE_RAG: f64 = 1.0 / 6.0;

/// The breaks of left-to-right paragraph `pr` (glyphs `sg`, the first `marker` its list marker's)
/// as its file laid it out in `lines`: the glyph each line ends before and whether a hyphen ends
/// it, as [`compose_para`] gives them. None, so that the paragraph is composed, when the file has no
/// break in it (one line where every line is as wide), a break falls inside a glyph, or the lines
/// don't suit the room there is here: one runs past it (the type shows in a wider substitute font), or leaves so much of it that its next
/// word would have fit (an object it wraps round in the file is hidden or was moved). A line is as
/// wide as it is set: a justified one with its spacing closed as far as `flex` lets it, an aligned
/// one without the tracking after its last character, and each without what hangs outside it
/// (`share`: how much of a glyph does at the margins). What hangs isn't closed either.
#[allow(clippy::too_many_arguments)]
pub(super) fn source_breaks(
    lines: &vectorcraft_doc::SourceLines,
    pr: &Range<usize>,
    marker: usize,
    sg: &[SGlyph],
    line_end: &[f64],
    flex: &[Flex],
    share: Option<fn(&SGlyph) -> f64>,
    para: &ParaStyle,
    pen: &Pen<'_>,
) -> Option<Vec<(usize, bool)>> {
    pen.regions?;
    let kinsoku = KinsokuRules::of(para);
    let mut out: Vec<(usize, bool)> = vec![];
    let mut sim = pen.clone();
    sim.measure_caps(true);
    let mut placed = true;
    let within = lines.within(pr.start, pr.end);
    let one = match &within {
        Some(_) => None,
        // A paragraph of one line has no break, but where the line goes depends on the frame's shape.
        None if !constant_width(pen.regions) && lines.one_line(pr.start, pr.end) => Some((pr.end, false)),
        None => return None,
    };
    for (byte, hyphenated) in within.into_iter().flatten().chain(one) {
        let from = out.last().map_or(0, |&(end, _)| end);
        let end = marker + sg.get(marker..)?.partition_point(|g| g.byte < byte);
        if end <= from || sg.get(end).map_or(pr.end, |g| g.byte) != byte {
            return None;
        }
        out.push((end, hyphenated));
        // Lines below the frame's bottom have no room to compare with.
        if !placed {
            continue;
        }
        let m = Metrics::max(sg.get(from..end)?)?;
        let (ind_l, ind_r) = line_indents(para, from == 0, false);
        // A paragraph whose Mojikumi controls gaps doesn't keep its file's lines.
        let start_credit = sg.get(from).map_or(0.0, |g| line_start_credit(para, g, None, false, false));
        let word = word_width(sg, from, line_end, kinsoku, para.burasagari) - start_credit;
        let Some((baseline, x0, x1, _)) = sim.place(m, ind_l, ind_r, word) else {
            placed = false;
            continue;
        };
        sim.settled(baseline, m);
        sim.pending = 0.0;
        let room = x1 - x0 - ind_l - ind_r;
        let mut trimmed = end;
        while trimmed > from && sg.get(trimmed - 1).is_some_and(|g| g.is_space() || g.ch == '\u{2028}') {
            trimmed -= 1;
        }
        let drawn: Vec<usize> = (from..trimmed).collect();
        let trim = trimmed.checked_sub(1).filter(|_| !hyphenated).map(|k| (k, line_end.get(k).copied().unwrap_or(0.0)));
        let forced = sg.get(end - 1).is_some_and(|g| g.ch == '\u{2028}');
        // Actual lines start below a forced break, whatever room is left beside it.
        if forced {
            sim.queued.clear();
        }
        // A soft hyphen that no face has a hyphen for ends its line without one.
        let hyphen = if hyphenated { sg.get(end - 1).map(hyphen_glyph).filter(|h| h.gid != 0) } else { None };
        let last = trimmed.checked_sub(1).filter(|&k| k >= from).and_then(|k| sg.get(k));
        let end_trim = trim.map_or(0.0, |(_, trim)| trim);
        // The mark that may hang past the line's end, as `prepare_line_geometry` hangs it.
        let hang = last
            .filter(|g| hyphen.is_none() && trimmed > from + 1 && para.burasagari != Burasagari::None && hangs(g, kinsoku))
            .map(|g| g.adv - end_trim);
        let body = if hang.is_some() { trimmed - 1 } else { trimmed };
        let credit = |j: usize| if j == from { start_credit } else { 0.0 } + if j + 1 == trimmed { end_trim } else { 0.0 };
        let (opt_l, opt_r, mut held, hung) = share.map_or_else(Default::default, |share| {
            let adv = |j: usize, g: &SGlyph| if j < marker { 0.0 } else { g.adv - credit(j) };
            let mut visible: Vec<(&SGlyph, f64)> = (from..body).filter_map(|j| sg.get(j).map(|g| (g, adv(j, g)))).collect();
            visible.extend(hyphen.as_ref().map(|h| (h, h.adv)));
            let (left, right, left_count, right_count) = optical_hangs(&visible, share);
            let (right, right_count) = if hang.is_some() { (0.0, 0) } else { (right, right_count) };
            let (held, hung) = held_and_hung(drawn.get(..body - from).unwrap_or_default(), &visible, left_count, right_count);
            (left, right, held, hung)
        });
        held.extend(from..marker.min(body));
        let last_of_para = end >= sg.len() && !forced;
        let justified = match para.justify {
            Justify::JustifyAll => true,
            Justify::JustifyLeft | Justify::JustifyCenter | Justify::JustifyRight => !last_of_para,
            _ => false,
        };
        // The tracking after its last character, which an aligned line is set without.
        let tail = sg.get(trimmed..end).unwrap_or_default();
        let aligned = matches!(para.justify, Justify::Center | Justify::Right | Justify::JustifyCenter | Justify::JustifyRight) && !justified;
        let ends_drawn = ends_as_drawn(tail, end < sg.len());
        let trailing = shown_end(sg, from..trimmed, ends_drawn)
            .checked_sub(1)
            .filter(|&k| k >= from)
            .and_then(|k| sg.get(k))
            .filter(|g| ends_drawn && aligned && hyphen.is_none() && hang.is_none() && opt_r == 0.0 && g.tracking.is_finite())
            .map_or(0.0, |g| g.tracking);
        // The start credit narrows the first glyph, which a tab after it may take up again.
        let width = drawn_width(sg, &drawn, &para.tabs, para.tab_interval(), ind_l - start_credit, trim) - start_credit - trailing;
        // What justification may close of the line: nothing before its last tab or in a list
        // marker, and nothing at all without a word space, as `justify_flow_line` closes it.
        let closes = if justified {
            let free = drawn.iter().rev().skip(trimmed - body).take_while(|&&j| j >= marker && sg.get(j).is_some_and(|g| g.ch != '\t'));
            let (mut spaces, mut shrink) = (false, 0.0);
            for &j in free {
                spaces |= sg.get(j).is_some_and(is_word_space);
                shrink += edge_shrink(flow_line_flex(j, flex, &held, &hung, false), (flex, sg), j, credit(j));
            }
            if spaces { shrink } else { 0.0 }
        } else {
            0.0
        };
        let least = width + hyphen.map_or(0.0, |h| h.adv) - hang.unwrap_or(0.0) - opt_l - opt_r - closes;
        if least > room * (1.0 + SOURCE_LINE_OVERRUN) + EPS {
            return None;
        }
        if end < sg.len() && !forced {
            let spaces: f64 = sg.get(trimmed..end)?.iter().map(|g| g.adv).sum();
            let next = word_width(sg, end, line_end, kinsoku, para.burasagari);
            if width + spaces + next < room * (1.0 - SOURCE_LINE_RAG) {
                return None;
            }
        }
    }
    Some(out)
}

/// How much of a glyph hangs outside the margins of paragraph `para` of `t` where it starts or ends
/// a line, with Optical Margin Alignment or Roman Hanging Punctuation on.
fn margin_share(t: &TextObject, para: &ParaStyle) -> Option<fn(&SGlyph) -> f64> {
    let share: fn(&SGlyph) -> f64 = if t.optical_margin { optical_share } else { roman_share };
    (t.optical_margin || para.roman_hanging).then_some(share)
}

/// Is a line's last character the last one it draws, with `tail` after it: nothing, a forced line
/// break alone, or the spaces it wraps at (its paragraph `goes_on`)?
fn ends_as_drawn(tail: &[SGlyph], goes_on: bool) -> bool {
    match tail.split_last() {
        None => true,
        Some((last, before)) if last.ch == '\u{2028}' => before.is_empty(),
        Some(_) => goes_on,
    }
}

/// The end of what glyphs `line` of `sg` show: with the line's last character the last one it draws
/// (`ends_drawn`, [`ends_as_drawn`]), soft hyphens at its end, which draw nothing, are not that one.
fn shown_end(sg: &[SGlyph], line: Range<usize>, ends_drawn: bool) -> usize {
    let (start, end) = (line.start, line.end);
    if !ends_drawn {
        return end;
    }
    sg.get(line).and_then(|line| line.iter().rposition(|g| !g.is_soft_hyphen())).map_or(end, |k| start + k + 1)
}

/// The list marker of each of the paragraphs `paras` of `t` (None for none): bullets, and numbers
/// counted per level through consecutive list paragraphs from [`TextObject::list_counts`], as
/// [`vectorcraft_doc::text::ParaList::next_marker`] counts them.
pub(super) fn list_markers(t: &TextObject, paras: &[Range<usize>]) -> Vec<Option<String>> {
    let mut counts = t.list_counts();
    paras.iter().enumerate().map(|(pi, pr)| vectorcraft_doc::text::ParaList::next_marker(t.para_at(pi).list, pr.is_empty(), &mut counts)).collect()
}

/// Whether paragraph `para` (right to left when `rtl`) has its indents mirrored: a horizontal
/// right-to-left list paragraph does.
fn mirrors_indents(para: &ParaStyle, rtl: bool, vertical: bool) -> bool {
    rtl && !vertical && para.list.is_some()
}

/// The indents at the left and at the right of a line of paragraph `para` (its first line when
/// `first`). With `mirror` ([`mirrors_indents`]) the left and first-line indents are measured from
/// the right and the right indent from the left: the bullet of a right-to-left list hangs at the
/// right, and the lines it wraps to line up with the text after the bullet. A list level past the
/// first adds to the left indent ([`ParaStyle::laid_out_left_indent`]), mirrored with it.
pub(super) fn line_indents(para: &ParaStyle, first: bool, mirror: bool) -> (f64, f64) {
    let start = para.laid_out_left_indent() + if first { para.first_line_indent } else { 0.0 };
    if mirror { (para.right_indent, start) } else { (start, para.right_indent) }
}

/// The left and the right indent ([`line_indents`]) that the first paragraph of `t`, whose text is `text`,
/// sets the lines after its first line at.
pub(crate) fn later_line_indents(t: &TextObject, text: &str) -> (f64, f64) {
    let para = t.para_at(0);
    let rtl = crate::paragraph_is_rtl(text, para.direction);
    line_indents(para, false, mirrors_indents(para, rtl, t.vertical))
}

/// Flow paragraphs `paras` (byte ranges) of `t`, each with its own paragraph attributes
/// (alignment, indents, spacing, direction, mojikumi, leading model…).
pub(super) fn flow(cx: &mut Ctx<'_>, paras: &[Range<usize>], t: &TextObject, regions: Option<&[Region]>) {
    let mut pen = Pen {
        regions,
        ri: 0,
        prev: None,
        pending: 0.0,
        fb: cx.opts.first_baseline,
        fb_measure: cx.opts.first_baseline_measure,
        fb_min: cx.opts.first_baseline_min,
        // Lines aligned otherwise go lower once they are aligned (`lower_lines`).
        lower: if cx.opts.vertical_align == VerticalAlign::Top { cx.opts.lines_lower.0 } else { 0.0 },
        queued: vec![],
        above: Default::default(),
        model: t.para_at(0).leading_model,
        next_top: None,
        no_room_for: f64::INFINITY,
        steps_left: std::rc::Rc::new(std::cell::Cell::new(super::breaking::MAX_TOTAL_STEPS)),
        search: Default::default(),
        cap_lines: false,
    };
    let markers = list_markers(t, paras);
    for (pi, pr) in paras.iter().enumerate() {
        let marker_text = markers.get(pi).and_then(Option::as_deref);
        if !flow_paragraph(cx, &mut pen, t, pi, pr.clone(), marker_text, regions) {
            break;
        }
    }
}

fn flow_paragraph(
    cx: &mut Ctx<'_>,
    pen: &mut Pen<'_>,
    t: &TextObject,
    pi: usize,
    pr: Range<usize>,
    marker_text: Option<&str>,
    regions: Option<&[Region]>,
) -> bool {
    let paragraph = prepare_paragraph(cx, pen, t, pi, pr, marker_text, regions);
    run_paragraph_lines(cx, pen, t, paragraph)
}

struct ParagraphData<'a, 'text> {
    para: &'a ParaStyle,
    pr: Range<usize>,
    marker_text: Option<&'a str>,
    bidi: Option<BidiInfo<'text>>,
    rtl: bool,
    continued: bool,
    /// Kurikaeshi Moji Shori: the character before a `continued` paragraph in the frames before
    /// ([`TextObject::first_para_lead`]).
    lead: Option<char>,
    /// Kurikaeshi Moji Shori: the byte the paragraph's text has been scanned to for the character a
    /// repeat mark could stand for, and that character so far ([`ParagraphData::repeat_base_before`]).
    repeat_scan: Cell<(usize, Option<char>)>,
    sg: Vec<SGlyph>,
    compressed: Vec<bool>,
    wakan: Vec<f64>,
    /// How much narrower a line ending with each glyph is set ([`line_end_trim`]), for measuring
    /// where lines break; empty when the paragraph's lines are measured at full width (Mojikumi
    /// None or YakumonoZenkaku, or right-to-left text with a set that adds no space between
    /// Japanese and Latin text).
    line_end: Vec<f64>,
    /// `line_end` on a line with room for its last mark at full width; empty when the paragraph's
    /// set has one width for a mark ending a line ([`MojikumiRules::with_full_end`]).
    full_line_end: Vec<f64>,
    /// The gaps the paragraph's custom set or preset controls ([`mojikumi::PairRules`]). `None`
    /// without a custom set and without a gap that the preset controls.
    custom_pairs: Option<Vec<Option<mojikumi::PairSpacing>>>,
    flex: Vec<Flex>,
    marker: usize,
    pm: Metrics,
    composed: Option<Vec<(usize, bool)>>,
    zone: f64,
    hyphen_limit: usize,
    mirror: bool,
    regions: Option<&'a [Region]>,
}

impl ParagraphData<'_, '_> {
    /// Sets glyph `index` as the first of a line ([`line_start_credit`]), with the end trim it has
    /// when it is the line's last glyph too. `vertical`: the line is a column of vertical type.
    fn start_line(&mut self, index: usize, vertical: bool) {
        // Mojikumi: an opening bracket starting a line is set flush with the line's start (the
        // space before it goes), and the line has that much more room. At a paragraph's start
        // that is the first-line indent: JIS X 4051's principle (JLREQ 3.1.5, Figure 71 ①).
        let Some(glyph) = self.sg.get_mut(index) else { return };
        let para = self.para;
        let pairs = self.custom_pairs.as_deref();
        let credit = line_start_credit(para, glyph, mojikumi::pair_before(pairs, index), self.rtl, vertical);
        if credit == 0.0 {
            return;
        }
        glyph.adv -= credit;
        glyph.lead += credit;
        if let Some(pairs) = pairs {
            // A line ending at its first glyph measures the end trim in the updated advance.
            let lost = self.compressed.get(index).copied().unwrap_or(false);
            let wakan = self.wakan.get(index).copied().unwrap_or(0.0);
            let pair = pairs.get(index).copied().flatten();
            let rules = MojikumiRules { wakan: !self.wakan.is_empty(), ..MojikumiRules::of(para.mojikumi) }.at_line_end(self.rtl);
            if let Some(end) = self.line_end.get_mut(index) {
                *end = paired_line_end(para, glyph, (lost, wakan), pair, rules, vertical);
            }
            if let (Some(full), Some(rules)) = (self.full_line_end.get_mut(index), rules.with_full_end()) {
                *full = paired_line_end(para, glyph, (lost, wakan), pair, rules, vertical);
            }
        } else {
            self.limit_glyph_flex(index, 0.0);
        }
    }

    /// Limits what glyph scaling and letter spacing take off the glyphs of the line `body` to the
    /// advance that Mojikumi leaves them there. The line's end takes `end_trim` off glyph `last`.
    /// Without controlled gaps, Mojikumi narrows only the first glyph, which
    /// [`ParagraphData::start_line`] has limited, and the last one.
    fn limit_flex(&mut self, body: Range<usize>, last: Option<usize>, end_trim: f64) {
        if self.custom_pairs.is_some() {
            for j in body {
                self.limit_glyph_flex(j, if last == Some(j) { end_trim } else { 0.0 });
            }
        } else if let Some(last) = last.filter(|j| end_trim != 0.0 && body.contains(j)) {
            self.limit_glyph_flex(last, end_trim);
        }
    }

    /// Limits what glyph scaling and letter spacing take off glyph `j`, which the line takes `taken`
    /// off, to the advance it has left ([`flex_within`]).
    fn limit_glyph_flex(&mut self, j: usize, taken: f64) {
        let within = flex_within(&self.flex, &self.sg, j, taken);
        if let Some(flex) = self.flex.get_mut(j) {
            *flex = within;
        }
    }

    /// Limits the gap after glyph `index`, the first of a line that [`ParagraphData::start_line`] has
    /// set, to the advance the glyph has there ([`mojikumi::line_start_gap`]), and returns how far the
    /// gap can close. `None` when the paragraph's Mojikumi does not control the gap.
    fn limit_first_gap(&mut self, index: usize, vertical: bool) -> Option<f64> {
        let glyph = self.sg.get(index)?;
        let pairs = self.custom_pairs.as_deref_mut()?;
        let set = self.para.mojikumi_set.as_deref().filter(|_| !self.rtl);
        let start = set.and_then(|set| mojikumi::edge_spacing(set, glyph, true, glyph.adv - mojikumi::scaling_loss(&self.flex, index), vertical));
        let advance = glyph.adv - start.map_or(0.0, |start| start.shrink);
        let gap = mojikumi::line_start_gap(pairs, &self.sg, &self.flex, index, advance, vertical)?;
        *pairs.get_mut(index)? = Some(gap);
        Some(gap.shrink)
    }

    /// Kurikaeshi Moji Shori: the character a repeat mark at byte `at` of `text` could stand for,
    /// the last one before it in the paragraph that [`repeat_base`] takes, or else the paragraph's
    /// `lead`. Lines are laid out in order, so each call scans on from where the call before it
    /// stopped; a byte before that starts the scan again at the paragraph's start. None when `at`
    /// does not fall on a character boundary after the paragraph's start.
    fn repeat_base_before(&self, text: &str, at: usize) -> Option<Option<char>> {
        let (from, base) = self.repeat_scan.get();
        let (from, base) = if from <= at { (from, base) } else { (self.pr.start, self.lead) };
        let base = repeat_base(text.get(from..at)?).or(base);
        self.repeat_scan.set((at, base));
        Some(base)
    }
}

fn prepare_paragraph<'a, 'text>(
    cx: &mut Ctx<'text>,
    pen: &mut Pen<'_>,
    t: &'a TextObject,
    pi: usize,
    pr: Range<usize>,
    marker_text: Option<&'a str>,
    regions: Option<&'a [Region]>,
) -> ParagraphData<'a, 'text> {
    let para = t.para_at(pi);
    // The leading model is a paragraph attribute: this paragraph's lines (and the space to
    // its first line) follow its own.
    pen.model = para.leading_model;
    let text = cx.text;
    let bidi = para_bidi_with(text.get(pr.clone()).unwrap_or_default(), para.direction, &cx.char_directions(&pr));
    let rtl = is_rtl(bidi.as_ref(), para.direction);
    let mut sg = cx.shape_para(pr.clone(), bidi.as_ref(), para);
    if para.hyphenate {
        let ends = t.polytonic_ends;
        cx.mark_polytonic(&pr, (pi == 0 && ends.first) || (pr.end == text.len() && ends.last), &mut sg);
    }
    // The lines of area type alone break inside words.
    if regions.is_some() {
        cx.find_hyphens(para.hyphenate, &mut sg);
    }
    // Thai, Lao, Khmer and Myanmar break lines between words, not at spaces.
    mark_word_ends(text.get(pr.clone()).unwrap_or_default(), pr.start, &mut sg);
    // Korean breaks between words, unless Korean Line Break Anywhere lets it break between syllables.
    if !para.korean_line_break_anywhere {
        keep_korean_words(&mut sg);
    }
    // Bunri-Kinshi keeps inseparable pairs on one line, while kinsoku is on.
    // A custom set keeps its own inseparable sequences instead.
    match KinsokuRules::of(para) {
        _ if !para.bunri_kinshi => {}
        KinsokuRules::Custom(set) => keep_inseparable_sequences(text, &mut sg, &set.inseparable),
        rules if !rules.is_none() => keep_inseparable_pairs(text, &mut sg),
        _ => {}
    }
    // Japanese composition (the paragraph's Mojikumi set): every punctuation mark set half width,
    // or consecutive punctuation sharing one half-em space…
    let (before_roman, after_roman) = para.mojikumi_roman_spacing();
    let rules = MojikumiRules { wakan: before_roman != 0 || after_roman != 0, ..MojikumiRules::of(para.mojikumi) };
    let mut compressed = if rules.half {
        halve_punctuation(&mut sg, cx.vertical)
    } else if rules.share {
        compress_punctuation(&mut sg, cx.vertical)
    } else {
        vec![]
    };
    // The preset can also add space between Japanese and Latin text, with independent overrides on each side.
    let mut wakan = if rules.wakan { space_japanese_and_latin(&mut sg, para) } else { vec![] };
    // Justification…: the glyphs at Desired word and letter spacing and glyph scaling, and how
    // far a justified line may move each one from it (Dynamic Text's Block on area type sets the
    // Desired word spacing to its word gap).
    let mut flex = apply_desired(&mut sg, &t.layout_justification(para), !cx.vertical);
    // The Japanese–Latin space is part of the advance Desired glyph scaling scaled.
    for (w, f) in wakan.iter_mut().zip(&flex) {
        *w *= f.scale;
    }
    let mut custom_pairs = mojikumi::PairRules::of(para, cx.vertical)
        .map(|rules| mojikumi::space_pairs(rules, &mut sg, &flex, &compressed, &wakan, rtl))
        .filter(|pairs| para.mojikumi_set.is_some() || pairs.iter().any(Option::is_some));
    // Threaded text: a first paragraph that continues from the frame before has its first
    // line, first-line indent and list marker there.
    let continued = pi == 0 && t.first_para_continues;
    // Bullets and numbers: the list marker's glyphs `0..marker` start the paragraph.
    // Justification and Optical Margin Alignment leave them as they are.
    let marker = if continued { 0 } else { cx.prepend_marker(&pr, para, marker_text, rtl, &mut sg) };
    if marker > 0 {
        flex.splice(0..0, vec![Flex::default(); marker]);
        if !compressed.is_empty() {
            compressed.splice(0..0, vec![false; marker]);
        }
        if !wakan.is_empty() {
            wakan.splice(0..0, vec![0.0; marker]);
        }
        if let Some(pairs) = &mut custom_pairs {
            pairs.splice(0..0, vec![None; marker]);
        }
    }
    // …and Auto Leading: characters whose leading is Auto take this paragraph's share of their size
    // (a warichu character, of the size of the line its block sits in).
    let auto_leading =
        |style: &CharStyle| style.leading.unwrap_or_else(|| para.justification.auto_leading_for(super::warichu::line_size(style, cx.vertical)));
    if para.justification.auto_leading != vectorcraft_doc::JustificationOptions::default().auto_leading {
        for glyph in sg.iter_mut().filter(|glyph| glyph.inline.is_none()) {
            glyph.leading = auto_leading(cx.style_at(glyph.byte));
        }
    }
    if measures_art(t, pen.regions) {
        align_art(cx, &mut sg);
    } else {
        clear_art(&mut sg);
    }
    measure_letters(pen.fb_measure, &mut sg);
    let pm = empty_line(cx, pr.start, auto_leading(cx.style_at(pr.start)), pen.fb_measure);
    if pi > 0 {
        pen.pending += para.space_before;
    }
    // A line fits when it fits as it is set: with its last character narrowed by Mojikumi.
    let end_rules = rules.at_line_end(rtl);
    let start_credit = |k: usize, glyph: &SGlyph| line_start_credit(para, glyph, mojikumi::pair_before(custom_pairs.as_deref(), k), rtl, cx.vertical);
    // `alone`: for a line with that glyph alone, as [`ParagraphData::start_line`] sets it.
    let line_ends = |sg: &[SGlyph], end_rules: MojikumiRules, alone: bool| -> Vec<f64> {
        if let Some(pairs) = &custom_pairs {
            sg.iter()
                .zip(pairs)
                .enumerate()
                .map(|(k, (glyph, pair))| {
                    let lost = compressed.get(k).copied().unwrap_or(false);
                    let wakan = wakan.get(k).copied().unwrap_or(0.0);
                    let credit = if alone { start_credit(k, glyph) } else { 0.0 };
                    let first = (credit != 0.0).then(|| SGlyph { adv: glyph.adv - credit, lead: glyph.lead + credit, ..glyph.clone() });
                    paired_line_end(para, first.as_ref().unwrap_or(glyph), (lost, wakan), *pair, end_rules, cx.vertical)
                })
                .collect()
        } else {
            (0..sg.len()).map(|k| line_end_trim(sg, &compressed, &wakan, end_rules, k, cx.vertical)).collect()
        }
    };
    let line_end = if custom_pairs.is_some() || end_rules.trims_line_end() { line_ends(&sg, end_rules, false) } else { vec![] };
    let full_line_end = end_rules.with_full_end().map(|rules| line_ends(&sg, rules, false)).unwrap_or_default();
    // The paragraph above may have had its file's lines.
    pen.measure_caps(measures_caps(t));
    let kept = if rtl || continued || cx.vertical || custom_pairs.is_some() || bidi.as_ref().is_some_and(|b| b.has_rtl()) {
        None
    } else {
        let share = margin_share(t, para);
        t.source_lines.as_ref().and_then(|lines| {
            super::shaped::Budget::check_source(pen, |pen| source_breaks(lines, &pr, marker, &sg, &line_end, &flex, share, para, pen))
        })
    };
    let from_file = kept.is_some();
    if !from_file && !measures_caps(t) {
        // The file's lines don't suit the room here: the paragraph's own have their full height.
        clear_art(&mut sg);
    }
    let alone_ends = || {
        if custom_pairs.is_some() {
            (line_ends(&sg, end_rules, true), end_rules.with_full_end().map(|rules| line_ends(&sg, rules, true)).unwrap_or_default())
        } else {
            (vec![], vec![])
        }
    };
    let ends = (&line_end[..], &full_line_end[..], &alone_ends as &AloneEnds<'_>);
    let composed = kept.or_else(|| compose_para(cx, &sg, &flex, custom_pairs.as_deref(), ends, para, pen, rtl, continued));
    pen.measure_caps(from_file || measures_caps(t));
    // Hyphenation options: the Hyphenation Zone applies with the Single-line Composer, and the
    // Hyphen Limit counts the lines in a row that end with a hyphen.
    let zone = if cx.opts.composer.unwrap_or(para.composer).is_single_line() { para.hyphenation.zone } else { 0.0 };
    let hyphen_limit = usize::try_from(para.hyphenation.hyphen_limit).unwrap_or(usize::MAX);
    let mirror = mirrors_indents(para, rtl, cx.vertical);
    let lead = t.first_para_lead.filter(|_| continued);
    ParagraphData {
        para,
        repeat_scan: Cell::new((pr.start, lead)),
        pr,
        marker_text,
        bidi,
        rtl,
        continued,
        lead,
        sg,
        compressed,
        wakan,
        line_end,
        full_line_end,
        custom_pairs,
        flex,
        marker,
        pm,
        composed,
        zone,
        hyphen_limit,
        mirror,
        regions,
    }
}

struct PlacementContext<'a> {
    para: &'a ParaStyle,
    pr: &'a Range<usize>,
    /// [`ParagraphData::bidi`].
    bidi: Option<&'a BidiInfo<'a>>,
    sg: &'a [SGlyph],
    /// [`ParagraphData::line_end`].
    line_end: &'a [f64],
    custom_gaps: &'a [Option<CustomGap>],
    custom_pairs: Option<&'a [Option<mojikumi::PairSpacing>]>,
    continued: bool,
    rtl: bool,
    mirror: bool,
    pm: Metrics,
    composed: &'a Option<Vec<(usize, bool)>>,
    hyphen_run: usize,
    hyphen_limit: usize,
    zone: f64,
    index: usize,
    para_line: usize,
    /// Optical Margin Alignment or Roman Hanging Punctuation is on.
    hanging: bool,
    /// [`measures_caps`].
    cap_lines: bool,
}

struct LinePosition {
    baseline: f64,
    x0: f64,
    x1: f64,
    end: usize,
    hyph: bool,
    /// Kinsoku Shori Type pushed characters in onto the line ([`break_line_with_mojikumi`]).
    pushed_in: bool,
    m: Metrics,
    ind_l: f64,
    ind_r: f64,
}

fn place_flow_line(cx: &mut Ctx<'_>, pen: &mut Pen<'_>, context: &PlacementContext<'_>) -> Option<LinePosition> {
    let PlacementContext {
        para,
        pr,
        bidi,
        sg,
        line_end,
        custom_gaps,
        custom_pairs,
        continued,
        rtl,
        mirror,
        pm,
        composed,
        hyphen_run,
        hyphen_limit,
        zone,
        index: i,
        para_line,
        hanging,
        cap_lines,
    } = context;
    let n = sg.len();
    let est = if *i < n { Metrics::of(&sg[*i]) } else { *pm };
    let first_line = *para_line == 0 && !*continued;
    let (ind_l, ind_r) = line_indents(para, first_line, *mirror);
    // The line's first word, as narrow as the line sets it at both ends.
    let kinsoku = KinsokuRules::of(para);
    let word = word_width(sg, *i, line_end, kinsoku, para.burasagari);
    // A composed line in a frame whose lines are not all as wide is placed at its own tallest
    // metrics, as the composer placed it (`shaped::Shaped`): its room is the room across its height.
    let composed_line = composed.as_ref().and_then(|lines| lines.get(*para_line)).is_some_and(|&(end, _)| end > *i);
    if !composed_line {
        // Past the last line the file laid out, a line is broken and placed as any other.
        pen.measure_caps(*cap_lines);
    }
    let mut est = match composed.as_ref().and_then(|lines| lines.get(*para_line)) {
        Some(&(end, _)) if end > *i && !constant_width(pen.regions) => sg.get(*i..end).and_then(Metrics::max).unwrap_or(est),
        _ => est,
    };
    // A line broken here in such a frame is placed again when it turns out taller than it was
    // placed: its room is the room across its own height.
    let refit = !composed_line && pen.regions.is_some() && !constant_width(pen.regions);
    // Place, break, then settle the baseline on the line's real metrics (moving on to the
    // next row/column if it no longer fits).
    loop {
        let before = refit.then(|| pen.clone());
        let Some((mut baseline, mut x0, mut x1, same_baseline)) = pen.place(est, ind_l, ind_r, word) else {
            cx.out.overflow = cx.text.len() > if *i < n { sg[*i].byte } else { pr.start };
            return None;
        };
        // In the row or column it was placed in, which can be the next one.
        let first_in_region = pen.prev.is_none();
        let hyphenate = (para.hyphenate && (*hyphen_limit == 0 || *hyphen_run < *hyphen_limit)).then_some((&para.hyphenation, *zone));
        let glyphs: &[SGlyph] = sg;
        let custom_pairs = *custom_pairs;
        // The line broken in room `width` wide: its end, whether it ends with a hyphen, and whether
        // it pushed characters in.
        let break_in = |width: f64| match composed.as_ref().and_then(|lines| lines.get(*para_line)) {
            Some(&(end, hyph)) if end > *i => (end, hyph, false),
            _ if *i < n => {
                let start = *i;
                // A horizontal line with right-to-left text is drawn in another order than its
                // text's, and its tabs take their stops in the order they are drawn: whether the line
                // ending before glyph `end` fits is measured as it is drawn ([`drawn_width`]).
                let drawn_fits = |end: usize, hyphenated: bool| {
                    let mut trimmed = end;
                    while trimmed > start && glyphs.get(trimmed - 1).is_some_and(|g| g.is_space() || g.ch == '\u{2028}') {
                        trimmed -= 1;
                    }
                    let bytes = glyphs.get(start).map_or(pr.start, |g| g.byte)..glyphs.get(end).map_or(pr.end, |g| g.byte);
                    let drawn: Vec<usize> = visual_order(*bidi, pr.start, bytes, glyphs.get(start..end).unwrap_or_default())
                        .into_iter()
                        .map(|offset| start + offset)
                        .filter(|&j| j < trimmed)
                        .collect();
                    let hyphen = if hyphenated { end.checked_sub(1).and_then(|k| glyphs.get(k)).map_or(0.0, |g| hyphen_glyph(g).adv) } else { 0.0 };
                    // The last glyph's end trim comes off where it is drawn, before the tabs after it.
                    let credit = trimmed.checked_sub(1).filter(|&k| k >= start).map(|k| (k, line_end_credit(line_end, custom_pairs, k, hyphenated)));
                    if let Some(pairs) = custom_pairs {
                        let mut line = glyphs[start..end].to_vec();
                        let drawn: Vec<_> = drawn.iter().map(|&j| j - start).collect();
                        mojikumi::relocate_rtl_pairs(&mut line, &drawn, &pairs[start..end]);
                        let credit = credit.map(|(j, trim)| (j - start, trim));
                        drawn_width(&line, &drawn, &para.tabs, para.tab_interval(), ind_l, credit) + hyphen <= width + EPS
                    } else {
                        drawn_width(glyphs, &drawn, &para.tabs, para.tab_interval(), ind_l, credit) + hyphen <= width + EPS
                    }
                };
                let fits: Option<&dyn Fn(usize, bool) -> bool> = (!cx.vertical && bidi.is_some_and(|b| b.has_rtl())).then_some(&drawn_fits);
                let line = |ty| {
                    break_line_with_mojikumi(
                        cx.text,
                        glyphs,
                        start,
                        width,
                        &para.tabs,
                        para.tab_interval(),
                        ind_l,
                        hyphenate,
                        // A right-to-left paragraph draws a burasagari mark inside its line
                        // ([`prepare_line_geometry`]): the line ends where it fits with the mark.
                        if *rtl { Burasagari::None } else { para.burasagari },
                        kinsoku,
                        ty,
                        *hanging,
                        cx.vertical,
                        line_end,
                        fits,
                        custom_gaps,
                    )
                };
                let (end, hyph) = line(para.kinsoku_type);
                // The line pushed characters in where it ends after the line that pushes out.
                let pushed_in = pushes_in(para) && end > line(KinsokuShoriType::PushOutOnly).0;
                (end, hyph, pushed_in)
            }
            _ => (n, false, false),
        };
        let (mut end, mut hyph, mut pushed_in) = break_in(x1 - x0 - ind_l - ind_r);
        let metrics = |end: usize| glyphs.get(*i..end).and_then(Metrics::max).unwrap_or(*pm);
        let m = metrics(end);
        // The baseline moves from where `est` placed it to where the line's metrics set it, unless
        // the line was placed at metrics of its own (below).
        let mut settle = true;
        if let Some(before) = before
            && m != est
        {
            if m.union(est) != est {
                // Taller than it was placed: place it again at metrics that hold both, and break it
                // again in the room there.
                *pen = before;
                est = est.union(m);
                continue;
            }
            // Broken again in the room of a taller line, it no longer holds what made that line
            // taller. It goes where its own metrics place it when the room there holds the room it
            // was broken in, and otherwise stays where it was placed, inside the room measured.
            settle = false;
            let mut own = before;
            if let Some((b, a, z, _)) = own.place(m, ind_l, ind_r, word)
                && a <= x0 + EPS
                && z >= x1 - EPS
            {
                // The room there may hold more of the line, up to what would make it taller than
                // `m`: the longest break that does not is between the two widths (a line breaks no
                // earlier in more room).
                let (mut lo, mut hi) = (x1 - x0 - ind_l - ind_r, z - a - ind_l - ind_r);
                let wider = break_in(hi);
                if metrics(wider.0).union(m) == m {
                    (end, hyph, pushed_in) = wider;
                } else {
                    for _ in 0..REFIT_STEPS {
                        let mid = (lo + hi) / 2.0;
                        let line = break_in(mid);
                        if metrics(line.0).union(m) == m {
                            (end, hyph, pushed_in) = line;
                            lo = mid;
                        } else {
                            hi = mid;
                        }
                    }
                }
                *pen = own;
                (baseline, x0, x1) = (b, a, z);
            }
        }
        let m = metrics(end);
        if same_baseline && !pen.clears_above(baseline, m) {
            // A glyph taller than the first one sets the line lower than the span's baseline: the
            // span is left empty, and the line goes in the next span or on the next baseline.
            continue;
        }
        baseline += if !settle || same_baseline || (pen.regions.is_none() && first_in_region) {
            0.0
        } else if first_in_region {
            pen.first_line(m) - pen.first_line(est)
        } else if pen.model == LeadingModel::EmBoxTop {
            // The em box top is fixed (the line above's): the baseline hangs from it by this line's
            // tallest em box.
            m.top - est.top
        } else {
            m.lead - est.lead
        };
        if pen.regions.is_some() && baseline + m.desc > pen.bottom() + 0.01 {
            // Try the next row/column; overflow if there is none.
            pen.ri += 1;
            pen.prev = None;
            pen.pending = 0.0;
            pen.queued.clear();
            continue;
        }
        return Some(LinePosition { baseline, x0, x1, end, hyph, pushed_in, m, ind_l, ind_r });
    }
}

struct LineGeometry {
    position: LinePosition,
    index: usize,
    trimmed: usize,
    body: usize,
    end_trim: f64,
    hyphen: Option<SGlyph>,
    ax0: f64,
    ax1: f64,
    width: f64,
    render_width: f64,
    /// How far before the line's drawn end its alignment ends (see [`prepare_line_geometry`]): the
    /// tracking after its last character when that character ends the line; when spaces typed
    /// after it end the line, the tracking after the last space less those spaces' width (usually
    /// negative); 0 otherwise.
    trailing: f64,
    order: Vec<usize>,
    drawn: Vec<usize>,
    opt_l: f64,
    opt_r: f64,
    held: Vec<usize>,
    hung: Vec<usize>,
    last_of_para: bool,
}

impl LineGeometry {
    /// The line's glyphs before its trailing spaces (indices into the paragraph's glyphs), in the
    /// order they are drawn: the glyphs its tabs are measured over.
    fn measured(&self) -> Vec<usize> {
        self.order.iter().map(|&offset| self.index + offset).filter(|&j| j < self.trimmed).collect()
    }
}

struct LineJustification {
    per_space: f64,
    per_gap: f64,
    per_cjk: f64,
    /// Kinsoku Shori Type: the share of an em (of the glyph before it, at most
    /// [`PUSH_IN_SQUEEZE`]) each gap next to a CJK character closes by on a line that pushed
    /// characters in; 0 on other lines.
    squeeze: f64,
    fit: LineFit,
    custom_gaps: Vec<Option<f64>>,
    custom_start: f64,
    custom_end: f64,
    start_x: f64,
    after: Vec<Option<usize>>,
    /// The warichu glyphs drawn inside a block already started, by offset from the line's first
    /// glyph ([`blocks_begun`]).
    begun: Vec<bool>,
    kashidas: Vec<(usize, f64)>,
    /// Right-aligned area type: the line's last tab, which takes the text after it to the right
    /// edge (the text before it sits at its stops, from the left edge).
    last_tab: Option<usize>,
    /// How far before the line's drawn end its alignment ends: [`LineGeometry::trailing`] for a line
    /// that isn't justified, 0 for one that is.
    trailing: f64,
    /// The glyphs justification leaves at their natural advance, by offset from the line's first
    /// glyph: on a line with a tab, those drawn up to its last tab ([`tab_fixed_glyphs`]).
    fixed: Vec<bool>,
}

fn run_paragraph_lines(cx: &mut Ctx<'_>, pen: &mut Pen<'_>, t: &TextObject, mut paragraph: ParagraphData<'_, '_>) -> bool {
    let n = paragraph.sg.len();
    let mut hyphen_run = 0;
    let mut line_in_paragraph = 0;
    let mut index = 0;
    let mut emitted_empty_continuation = false;
    let mut custom_gaps: Vec<_> =
        paragraph.custom_pairs.iter().flatten().map(|pair| pair.map(|pair| CustomGap { change: pair.change, shrink: pair.shrink })).collect();
    loop {
        let pm = if index >= n
            && let Some(last) = paragraph.sg.last()
        {
            Metrics::of(last)
        } else {
            paragraph.pm
        };
        paragraph.start_line(index, cx.vertical);
        if let (Some(shrink), Some(Some(gap))) = (paragraph.limit_first_gap(index, cx.vertical), custom_gaps.get_mut(index)) {
            gap.shrink = shrink;
        }
        let placement = PlacementContext {
            para: paragraph.para,
            pr: &paragraph.pr,
            bidi: paragraph.bidi.as_ref(),
            sg: &paragraph.sg,
            line_end: &paragraph.line_end,
            custom_gaps: &custom_gaps,
            custom_pairs: paragraph.custom_pairs.as_deref(),
            continued: paragraph.continued,
            rtl: paragraph.rtl,
            mirror: paragraph.mirror,
            pm,
            composed: &paragraph.composed,
            hyphen_run,
            hyphen_limit: paragraph.hyphen_limit,
            zone: paragraph.zone,
            index,
            para_line: line_in_paragraph,
            hanging: t.optical_margin || paragraph.para.roman_hanging,
            cap_lines: measures_caps(t),
        };
        let Some(position) = place_flow_line(cx, pen, &placement) else { return false };
        hyphen_run =
            if position.hyph && position.end > index && hyphen_source(&paragraph.sg[position.end - 1]).is_some() { hyphen_run + 1 } else { 0 };
        pen.pending = 0.0;
        let geometry = prepare_line_geometry(cx, t, &mut paragraph, position, index);
        let justification = justify_flow_line(cx, &paragraph, &geometry);
        emit_flow_line(cx, pen, &paragraph, &geometry, &justification);
        line_in_paragraph += 1;
        index = geometry.position.end;
        if index >= n {
            if emitted_empty_continuation {
                break;
            }
            emitted_empty_continuation = paragraph.sg.last().is_some_and(|g| g.ch == '\u{2028}');
            if !emitted_empty_continuation {
                break;
            }
        }
    }
    pen.pending += paragraph.para.space_after;
    true
}

/// Mojikumi: how much narrower a line ending with glyph `k` of `sg` is set by the paragraph's set
/// `rules`. With [`MojikumiRules::half_end`], a closing bracket, comma or full stop ending the line
/// is set half width, and with [`MojikumiRules::dot_end`] a middle dot loses the quarter em after
/// it, unless the glyph already lost that space (`compressed`); no Japanese–Latin space (`wakan`)
/// is left after the line's last character. Never more than the glyph's advance, and 0 for an
/// advance or a space that is not finite. `vertical`: the line is a column of vertical type
/// ([`punct_half`]).
pub(super) fn line_end_trim(sg: &[SGlyph], compressed: &[bool], wakan: &[f64], rules: MojikumiRules, k: usize, vertical: bool) -> f64 {
    let Some(g) = sg.get(k) else { return 0.0 };
    preset_end_trim(g, compressed.get(k).copied().unwrap_or(false), wakan.get(k).copied().unwrap_or(0.0), rules, g.adv, vertical)
}

fn preset_end_trim(g: &SGlyph, lost: bool, wakan: f64, rules: MojikumiRules, advance: f64, vertical: bool) -> f64 {
    let half = (!lost && rules.half_end).then(|| punct_half(g, Punct::Closing, vertical)).flatten();
    let half = half.or_else(|| (!lost && rules.dot_end).then(|| dot_quarter(g, vertical)).flatten());
    let trim = half.unwrap_or(0.0) + wakan;
    if trim.is_finite() && advance.is_finite() { trim.min(advance).max(0.0) } else { 0.0 }
}

/// How much narrower a line ending with `glyph` is set in a paragraph whose Mojikumi controls gaps:
/// by the preset's `rules`, or by the custom set's rule for a line's end, and without the change that
/// `pair` makes to the gap the break splits. `lost` and `wakan` are the glyph's [`line_end_trim`] values.
fn paired_line_end(
    para: &ParaStyle,
    glyph: &SGlyph,
    (lost, wakan): (bool, f64),
    pair: Option<mojikumi::PairSpacing>,
    rules: MojikumiRules,
    vertical: bool,
) -> f64 {
    let change = pair.map_or(0.0, |pair| pair.change);
    let trim = preset_end_trim(glyph, lost, wakan, rules, glyph.adv - change, vertical);
    mojikumi::end_credit(para.mojikumi_set.as_deref(), glyph, lost, wakan, trim, change, vertical)
}

/// How much narrower a line whose last character is glyph `k` is set: `line_end` of that glyph
/// ([`ParagraphData::line_end`]), or, with a custom set's `pairs` and a hyphen ending the line
/// (`hyphenated`), the change the set made to the gap the hyphen splits. The hyphen ends the line, so
/// the set's line-end spacing does not apply.
fn line_end_credit(line_end: &[f64], pairs: Option<&[Option<mojikumi::PairSpacing>]>, k: usize, hyphenated: bool) -> f64 {
    match pairs.filter(|_| hyphenated) {
        Some(pairs) => pairs.get(k).copied().flatten().map_or(0.0, |pair| pair.change),
        None => line_end.get(k).copied().unwrap_or(0.0),
    }
}

/// The geometry of the line of `paragraph` from glyph `index`, placed at `position`: where it
/// ends with its trailing spaces trimmed, its hyphen, its room and margins, the glyphs that hang or
/// stay out of justification, and whether it is the paragraph's last line.
fn prepare_line_geometry(cx: &Ctx<'_>, t: &TextObject, paragraph: &mut ParagraphData<'_, '_>, position: LinePosition, index: usize) -> LineGeometry {
    let para = paragraph.para;
    let sg = &paragraph.sg;
    let n = sg.len();
    let (ax0, ax1) =
        if paragraph.regions.is_some() { (position.x0 + position.ind_l, position.x1 - position.ind_r) } else { (position.x0, position.x1) };
    let width = ax1 - ax0;
    let mut trimmed = position.end;
    while trimmed > index && (sg[trimmed - 1].is_space() || sg[trimmed - 1].ch == '\u{2028}') {
        trimmed -= 1;
    }
    // A soft hyphen that no face has a hyphen for ends its line without one.
    let hyphenated = position.hyph && position.end > index;
    let hyphen = hyphenated.then(|| hyphen_glyph(&sg[position.end - 1])).filter(|h| h.gid != 0);
    let rules = MojikumiRules { wakan: !paragraph.wakan.is_empty(), ..MojikumiRules::of(para.mojikumi) }.at_line_end(paragraph.rtl);
    let last = trimmed.checked_sub(1).filter(|&k| k >= index);
    let mut end_trim = last.map_or(0.0, |k| {
        if paragraph.custom_pairs.is_some() {
            line_end_credit(&paragraph.line_end, paragraph.custom_pairs.as_deref(), k, hyphenated)
        } else if rules.trims_line_end() {
            line_end_trim(sg, &paragraph.compressed, &paragraph.wakan, rules, k, cx.vertical)
        } else {
            0.0
        }
    });
    let line_start = sg.get(index).map_or(paragraph.pr.start, |g| g.byte);
    let line_end = sg.get(position.end).map_or(paragraph.pr.end, |g| g.byte);
    let order = visual_order(paragraph.bidi.as_ref().filter(|_| !cx.vertical), paragraph.pr.start, line_start..line_end, &sg[index..position.end]);
    // The line is as wide as it is drawn: its glyphs before its trailing spaces in drawing order,
    // each tab up to its stop from where the glyphs drawn before it end, with the last glyph's end
    // trim taken off where it is drawn.
    let measured: Vec<usize> = order.iter().map(|&offset| index + offset).filter(|&j| j < trimmed).collect();
    if !cx.vertical
        && let (Some(pairs), Some(bidi)) = (&paragraph.custom_pairs, &paragraph.bidi)
        && bidi.has_rtl()
    {
        mojikumi::relocate_rtl_pairs(&mut paragraph.sg, &measured, pairs);
    }
    let sg = &paragraph.sg;
    let width_with = |end_trim: f64| {
        drawn_width(sg, &measured, &para.tabs, para.tab_interval(), position.ind_l, last.map(|k| (k, end_trim)))
            + hyphen.as_ref().map_or(0.0, |g| g.adv)
    };
    let mut measured_width = width_with(end_trim);
    // Optical Margin Alignment or Roman Hanging Punctuation: the share of a glyph that hangs.
    let share = margin_share(t, para);
    // A mark that keeps its full width where it fits, counting what hangs at the line's start as
    // room: always on a line of point type.
    if hyphen.is_none()
        && let Some(&full) = last.and_then(|k| paragraph.full_line_end.get(k))
        && full < end_trim
    {
        let full_width = width_with(full);
        let room_at_start = share.map_or(0.0, |share| {
            let line: Vec<_> = measured.iter().filter_map(|&j| sg.get(j).map(|g| (g, if j < paragraph.marker { 0.0 } else { g.adv }))).collect();
            optical_hangs(&line, share).0
        });
        if paragraph.regions.is_none() || full_width <= width + room_at_start + EPS {
            (end_trim, measured_width) = (full, full_width);
        }
    }
    // The glyphs before `stop` in visual order, each with the advance it is set with. A list
    // marker does not hang: it is counted with no width.
    let visible = |stop: usize| -> (Vec<usize>, Vec<(&SGlyph, f64)>) {
        let indices: Vec<usize> = order.iter().map(|&offset| index + offset).filter(|&j| j < stop).collect();
        let glyphs = indices
            .iter()
            .filter_map(|&j| {
                sg.get(j).map(|g| {
                    (
                        g,
                        if j < paragraph.marker {
                            0.0
                        } else if j + 1 == trimmed {
                            g.adv - end_trim
                        } else {
                            g.adv
                        },
                    )
                })
            })
            .collect();
        (indices, glyphs)
    };
    // Burasagari: a comma or full stop ending an area type line hangs outside it (Standard:
    // when it doesn't fit, counting what hangs at the line's start as room; Forced:
    // always). The rest of the line is aligned and justified without it, and it follows
    // the line's last character.
    let room_at_start = || share.map_or(0.0, |share| optical_hangs(&visible(trimmed).1, share).0);
    let hang = (paragraph.regions.is_some() && !paragraph.rtl && hyphen.is_none() && trimmed > index + 1)
        .then(|| sg.get(trimmed - 1))
        .flatten()
        .filter(|g| hangs(g, KinsokuRules::of(para)))
        .map(|g| g.adv - end_trim)
        .filter(|_| match para.burasagari {
            Burasagari::None => false,
            Burasagari::Standard => measured_width > width + room_at_start() + EPS,
            Burasagari::Forced => true,
        });
    let body = if hang.is_some() { trimmed - 1 } else { trimmed };
    let render_width = measured_width - hang.unwrap_or(0.0);
    // The glyphs before the line's trailing spaces (and its burasagari mark), in the order
    // they are drawn.
    let (drawn, mut visible) = visible(body);
    // Optical Margin Alignment: the glyphs at the ends of a line hang outside its margins
    // by `opt_l` and `opt_r`. The line is aligned and justified in a measure that much
    // wider at each end. A left-aligned line then hangs only at its left, a right-aligned
    // line hangs only at its right, and centered and justified lines hang at both; Auto
    // aligns a right-to-left line at its right. A right-to-left line is read from right to
    // left ([`optical_hangs_rtl`]). A line that ends in a burasagari mark hangs only at its
    // left. Justification adds no space after a punctuation mark hanging at the left, nor
    // before one hanging at the right (`held`). A letter that hangs by part of its width
    // keeps its gaps. Glyph Scaling leaves the glyphs that hang (`hung`) at their width, so
    // they hang exactly by their published share. Roman Hanging Punctuation (a paragraph
    // attribute) hangs the same punctuation by the same amounts, and no letters; with
    // Optical Margin Alignment on as well, the letters hang too.
    let (opt_l, opt_r, held, hung) = if let Some(share) = share {
        if let Some(hyphen) = &hyphen {
            visible.push((hyphen, hyphen.adv));
        }
        let (left, right, left_count, right_count) =
            if paragraph.rtl && !cx.vertical { optical_hangs_rtl(&visible, share) } else { optical_hangs(&visible, share) };
        let (right, right_count) = if hang.is_some() { (0.0, 0) } else { (right, right_count) };
        let (held, hung) = held_and_hung(&drawn, &visible, left_count, right_count);
        (left, right, held, hung)
    } else {
        (0.0, 0.0, Vec::new(), Vec::new())
    };
    // Justification adds nothing to the list marker's glyphs.
    let mut held = held;
    held.extend(index..paragraph.marker.min(body));
    // A line a soft return ends is justified as a wrapped one is: only the paragraph's last line
    // keeps the alignment of Justify Left, Center or Right. A paragraph that ends in a soft return
    // ends with the empty line after it (`run_paragraph_lines`).
    let soft_return = position.end > index && sg.get(position.end - 1).is_some_and(|g| g.ch == '\u{2028}');
    let last_of_para = position.end >= n && !soft_return;
    // The tracking after the line's last character: an aligned line is measured without it. The
    // page of users' `.ai` files sets a centred line of tracked type half that tracking right of
    // where a line measured with it goes, and a right-aligned one the whole tracking right (in
    // lines that end a paragraph). The last character is the last one the line draws before a
    // paragraph's end, a forced line break, or the spaces the layout wraps the line at (they hang
    // past it). Spaces or a tab typed before a paragraph's end or a forced line break are the
    // line's last characters, and the letter before them keeps its tracking: the page counts it in
    // the 2 lines of the files that end so. Forced line breaks and wraps aren't in the files; they
    // take the rule so that turning a wrap into a forced line break or a new paragraph (Break
    // Text, Convert To Point Type) keeps the line where it was. A line a hyphen ends, one whose
    // last character hangs, and vertical and right-to-left lines keep the tracking.
    let tail = sg.get(trimmed..position.end).unwrap_or_default();
    let ends_drawn = ends_as_drawn(tail, position.end < n);
    let aligned_end = shown_end(sg, index..trimmed, ends_drawn)
        .checked_sub(1)
        .and_then(|k| sg.get(k))
        .filter(|g| trimmed > index && !g.level.is_rtl() && !cx.vertical && !paragraph.rtl && hyphen.is_none() && hang.is_none() && opt_r == 0.0);
    // Spaces typed before a paragraph's end or a forced line break count in the line's width, less
    // the tracking after the last one: the page of users' `.ai` files sets a centred line that ends
    // so half their width left of where the line without them goes. Spaces at a wrap hang past the
    // line, and a tab among them keeps the line as it was (none in the files). In area type they
    // count only as far as the frame has room, so they never push the line out of it.
    let typed = match tail.split_last() {
        Some((last, before)) if !ends_drawn => {
            if last.ch == '\u{2028}' {
                before
            } else {
                tail
            }
        }
        _ => &[],
    };
    let typed_last = typed.last().filter(|_| typed.iter().all(|g| g.ch != '\t'));
    let trailing = match (aligned_end, typed_last) {
        (Some(_), Some(last)) => {
            let spaces: f64 = typed.iter().map(|g| g.adv).sum();
            let tracking = if last.tracking.is_finite() { last.tracking } else { 0.0 };
            let counted = if spaces.is_finite() { tracking - spaces } else { 0.0 };
            if paragraph.regions.is_some() { counted.max((render_width - width).min(0.0)) } else { counted }
        }
        (Some(g), None) if ends_drawn && g.tracking.is_finite() => g.tracking,
        _ => 0.0,
    };
    paragraph.limit_flex(index..body, last, end_trim);
    LineGeometry {
        position,
        index,
        trimmed,
        body,
        end_trim,
        hyphen,
        ax0,
        ax1,
        width,
        render_width,
        trailing,
        order,
        drawn,
        opt_l,
        opt_r,
        held,
        hung,
        last_of_para,
    }
}

fn drawn_after(index: usize, glyph: usize, after: &[Option<usize>]) -> Option<usize> {
    glyph.checked_sub(index).and_then(|offset| after.get(offset).copied().flatten())
}

// The next drawn glyph after `glyph` that is not a zero-width format control.
fn visible_after(index: usize, glyph: usize, after: &[Option<usize>], sg: &[SGlyph]) -> Option<usize> {
    let mut next = drawn_after(index, glyph, after);
    for _ in 0..after.len() {
        match next {
            Some(n) if sg.get(n).is_some_and(|g| is_format_control(g.ch)) => next = drawn_after(index, n, after),
            _ => break,
        }
    }
    next
}

// The glyph after which a gap between drawn glyphs opens, and the visible glyph that follows it
// with its index: not a held glyph, and never a zero-width format control on either side.
fn gap_pair<'a>(glyph: usize, held: &[usize], after: &[Option<usize>], index: usize, sg: &'a [SGlyph]) -> Option<(&'a SGlyph, &'a SGlyph, usize)> {
    if held.contains(&glyph) {
        return None;
    }
    let a = sg.get(glyph).filter(|a| !is_format_control(a.ch))?;
    visible_after(index, glyph, after, sg).and_then(|next| sg.get(next).map(|b| (a, b, next)))
}

// Are `a` and `b` glyphs of the same warichu block? Right to left, the bidi order can draw a
// block's first glyph after the others, so the glyph drawn second need not continue the block.
fn same_warichu_block(a: &SGlyph, b: &SGlyph) -> bool {
    a.wari.zip(b.wari).is_some_and(|(first, second)| first.start == second.start)
}

// Is glyph `next` drawn inside a block the line has already started: a tate-chu-yoko glyph after
// its block's first, or a warichu glyph drawn after another glyph of its block (`begun`, by offset
// from the line's first glyph, from [`blocks_begun`])? A warichu block starts at the first of its
// glyphs drawn on the line, which right to left is not the block's first glyph.
fn continues_drawn_block(next: usize, index: usize, begun: &[bool], sg: &[SGlyph]) -> bool {
    let Some(b) = sg.get(next) else { return false };
    match (b.wari, next.checked_sub(index).and_then(|k| begun.get(k))) {
        (Some(_), Some(&begun)) => begun,
        _ => b.continues_block(),
    }
}

// The warichu glyphs of `line` drawn after another glyph of their block, by offset from the line's
// first glyph. A block the bidi order interleaves with another keeps its start.
fn blocks_begun(line: &LineGeometry, sg: &[SGlyph]) -> Vec<bool> {
    let len = line.body.saturating_sub(line.index);
    // Each glyph's block, as the offset of the block's first glyph: a block's glyphs are neighbors
    // in `sg`, and a block stays on one line.
    let mut first: Vec<usize> = Vec::with_capacity(len);
    for k in 0..len {
        let pair = k.checked_sub(1).and_then(|p| sg.get(line.index + p)).zip(sg.get(line.index + k));
        let block = match first.last() {
            Some(&f) if pair.is_some_and(|(a, b)| same_warichu_block(a, b)) => f,
            _ => k,
        };
        first.push(block);
    }
    let mut started = vec![false; len];
    let mut begun = vec![false; len];
    for &j in &line.drawn {
        let Some(k) = j.checked_sub(line.index).filter(|_| sg.get(j).is_some_and(|g| g.wari.is_some())) else { continue };
        let Some(&f) = first.get(k) else { continue };
        if let (Some(seen), Some(slot)) = (started.get(f).copied(), begun.get_mut(k)) {
            *slot = seen;
        }
        if let Some(seen) = started.get_mut(f) {
            *seen = true;
        }
    }
    begun
}

// Japanese (and Chinese) lines are justified between their characters (JLREQ 3.8): the
// gaps next to a CJK character, not inside a Latin word, a tate-chu-yoko or warichu block or a
// shaped cluster. `begun` holds the warichu glyphs drawn inside a block already started
// ([`blocks_begun`]).
pub(super) fn is_cjk_gap(glyph: usize, held: &[usize], (after, begun): (&[Option<usize>], &[bool]), index: usize, sg: &[SGlyph]) -> bool {
    gap_pair(glyph, held, after, index, sg).is_some_and(|(a, b, next)| {
        a.byte != b.byte
            && !a.is_space()
            && !b.is_space()
            && !same_warichu_block(a, b)
            && a.ch != '\t'
            && (is_cjk(a.ch) || is_cjk(b.ch))
            && !continues_drawn_block(next, index, begun, sg)
    }) && !in_pair(glyph, index, after, sg)
}

// Bunri-Kinshi: are glyph `glyph` and the glyph drawn after it in the two halves of an inseparable
// pair? Justification adds no space between them. The halves are neighboring clusters: the
// earlier one's last glyph keeps the next, and the later one starts right after it. Right to left,
// the clusters are drawn in the other order, each with its glyphs in logical order, so the two
// drawn neighbors need not be neighbors in `sg`.
fn in_pair(glyph: usize, index: usize, after: &[Option<usize>], sg: &[SGlyph]) -> bool {
    let Some(next) = drawn_after(index, glyph, after) else {
        return false;
    };
    let (Some(a), Some(b)) = (sg.get(glyph), sg.get(next)) else {
        return false;
    };
    if a.byte == b.byte {
        return false;
    }
    let (first, later) = if a.byte < b.byte { (glyph, b.byte) } else { (next, a.byte) };
    let byte = sg.get(first).map_or(0, |g| g.byte);
    let last = first + sg.iter().skip(first + 1).take_while(|g| g.byte == byte).count();
    sg.get(last).is_some_and(|g| g.keeps_next) && sg.get(last + 1).is_some_and(|g| g.byte == later)
}

// Single Word Justification's Full Justify spreads a line's leftover room over the gaps between
// its drawn glyphs: not after a held glyph, nor inside a tate-chu-yoko block (one cell) or a
// warichu block (set as one piece), a shaped cluster, whose glyphs (a letter and its combining marks, a conjunct and its matra) stay
// together, or an inseparable pair. On a line that ends in a drawn hyphen, the gap before the
// hyphen counts too: it follows the line's last visible glyph. `begun` is as for [`is_cjk_gap`].
pub(super) fn is_letter_gap(
    glyph: usize,
    held: &[usize],
    (after, begun): (&[Option<usize>], &[bool]),
    index: usize,
    sg: &[SGlyph],
    hyphen: bool,
) -> bool {
    if held.contains(&glyph) || sg.get(glyph).is_none_or(|a| is_format_control(a.ch)) || in_pair(glyph, index, after, sg) {
        return false;
    }
    match gap_pair(glyph, held, after, index, sg) {
        Some((a, b, next)) => a.byte != b.byte && !same_warichu_block(a, b) && !continues_drawn_block(next, index, begun, sg),
        None => hyphen,
    }
}

// The glyphs of a justified line that keep their natural advance, by offset from the line's first
// glyph: on a line with a tab of its own (not a list marker's), every glyph drawn up to and
// including the last such tab, so the tabs keep their stops and leaders. Justification spreads the
// line's room over the glyphs drawn after that tab. Empty on a line without such a tab.
fn tab_fixed_glyphs(paragraph: &ParagraphData<'_, '_>, line: &LineGeometry) -> Vec<bool> {
    let sg = &paragraph.sg;
    let Some(last) = line.drawn.iter().rposition(|&j| j >= paragraph.marker && sg.get(j).is_some_and(|g| g.ch == '\t' && g.len > 0)) else {
        return Vec::new();
    };
    let mut fixed = vec![false; line.body.saturating_sub(line.index)];
    for &j in line.drawn.iter().take(last + 1) {
        if let Some(slot) = j.checked_sub(line.index).and_then(|k| fixed.get_mut(k)) {
            *slot = true;
        }
    }
    fixed
}

// Does justification leave glyph `glyph` of the line starting at `index` at its natural advance
// (see [`tab_fixed_glyphs`])?
fn is_tab_fixed(fixed: &[bool], index: usize, glyph: usize) -> bool {
    glyph.checked_sub(index).and_then(|k| fixed.get(k)).copied().unwrap_or(false)
}

// The natural width of justified area type `line` with a tab, as [`emit_flow_line`] draws it from
// the line's start: its glyphs in drawing order, each tab up to its stop from where the glyphs
// drawn before it end, aligning the glyphs drawn after it, then the line's hyphen.
fn tabbed_natural_width(paragraph: &ParagraphData<'_, '_>, line: &LineGeometry, fixed: &[bool]) -> f64 {
    let sg = &paragraph.sg;
    let start = line.ax0 - line.opt_l;
    let mut x = start;
    let measured = line.measured();
    for (k, &j) in measured.iter().enumerate().filter(|&(_, &j)| j < line.body) {
        let Some(g) = sg.get(j) else { continue };
        x += if g.ch == '\t' && g.len > 0 && is_tab_fixed(fixed, line.index, j) {
            tab_advance(&paragraph.para.tabs, paragraph.para.tab_interval(), line.position.x0, x + line.opt_l, drawn_after_tab(sg, &measured, k)).0
        } else if j + 1 == line.trimmed {
            g.adv - line.end_trim
        } else {
            g.adv
        };
    }
    x - start + line.hyphen.as_ref().map_or(0.0, |h| h.adv)
}

// May a pushed-in line close a CJK gap after `g`? Not after a list marker or an inline graphic,
// which the push-in's room does not count either.
fn may_squeeze(g: &SGlyph) -> bool {
    g.len > 0 && g.inline.is_none()
}

// How much a pushed-in line's `squeeze` adds to the CJK gap after `g`.
fn squeeze_after(g: &SGlyph, squeeze: f64, vertical: bool) -> f64 {
    if may_squeeze(g) { squeeze * em_along(g, vertical) } else { 0.0 }
}

// The glyphs of `drawn` that justification adds no space after, and those that hang at a margin,
// where `left_count` and `right_count` of `visible` (they, and the hyphen after them) hang.
fn held_and_hung(drawn: &[usize], visible: &[(&SGlyph, f64)], left_count: usize, right_count: usize) -> (Vec<usize>, Vec<usize>) {
    let count = visible.len();
    let punctuation = |k: usize| visible.get(k).is_some_and(|&(g, _)| optical_punct(g));
    let pick = |takes: &dyn Fn(usize) -> bool| drawn.iter().enumerate().filter(|&(k, _)| takes(k)).map(|(_, &j)| j).collect();
    let held = pick(&|k| (k < left_count && punctuation(k)) || (right_count > 0 && k + 1 + right_count >= count && punctuation(k + 1)));
    (held, pick(&|k| k < left_count || (right_count > 0 && k + right_count >= count)))
}

// What justification may change of glyph `j`: nothing of a `held` glyph, and no glyph
// scaling of a `hung` one.
fn flow_line_flex(glyph: usize, flex: &[Flex], held: &[usize], hung: &[usize], custom: bool) -> Flex {
    if held.contains(&glyph) {
        return Flex::default();
    }
    let mut value = flex.get(glyph).copied().unwrap_or_default();
    if custom {
        value.word = (0.0, 0.0);
        value.letter = (0.0, 0.0);
    }
    if hung.contains(&glyph) {
        value.glyph = (0.0, 0.0);
    }
    value
}

/// How `line` of `paragraph` is aligned: where it starts, what justification adds to its spaces,
/// gaps and glyphs, its kashidas, and, in right-aligned area type, its last tab, which takes the
/// text after it to the right edge.
fn justify_flow_line(cx: &Ctx<'_>, paragraph: &ParagraphData<'_, '_>, line: &LineGeometry) -> LineJustification {
    let para = paragraph.para;
    let sg = &paragraph.sg;
    let (held, hung) = (&line.held, &line.hung);
    let room = line.width + line.opt_l + line.opt_r;
    let (mut align, mut justify) = match para.justify {
        Justify::Auto => (if paragraph.rtl { 2 } else { 0 }, false),
        Justify::Left => (0, false),
        Justify::Center => (1, false),
        Justify::Right => (2, false),
        Justify::JustifyLeft => (0, !line.last_of_para),
        Justify::JustifyCenter => (1, !line.last_of_para),
        Justify::JustifyRight => (2, !line.last_of_para),
        Justify::JustifyAll => (0, true),
    };
    justify &= paragraph.regions.is_some();
    // A tab keeps its stop: the glyphs drawn up to a line's last tab keep their advances, and the
    // ones after it take the line's room.
    let fixed = tab_fixed_glyphs(paragraph, line);
    let free = |j: usize| !is_tab_fixed(&fixed, line.index, j);
    let is_space = |j: usize| j >= paragraph.marker && free(j) && is_word_space(&sg[j]);
    // A gap that justification adds between two glyphs goes into the advance of the one
    // drawn first: `drawn_after(j)` is the glyph drawn right after glyph `j`, which in a
    // right-to-left line comes before it in the text.
    let mut after: Vec<Option<usize>> = vec![None; line.body.saturating_sub(line.index)];
    for (&a, &b) in line.drawn.iter().zip(line.drawn.iter().skip(1)) {
        if let Some(slot) = after.get_mut(a - line.index) {
            *slot = Some(b);
        }
    }
    let begun = blocks_begun(line, sg);
    let is_cjk = |j: usize| free(j) && is_cjk_gap(j, held, (&after, &begun), line.index, sg);
    let mut spaces = (line.index..line.body).filter(|&j| is_space(j)).count();
    let mut cjk_gaps = (line.index..line.body).filter(|&j| is_cjk(j)).count();
    // Single Word Justification: a justified line holding one word (no word space) is
    // spread between its letters (Full Justify) or aligned. A tab separates two words.
    let single_word = justify && fixed.is_empty() && spaces == 0 && cjk_gaps == 0;
    (align, justify) = match (single_word, para.justification.single_word) {
        (false, _) | (true, SingleWordJustify::FullJustify) => (align, justify),
        (true, SingleWordJustify::AlignLeft) => (0, false),
        (true, SingleWordJustify::AlignCenter) => (1, false),
        (true, SingleWordJustify::AlignRight) => (2, false),
    };
    // The every-line composer closes a custom set's gaps to fit a line that is aligned rather than
    // spread too, the last one or one word: such a line closes them here. As on any aligned line, the
    // tracking after its last character takes none of the room.
    let closes = !justify
        && matches!(para.justify, Justify::JustifyLeft | Justify::JustifyCenter | Justify::JustifyRight | Justify::JustifyAll)
        && paragraph.composed.is_some()
        && paragraph.custom_pairs.is_some()
        && line.render_width - line.trailing > room + EPS;
    justify |= closes;
    let measure = room;
    let room = if closes { room + line.trailing } else { room };
    // Insert Kashidas: the Arabic words of a horizontal line take its room on kashidas,
    // and the word spaces and gaps take what is left.
    // On a line with a tab, the kashidas go in the text after its last tab, when that text is one
    // run of characters.
    let kashida_range = if fixed.is_empty() {
        Some(line.index..line.body)
    } else {
        let start = (line.index..line.body).find(|&j| free(j)).unwrap_or(line.body);
        let end = (line.index..line.body).rev().find(|&j| free(j)).map_or(start, |j| j + 1);
        (start..end).all(free).then_some(start..end)
    };
    // A justified line with a tab is as wide as it is drawn: in a right-to-left line its tabs are
    // drawn in another order than the one the line was measured in.
    let natural = if justify && !fixed.is_empty() { tabbed_natural_width(paragraph, line, &fixed) } else { line.render_width };
    let kashidas = if let Some(range) = kashida_range.filter(|r| justify && !cx.vertical && !r.is_empty() && room > natural + EPS) {
        kashida::plan(cx.text, sg, range, para.kashida, room - natural, |byte| cx.style_at(byte).kashidas)
    } else {
        Vec::new()
    };
    let width = natural + kashidas.iter().map(|k| k.1).sum::<f64>();
    let pushed_in = line.position.pushed_in && paragraph.regions.is_some() && width > room + EPS;
    // Whether the preset gives the gap after each glyph its range.
    let mut preset_gaps = vec![];
    let (mut custom_gaps, custom_start, custom_end) = if let Some(pairs) = paragraph.custom_pairs.as_deref().filter(|_| justify || pushed_in) {
        let mut eligible: Vec<_> = (line.index..line.body)
            .map(|j| {
                if !free(j) || held.contains(&j) {
                    return None;
                }
                let next = drawn_after(line.index, j, &after)?;
                let logical = mojikumi::drawn_pair_index(sg, j, next)?;
                pairs.get(logical).copied().flatten()
            })
            .collect();
        preset_gaps = eligible.iter().map(|gap| gap.is_some_and(|gap| gap.preset)).collect();
        // The advance of glyph `j` that glyph scaling and letter spacing leave at their Minimum.
        let narrowed = |j: usize| {
            let controlled = eligible.get(j - line.index).is_some_and(Option::is_some);
            sg[j].adv - mojikumi::narrowing_loss(&paragraph.flex, j, controlled)
        };
        let edges = para.mojikumi_set.as_ref().map_or([None, None], |set| {
            let start = (!paragraph.rtl && line.index < line.trimmed && free(line.index) && !held.contains(&line.index))
                .then(|| mojikumi::edge_spacing(set, &sg[line.index], true, narrowed(line.index), cx.vertical))
                .flatten();
            let end = line
                .trimmed
                .checked_sub(1)
                .filter(|&j| line.hyphen.is_none() && j >= line.index && free(j) && !held.contains(&j))
                .and_then(|j| mojikumi::edge_spacing(set, &sg[j], false, narrowed(j) - line.end_trim, cx.vertical));
            [start, end]
        });
        eligible.extend(edges);
        let mut fitted = mojikumi::fit_pairs(&eligible, room - width);
        let end = fitted.pop().flatten().unwrap_or(0.0);
        let start = fitted.pop().flatten().unwrap_or(0.0);
        (fitted, start, end)
    } else {
        (vec![], 0.0, 0.0)
    };
    let controlled_gaps: Vec<bool> = custom_gaps.iter().map(Option::is_some).collect();
    let controlled = |j: usize| controlled_gaps.get(j - line.index).copied().unwrap_or(false);
    // A line that is spread spreads a preset's gaps past their ranges like its other CJK gaps.
    let width = width + custom_gaps.iter().flatten().sum::<f64>() + custom_start + custom_end;
    let spread = |j: usize| justify && room > width && preset_gaps.get(j - line.index).copied().unwrap_or(false) && is_cjk(j);
    for j in (line.index..line.body).filter(|&j| controlled(j)) {
        spaces -= usize::from(is_space(j));
        cjk_gaps -= usize::from(is_cjk(j) && !spread(j));
    }
    let (mut per_space, mut per_gap, mut per_cjk) = (0.0, 0.0, 0.0);
    let mut fit = LineFit::default();
    let mut squeeze = 0.0;
    // What the word spaces and letters of a line that closes its gaps give back too.
    let mut closed = 0.0;
    // Kinsoku Shori Type: a line of area type that pushed characters in is wider than its
    // measure, and closes its gaps next to CJK characters to fit, however it is aligned: each by
    // the same share of the em of the glyph before it, at most [`PUSH_IN_SQUEEZE`].
    let pushed_in = pushed_in && (cjk_gaps > 0 || custom_gaps.iter().any(Option::is_some));
    if pushed_in {
        let ems: f64 =
            (line.index..line.body).filter(|&j| is_cjk(j) && !controlled(j) && may_squeeze(&sg[j])).map(|j| em_along(&sg[j], cx.vertical)).sum();
        if ems > EPS && width > room {
            squeeze = ((room - width) / ems).max(-PUSH_IN_SQUEEZE);
        }
    } else if justify && (room - width).abs() > EPS {
        // What justification may change of each glyph: nothing of one drawn up to the last tab.
        let line_flex = || -> Vec<Flex> {
            (line.index..line.body)
                .map(|j| if free(j) { flow_line_flex(j, &paragraph.flex, held, hung, controlled(j)) } else { Flex::default() })
                .collect()
        };
        if cjk_gaps > 0 && room > width {
            // Spread over the CJK gaps and the word spaces alike.
            per_space = (room - width) / (cjk_gaps + spaces) as f64;
            per_cjk = per_space;
            for (offset, gap) in custom_gaps.iter_mut().enumerate() {
                if spread(line.index + offset) {
                    *gap = gap.map(|gap| gap + per_cjk);
                }
            }
        } else if spaces > 0 {
            // Word spacing, letter spacing and glyph scaling within their ranges, then the
            // word spaces alone; composed lines may shrink word spaces (never below zero).
            let flex = line_flex();
            let floor = (line.index..line.body).filter(|&j| is_space(j) && !controlled(j)).map(|j| sg[j].adv).fold(f64::MAX, f64::min);
            fit = fit_line(&flex, room - width, spaces, floor);
            if closes {
                closed = (line.index..line.body)
                    .zip(&flex)
                    .filter(|&(j, _)| free(j))
                    .map(|(j, f)| if is_space(j) && !controlled(j) { fit.space(f) } else { fit.letter(f) + fit.glyph(f) })
                    .sum();
            }
        } else if room > width {
            // One word: its letter spacing and glyph scaling, then the gaps between its glyphs.
            let flex = line_flex();
            fit = fit_line(&flex, room - width, 0, 0.0);
            let used: f64 = flex.iter().map(|f| fit.letter(f) + fit.glyph(f)).sum();
            let rest = room - width - used;
            let hyphen = line.hyphen.is_some();
            let gaps = (line.index..line.body)
                .filter(|&j| free(j) && !controlled(j) && is_letter_gap(j, held, (&after, &begun), line.index, sg, hyphen))
                .count();
            if gaps > 0 && rest > EPS {
                per_gap = rest / gaps as f64;
            }
        }
    }
    let position = &line.position;
    // Right-aligned area type with a tab: the text before the last tab sits at its stops, from the
    // left edge, and the text after it against the right edge, as Illustrator's own layout in a
    // user's `.ai` sets a price list. Centred and justified lines are aligned as a whole.
    let last_tab = (para.justify == Justify::Right && !justify && !paragraph.rtl && paragraph.regions.is_some())
        // A tab ending the line counts: its text sits at the left edge, the tab up to the right one.
        .then(|| (line.index..line.position.end).rev().find(|&j| sg.get(j).is_some_and(|g| g.ch == '\t' && g.len > 0)))
        .flatten();
    // An aligned line is as wide as its characters without the tracking after the last one.
    let trailing = if (justify && !closes) || pushed_in { 0.0 } else { line.trailing };
    let width = width + closed - trailing;
    let start_x = if (justify && !closes) || pushed_in || last_tab.is_some() {
        line.ax0 - line.opt_l
    } else if paragraph.regions.is_none() {
        match align {
            0 => position.ind_l - line.opt_l,
            1 => (position.ind_l - line.opt_l - position.ind_r + line.opt_r - width) * 0.5,
            _ => -position.ind_r + line.opt_r - width,
        }
    } else {
        match align {
            0 => line.ax0 - line.opt_l,
            1 => line.ax0 - line.opt_l + (measure - width) * 0.5,
            _ => line.ax1 + line.opt_r - width,
        }
    };
    LineJustification {
        per_space,
        per_gap,
        per_cjk,
        squeeze,
        fit,
        custom_gaps,
        custom_start,
        custom_end,
        start_x,
        after,
        begun,
        kashidas,
        last_tab,
        trailing,
        fixed,
    }
}

/// Indices of measured glyphs after a tab, in drawing order. An all-whitespace line has
/// no measured glyphs, so do not scan its remaining spaces and tabs for every tab stop.
fn measured_tab_remainder(order: impl Iterator<Item = usize>, index: usize, trimmed: usize) -> impl Iterator<Item = usize> {
    order.take(if index == trimmed { 0 } else { usize::MAX }).map(move |offset| index + offset).filter(move |&j| j < trimmed)
}

/// The advance and leader of tab `glyph_index` of `line`, drawn at `order_index` of
/// [`LineGeometry::order`], at pen position `x`: up to its stop ([`tab_advance`], measured from
/// `tab_origin` less `tab_shift`, aligning the glyphs drawn after it), or, for the last tab of
/// right-aligned area type ([`LineJustification::last_tab`]), up to where the rest of the line
/// ends on the right edge. The tab after a list marker keeps the width `prepend_marker` gave it
/// (`advance`).
fn tab_glyph<'p>(
    paragraph: &'p ParagraphData<'_, '_>,
    line: &LineGeometry,
    justification: &LineJustification,
    (glyph_index, order_index): (usize, usize),
    x: f64,
    (tab_origin, tab_shift): (f64, f64),
    advance: f64,
) -> (f64, &'p str) {
    let sg = &paragraph.sg;
    // The tab of a list marker keeps the width `prepend_marker` gave it.
    if !sg.get(glyph_index).is_some_and(|g| g.len > 0) {
        return (advance, "");
    }
    let rest = measured_tab_remainder(line.order.iter().skip(order_index + 1).copied(), line.index, line.trimmed).filter_map(|j| sg.get(j));
    let (advance, leader) = tab_advance(&paragraph.para.tabs, paragraph.para.tab_interval(), tab_origin, x - tab_shift, rest);
    if justification.last_tab != Some(glyph_index) {
        return (advance, leader);
    }
    // The width of what follows up to the line's end (nothing, when the tab ends the line), with
    // the hyphen a hyphenated line ends with, and without the tracking after its last character,
    // as a right-aligned line is measured.
    let after = sg.get(glyph_index + 1..line.trimmed).unwrap_or_default();
    let hyphen = line.hyphen.as_ref().map_or(0.0, |g| g.adv);
    let rest = if after.is_empty() { 0.0 } else { after.iter().map(|g| g.adv).sum::<f64>() - line.end_trim + hyphen - justification.trailing };
    ((line.ax1 + line.opt_r - rest - x).max(0.0), leader)
}

/// How much of the gap after each glyph of `line`, up to its body's end, comes off the mark after
/// that gap ([`mark_share`]). Empty when the line closes no gap.
fn mark_shares(paragraph: &ParagraphData<'_, '_>, line: &LineGeometry, justification: &LineJustification, vertical: bool) -> Vec<f64> {
    if !justification.custom_gaps.iter().flatten().any(|&spacing| spacing < 0.0) {
        return vec![];
    }
    let mut shares = vec![0.0; justification.custom_gaps.len()];
    let mut following = 0.0;
    for (offset, (share, spacing)) in shares.iter_mut().zip(&justification.custom_gaps).enumerate().rev() {
        let j = line.index + offset;
        let spacing = spacing.filter(|_| !is_tab_fixed(&justification.fixed, line.index, j));
        *share = spacing.map_or(0.0, |spacing| mark_share(paragraph, line, justification, j, (spacing, following), vertical));
        following = *share;
    }
    shares
}

/// How much of the gap after glyph `j`, which `line` changes by `spacing`, comes off the opening
/// bracket or middle dot after it: what the space after `j` does not cover, up to the space left
/// before the mark's ink at the glyph scaling the line gives it, and to the advance the line leaves
/// the mark, which negative tracking can narrow. So `j` keeps its ink in its own advance.
/// `following` is how much of the gap after the mark comes off the glyph after that gap.
fn mark_share(
    paragraph: &ParagraphData<'_, '_>,
    line: &LineGeometry,
    justification: &LineJustification,
    j: usize,
    (spacing, following): (f64, f64),
    vertical: bool,
) -> f64 {
    let next = j + 1;
    let after = mojikumi::pair_before(paragraph.custom_pairs.as_deref(), next).and_then(|gap| gap.before_mark);
    let (Some(after), Some(mark)) = (after, paragraph.sg.get(next)) else { return 0.0 };
    // What else the line takes off the mark: its fitted scaling and letter spacing, the gap after it
    // and its end trim.
    let (mut scale, mut changed) = (1.0, line_end_gap(paragraph, line, justification, next).1);
    if next < line.body && !is_tab_fixed(&justification.fixed, line.index, next) {
        let custom = justification.custom_gaps.get(next - line.index).copied().flatten();
        let flex = flow_line_flex(next, &paragraph.flex, &line.held, &line.hung, custom.is_some());
        scale = justification.fit.glyph_scale(&flex);
        let gap = custom.unwrap_or_else(|| justified_flow_gap(paragraph, line, justification, mark, next, vertical));
        changed += justification.fit.glyph(&flex) + justification.fit.letter(&flex).min(0.0) + (gap + following).min(0.0);
    }
    let space = (mojikumi::leading_space(mark, vertical) * scale).min(mark.adv + changed);
    (-spacing - after).min(space).max(0.0)
}

/// Emit `glyph` of a line placed by `transform` at `origin` with `advance` along the line. `shift`
/// is how far the line moves it from `origin`: over its Insert Aki, and back into a gap that closes
/// before it. `scale` is the glyph scaling a justified line adds to it. A warichu
/// glyph is drawn at its place in its block instead: the block starts where the first of its glyphs
/// drawn on the line is placed (`blocks` holds the byte naming each block of the line and where it
/// starts, kept when the bidi order draws another block's glyphs between two of its own), and the
/// glyph sits on the baseline of its block line, measured from where Character Alignment sets the
/// block on the line (`origin`), with its own advance for the caret, selection and hit testing.
fn emit_line_glyph(
    cx: &mut Ctx<'_>,
    glyph: &SGlyph,
    (transform, origin, advance): (Affine, Point, f64),
    blocks: &mut Vec<(usize, f64)>,
    line_index: usize,
    (shift, scale): (f64, f64),
) {
    let Some(w) = glyph.wari else {
        cx.emit(glyph, transform, origin, 0.0, advance, line_index);
        // Its own width starts where the glyph is drawn, with the Aki kept at its width.
        let own_shift = cx.own_width_shift(glyph, shift);
        if let Some(out) = cx.out.glyphs.last_mut() {
            out.scale = scale;
            out.width_start += own_shift;
            if glyph.turn.is_some() {
                out.width_start += transform.translation().x - origin.x;
            }
        }
        return;
    };
    let start = match blocks.iter().find(|(byte, _)| *byte == w.start) {
        Some(&(_, at)) => at,
        None => {
            blocks.push((w.start, origin.x));
            origin.x
        }
    };
    let at = Point::new(start + w.along, origin.y + w.across);
    cx.emit(glyph, Affine::translate(at.to_vec2()), at, 0.0, w.advance, line_index);
}

/// Kurikaeshi Moji Shori (Paragraph panel menu): the glyph drawn in place of `g`, the first glyph of
/// a line, when `g` is a repeat mark, and the character it shows: the character [`repeated_char`]
/// gives for the character `base` finds before the mark, shaped in the mark's style with the type's
/// features (so vertical type gets the font's vertical forms), from the same face, with the mark's
/// advance and place, so the line breaks stay as they are. ゝ or ヽ followed by a combining voicing
/// mark (U+3099) in one glyph counts as ゞ or ヾ. None when `g` is no repeat mark, belongs to a
/// tate-chu-yoko or warichu block, holds other characters with the mark, shares its cluster with the
/// glyph after it (`next`), `base` gives None, nothing before it fits, or the face draws the
/// character with no glyph or with more than one. `base` runs only for a repeat mark.
pub(super) fn repeat_mark_glyph(
    cx: &Ctx<'_>,
    g: &SGlyph,
    next: Option<&SGlyph>,
    base: impl FnOnce() -> Option<Option<char>>,
) -> Option<(SGlyph, char)> {
    if g.tcy.is_some() || g.wari.is_some() || g.inline.is_some() || !matches!(g.ch, '々' | 'ゝ' | 'ゞ' | 'ヽ' | 'ヾ') {
        return None;
    }
    if next.is_some_and(|n| n.byte == g.byte) {
        return None;
    }
    let mark = match cx.text.get(g.byte..g.byte + g.len)? {
        "ゝ\u{3099}" => 'ゞ',
        "ヽ\u{3099}" => 'ヾ',
        cluster if cluster.len() == g.ch.len_utf8() => g.ch,
        _ => return None,
    };
    let c = repeated_char(base()?, "", mark)?;
    let mut buf = [0; 4];
    let s: &str = c.encode_utf8(&mut buf);
    let mut shaped = Vec::with_capacity(1);
    shape_range(cx.db, s, 0..s.len(), &[(0..s.len(), cx.style_at(g.byte))], &[], &cx.opts.features, &[], &mut shaped);
    let [one] = shaped.as_slice() else { return None };
    (one.gid != 0 && one.face.id() == g.face.id()).then(|| (SGlyph { gid: one.gid, ..g.clone() }, c))
}

/// Kurikaeshi Moji Shori: the glyph drawn in place of glyph `first` of `paragraph`, the first
/// character of a line that ends before glyph `end`, when the paragraph has the setting on and
/// [`repeat_mark_glyph`] gives one for the character before it in the paragraph, or the paragraph's
/// `lead` before a paragraph that continues from the frame before ([`TextObject::first_para_lead`]);
/// it is recorded in [`crate::TextLayout::repeat_marks`].
fn line_start_repeat(cx: &mut Ctx<'_>, paragraph: &ParagraphData<'_, '_>, first: usize, end: usize) -> Option<SGlyph> {
    if !paragraph.para.kurikaeshi_moji_shori || first >= end {
        return None;
    }
    let g = paragraph.sg.get(first)?;
    let text = cx.text;
    let (glyph, c) = repeat_mark_glyph(cx, g, paragraph.sg.get(first + 1), || paragraph.repeat_base_before(text, g.byte))?;
    cx.out.repeat_marks.push((g.byte, c));
    Some(glyph)
}

fn justified_flow_gap(
    paragraph: &ParagraphData<'_, '_>,
    line: &LineGeometry,
    justification: &LineJustification,
    glyph: &SGlyph,
    glyph_index: usize,
    vertical: bool,
) -> f64 {
    let boundaries = (justification.after.as_slice(), justification.begun.as_slice());
    if justification.per_cjk != 0.0 || justification.squeeze != 0.0 {
        if is_cjk_gap(glyph_index, &line.held, boundaries, line.index, &paragraph.sg) {
            return justification.per_cjk + squeeze_after(glyph, justification.squeeze, vertical);
        }
    } else if is_letter_gap(glyph_index, &line.held, boundaries, line.index, &paragraph.sg, line.hyphen.is_some()) {
        return justification.per_gap;
    }
    0.0
}

/// The space at the line's end that glyph `j` is set with, before and after it as it is drawn: none
/// unless it is the line's last character. A right-to-left character that is drawn first has a
/// custom set's space before it, at the line's left edge; the change to the gap the break splits
/// comes off after it, where the glyph's advance holds it.
fn line_end_gap(paragraph: &ParagraphData<'_, '_>, line: &LineGeometry, justification: &LineJustification, j: usize) -> (f64, f64) {
    if j + 1 != line.trimmed {
        return (0.0, 0.0);
    }
    let gap = justification.custom_end - line.end_trim;
    let drawn_first = line.drawn.first() == Some(&j) && paragraph.sg.get(j).is_some_and(|g| g.level.is_rtl());
    match paragraph.custom_pairs.as_deref().filter(|_| drawn_first) {
        Some(pairs) => {
            let split = pairs.get(j).copied().flatten().map_or(0.0, |pair| pair.change);
            (gap + split, -split)
        }
        None => (0.0, gap),
    }
}

/// The last turned cluster of a line: its byte and length, its fitted scale and, once its base is
/// drawn, the center it turns about.
type TurnedScale = ((usize, usize), f64, Option<f64>);

/// Turned word space `glyph` with `extra` of justification in its cell, half on each side of its
/// center. `None` for another glyph, and for one drawn at a `scale` of its own.
fn widened_space(glyph: &SGlyph, scale: f64, extra: f64) -> Option<SGlyph> {
    let mut turn = glyph.turn.filter(|_| scale == 1.0 && is_word_space(glyph))?;
    turn.cell += extra * 0.5;
    turn.width += extra;
    let mut widened = glyph.clone();
    widened.turn = Some(turn);
    Some(widened)
}

/// The fitted scale of a mark in turned cluster `cluster`, and the center it turns about once its base
/// is drawn. A cluster that `turned` doesn't hold yet takes the scale `ahead` finds and is noted there.
fn mark_scale(turned: &mut Option<TurnedScale>, cluster: (usize, usize), ahead: impl FnOnce() -> f64) -> (f64, Option<f64>) {
    if let Some((_, scale, center)) = turned.filter(|(key, ..)| *key == cluster) {
        return (scale, center);
    }
    let scale = ahead();
    *turned = Some((cluster, scale, None));
    (scale, None)
}

/// Where the pen of `glyph`, turned by `turn` and drawn at `scale`, starts, for a pen at `x`. A base
/// is noted in `turned`. A mark of a scaled base starts at its own pen but turns around the base's
/// center.
fn turned_start(turned: &mut Option<TurnedScale>, glyph: &SGlyph, turn: Turn, scale: f64, x: f64, base_center: Option<f64>) -> f64 {
    let offset = scale * (turn.cell + glyph.kern_shift - glyph.lead);
    if !turn.follows {
        *turned = Some(((glyph.byte, glyph.len), scale, Some(x + offset)));
        return x;
    }
    base_center.filter(|_| scale != 1.0).map_or(x, |center| center - offset)
}

/// Lay out `line` of `paragraph` as `justification` aligns it: each glyph placed along the
/// baseline (tabs as [`tab_glyph`] sets them), its hyphen, and the line's record, then the pen
/// moved on past it.
fn emit_flow_line(cx: &mut Ctx<'_>, pen: &mut Pen<'_>, paragraph: &ParagraphData<'_, '_>, line: &LineGeometry, justification: &LineJustification) {
    let para = paragraph.para;
    let sg = &paragraph.sg;
    let index = line.index;
    let trimmed = line.trimmed;
    let body = line.body;
    let order = &line.order;
    let start_x = justification.start_x;
    let (ax0, ax1) = (line.ax0, line.ax1);
    let position = &line.position;
    let line_index = cx.out.lines.len();
    let glyph_start = cx.out.glyphs.len();
    // Character Alignment lines smaller characters up with the line's largest em box.
    let line_em = sg.get(index..position.end).map_or(0.0, largest_em);
    // Tab stops are measured from the frame's left edge (point type: the origin).
    let tab_origin = if paragraph.regions.is_some() { position.x0 } else { 0.0 };
    // A line with tabs is measured as if it started at the left (see `drawn_width`), then
    // aligned as a whole: its tabs stop where they were measured, however it is aligned.
    let tab_shift = start_x - if paragraph.regions.is_some() { ax0 } else { position.ind_l };
    // RTL's logical trailing spaces precede the visible content. Keep them outside
    // the aligned content extent, just as LTR trailing spaces extend to its right. A tab among
    // them keeps its own width. A left-to-right or vertical line draws its trailing spaces last,
    // so none of its glyphs lead, even on a line that holds only spaces and tabs.
    let leading = if paragraph.rtl && !cx.vertical { order.iter().take_while(|&&offset| index + offset >= trimmed).count() } else { 0 };
    let leading_space_width: f64 = order.iter().take(leading).filter_map(|&offset| sg.get(index + offset)).map(|glyph| glyph.adv).sum();
    let mut x = start_x - leading_space_width;
    let mut x_end = start_x;
    // The glyphs drawn for the list marker, and the index of its tab's glyph, when the line starts the paragraph.
    let mut marker_glyphs: Option<Range<usize>> = None;
    let mut marker_tab = 0;
    // The warichu blocks drawn on the line: the byte that names each and where it starts.
    let mut wari_blocks: Vec<(usize, f64)> = Vec::new();
    // Kurikaeshi Moji Shori: the line's first character after any list marker, drawn as the
    // character it repeats when it is a repeat mark.
    let first = index.max(paragraph.marker);
    let repeat = line_start_repeat(cx, paragraph, first, position.end);
    let can_scale = |j: usize| j < body && !is_tab_fixed(&justification.fixed, index, j);
    let flex_at = |j: usize| {
        let custom = justification.custom_gaps.get(j - index).copied().flatten();
        let flex = flow_line_flex(j, &paragraph.flex, &line.held, &line.hung, custom.is_some());
        (custom, flex)
    };
    let mut turned_scale: Option<TurnedScale> = None;
    let shares = mark_shares(paragraph, line, justification, cx.vertical);
    // How much of the gap before the next glyph drawn comes off that glyph ([`mark_share`]).
    let mut off_next = 0.0;
    for (order_index, &offset) in order.iter().enumerate() {
        let glyph_index = index + offset;
        let Some(glyph) = sg.get(glyph_index) else { continue };
        let glyph = if glyph_index == first { repeat.as_ref().unwrap_or(glyph) } else { glyph };
        let (edge_before, edge_after) = line_end_gap(paragraph, line, justification, glyph_index);
        let start_gap = edge_before + if glyph_index == index { justification.custom_start } else { 0.0 };
        let off = std::mem::take(&mut off_next);
        let mut advance = glyph.adv + start_gap + edge_after - off;
        // Glyph scaling a justified line adds to the glyph (1: none).
        let mut scale = 1.0;
        let mut leader = "";
        if glyph.ch == '\t' && order_index >= leading {
            (advance, leader) = tab_glyph(paragraph, line, justification, (glyph_index, order_index), x, (tab_origin, tab_shift), advance);
        } else if can_scale(glyph_index) {
            let (custom, flex) = flex_at(glyph_index);
            if let Some(spacing) = custom {
                off_next = shares.get(offset).copied().unwrap_or(0.0);
                advance += spacing + off_next + justification.fit.glyph(&flex);
                scale = justification.fit.glyph_scale(&flex);
            } else if is_word_space(glyph) {
                advance += justification.fit.space(&flex) + justification.per_space;
            } else {
                advance += justification.fit.letter(&flex) + justification.fit.glyph(&flex);
                scale = justification.fit.glyph_scale(&flex);
                advance += justified_flow_gap(paragraph, line, justification, glyph, glyph_index, cx.vertical);
            }
        }
        // A mark takes its base's fitted scale even when it carries spacing.
        let mut base_center = None;
        if glyph.turn.is_some_and(|turn| turn.follows) && !is_word_space(glyph) {
            let cluster = (glyph.byte, glyph.len);
            (scale, base_center) = mark_scale(&mut turned_scale, cluster, || {
                order[order_index + 1..]
                    .iter()
                    .map(|&offset| index + offset)
                    .take_while(|&j| sg.get(j).is_some_and(|g| (g.byte, g.len) == cluster))
                    .find(|&j| sg.get(j).and_then(|g| g.turn).is_some_and(|t| !t.follows))
                    .filter(|&j| can_scale(j))
                    .map_or(1.0, |j| justification.fit.glyph_scale(&flex_at(j).1))
            });
        }
        // The kashida before a cluster in the text is drawn at the cluster's right, between
        // it and the letter before it, and the cluster's last glyph advances over it: the
        // caret, selection and hit testing take it as part of the cluster.
        let kashida = justification
            .kashidas
            .binary_search_by_key(&glyph.byte, |item| item.0)
            .ok()
            .and_then(|at| justification.kashidas.get(at))
            .filter(|_| order.get(order_index + 1).and_then(|&offset| sg.get(index + offset)).is_none_or(|next| next.byte != glyph.byte))
            .map(|item| item.1);
        advance += kashida.unwrap_or(0.0);
        let y = line.position.baseline - align_shift(glyph, cx.style_at(glyph.byte).char_align, line_em, cx.vertical);
        let widened = widened_space(glyph, scale, advance - glyph.adv - start_gap - edge_after);
        let glyph = widened.as_ref().unwrap_or(glyph);
        // Keep Insert Aki at its own width when stretching a glyph.
        let aki = if scale != 1.0 && glyph.aki_shift.is_finite() { glyph.aki_shift * (1.0 - scale) } else { 0.0 };
        let mut draw_x = x + start_gap + aki - off;
        if let Some(turn) = glyph.turn.filter(|_| !is_word_space(glyph)) {
            draw_x = turned_start(&mut turned_scale, glyph, turn, scale, draw_x, base_center);
        }
        let transform = Affine::translate((draw_x, y)) * Affine::scale_non_uniform(scale, 1.0);
        if glyph_index < paragraph.marker {
            let at = cx.out.glyphs.len();
            marker_glyphs = Some(marker_glyphs.map_or(at..at + 1, |range: Range<usize>| range.start.min(at)..range.end.max(at + 1)));
            if glyph.ch == '\t' {
                marker_tab = at;
            }
        }
        let glyph_scale = paragraph.flex.get(glyph_index).map_or(1.0, |flex| flex.scale) * scale;
        emit_line_glyph(cx, glyph, (transform, Point::new(x, y), advance), &mut wari_blocks, line_index, (aki - off, glyph_scale));
        if !leader.is_empty() {
            // The leader belongs to the tab's glyph: the gap stays one character for the
            // caret, selection and hit testing.
            let dots = leader_outline(cx.db, glyph, leader, tab_origin, x, x + advance, y);
            if let Some(tab) = cx.out.glyphs.last_mut() {
                tab.outline.extend(dots);
            }
        }
        if let Some(length) = kashida {
            cx.emit_kashida(glyph, para.kashida, length, Point::new(x + advance - length, y), line_index);
        }
        x += advance;
        if glyph_index < trimmed {
            x_end = x;
        }
    }
    if let (Some(glyphs), Some(text)) = (marker_glyphs, paragraph.marker_text) {
        cx.out.markers.push(ListMarker { glyphs, tab: marker_tab, text: text.to_string() });
    }
    if let Some(hyphen) = &line.hyphen {
        // The hyphen follows the last non-space glyph.
        let x = x_end;
        cx.emit(hyphen, Affine::translate((x, position.baseline)), Point::new(x, position.baseline), 0.0, hyphen.adv, line_index);
        x_end = x + hyphen.adv;
    }
    cx.out.lines.push(LineInfo {
        rtl: paragraph.rtl && !cx.vertical,
        para_rtl: paragraph.rtl,
        baseline: position.baseline,
        x0: start_x,
        x1: x_end,
        trailing: justification.trailing,
        ascent: position.m.asc,
        descent: position.m.desc,
        first_baseline: pen.first_line(position.m),
        start: if index < sg.len() { sg[index].byte } else { paragraph.pr.end },
        end: if position.end >= sg.len() { paragraph.pr.end } else { sg[position.end].byte },
        glyph_start,
        glyph_end: cx.out.glyphs.len(),
        avail: if paragraph.regions.is_some() { (ax0, ax1) } else { (start_x, x_end) },
        region: if paragraph.regions.is_some() { pen.ri } else { 0 },
    });
    pen.settled(position.baseline, position.m);
    let forced_break = position.end > index && sg.get(position.end - 1).is_some_and(|g| g.ch == '\u{2028}');
    if forced_break {
        pen.queued.clear();
    } else {
        // Further spans of this line band share the settled baseline.
        for queued in &mut pen.queued {
            queued.0 = position.baseline;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::measured_tab_remainder;
    use std::cell::Cell;

    #[test]
    fn whitespace_tab_remainders_do_not_visit_unmeasured_glyphs() {
        let visits = Cell::new(0);
        let order = [2, 1, 3, 4];
        let observed = || order.iter().copied().inspect(|_| visits.set(visits.get() + 1));
        assert_eq!(measured_tab_remainder(observed(), 7, 7).next(), None);
        assert_eq!(visits.get(), 0, "a whitespace-only line must not scan its remainder");
        // A line with content retains drawing order and excludes trailing whitespace.
        assert_eq!(measured_tab_remainder(observed(), 7, 10).collect::<Vec<_>>(), [9, 8]);
        assert_eq!(visits.get(), order.len(), "content still needs its alignment measurement");
        assert_eq!(measured_tab_remainder(std::iter::empty(), 7, 10).next(), None, "a tab ending a content line has no remainder");
    }
}
