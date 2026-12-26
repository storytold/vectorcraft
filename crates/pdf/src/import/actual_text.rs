//! Bounded ownership of authored replacement text (ISO 32000-1, 14.9.4).
//!
//! The glyphs of a span wait until it ends ([`Builder::place_span`]), so that its replacement can be
//! divided over the lines and styles they cover ([`super::actual_text_parts`]).

use super::actual_text_parts::{Mark, Start, divide};
use super::builder::glyph_run;
use super::state::{Builder, GlyphText, HeldStroke, StrokeOver, stroke_layer};
use super::{Affine, BlendMode, HashMap, HashSet, Look, Paint, Placement, StrokeLayer, StrokeProps, TextLine, TypeStroke, Upright};
use crate::import_text::TextContent;
use std::collections::VecDeque;
use std::ops::Range;
use std::sync::Arc;
use vectorcraft_text::FileGlyph;

/// The most glyphs of a span that wait for its end, for bounded memory on hostile input: the span
/// is placed with those it has then, and its later glyphs as they come.
const MAX_SPAN_GLYPHS: usize = 16_384;

/// The most bytes the characters and looks of a span's waiting glyphs keep
/// ([`SpanGlyph::look_bytes`]), those of a longer single one aside: a `ToUnicode` map or a font name
/// may give every glyph a very long string. Past it the span is placed as past [`MAX_SPAN_GLYPHS`].
const MAX_SPAN_BYTES: usize = 8 << 20;

/// The most filled glyphs of a span kept for the strokes over them ([`ActualText::unstroked`]), for
/// bounded memory on hostile input. A stroke over a later one has no text.
const MAX_SPAN_FILLS: usize = 1 << 16;

/// The most styles of strokes told apart in a span ([`ActualText::style`]), for bounded work on hostile
/// input. A stroke in a further one is like no other.
const MAX_SPAN_STYLES: usize = 64;

/// Only one replacement is retained: the outermost owner, even after it is consumed.
/// Depth is counted separately so ignored deep tags still unwind to the right owner.
#[derive(Default)]
pub(super) struct ActualText {
    depth: usize,
    owner: Option<usize>,
    /// The owner's replacement is empty: its content has no text, so its glyphs stay art
    /// ([`Self::textless`], #6971).
    empty: bool,
    /// The owner's replacement.
    replacement: String,
    /// The owner's glyphs wait to be placed ([`Builder::place_span`]).
    gathering: bool,
    /// The owner's glyphs so far, while [`Self::gathering`].
    waiting: Vec<SpanGlyph>,
    /// How many bytes [`Self::waiting`] keeps ([`MAX_SPAN_BYTES`]).
    waiting_bytes: usize,
    /// The part of [`Self::replacement`] (a byte range) the next glyph placed takes.
    pending: Option<Range<usize>>,
    /// The glyphs filled and not stroked yet, by what is drawn where ([`SpanGlyph::place`]), those
    /// alike in the order they were filled: a stroke that can't go on the line of its fill is type of
    /// its own with the part that one took. One stroke takes each, so strokes repeated over a glyph
    /// come in as outlines and don't repeat a long replacement.
    unstroked: HashMap<Place, VecDeque<FilledGlyph>>,
    /// The font and exact origin of each glyph added to [`Self::unstroked`].
    filled_at: HashSet<(u128, [u64; 2])>,
    /// How many glyphs were added to [`Self::unstroked`].
    fills: usize,
    /// The parts whose text a stroke goes over, by where they start (bytes), with the style of that
    /// stroke ([`Self::style`]): `None` when the strokes over their glyphs come in as outlines instead
    /// ([`Builder::take_filled_part`]).
    stroked: HashMap<usize, Option<usize>>,
    /// The last stroke at each filled glyph's place.
    strokes: HashMap<Place, LastStroke>,
    /// The number of runs of consecutive strokes in one style.
    stroke_runs: usize,
    /// The style of the current stroke run ([`Self::style`]), if one is active.
    last_stroke_style: Option<usize>,
    /// The styles of the strokes so far, up to [`MAX_SPAN_STYLES`].
    styles: Vec<SpanStroke>,
    /// How many strokes were in none of [`Self::styles`] when it was full.
    unlisted: usize,
    /// The last part of the replacement placed so far (a byte range).
    last: Range<usize>,
    /// The part placed last, in characters of the replacement.
    part: Range<usize>,
    /// The byte offset just past the last non-whitespace character of the parts placed so far, or
    /// zero if there is none: characters before it are still to be drawn while [`Self::drawn`] is
    /// below it.
    part_ink_end: usize,
    /// How far into [`Self::replacement`] (in bytes) the span's glyphs have drawn.
    drawn: usize,
    /// [`Self::drawn`] in characters, counted as glyphs match.
    drawn_chars: usize,
    /// A painted glyph with ink in the owner's span did not match the replacement.
    mismatched: bool,
    /// The owner's span has a painted glyph in a font kept with the document.
    kept: bool,
    /// A glyph of the owner's span that took no part of the replacement started a line after the
    /// one the last part went to, so the open line holds glyphs whose characters are on an
    /// earlier line ([`Self::within_part`]).
    continued: bool,
}

impl ActualText {
    pub(super) fn begin(&mut self) {
        self.depth = self.depth.saturating_add(1);
    }

    /// The marked content ending now is the owner's span.
    pub(super) fn ending(&self) -> bool {
        self.owner == Some(self.depth)
    }

    /// `true`: the owner's span ended.
    pub(super) fn end(&mut self) -> bool {
        let ended = self.ending();
        if ended {
            *self = Self { depth: self.depth, ..Self::default() };
        }
        self.depth = self.depth.saturating_sub(1);
        ended
    }

    pub(super) fn active(&self) -> bool {
        self.owner.is_some()
    }

    /// Inside a span whose replacement text is empty: the glyphs there are no text, but they
    /// still draw, so they come in as outlines rather than as type with no characters (#6971).
    pub(super) fn textless(&self) -> bool {
        self.owner.is_some() && self.empty
    }

    pub(super) fn set(&mut self, bytes: &[u8]) -> bool {
        if self.active() {
            return true;
        }
        // Bound before decoding: at most 64 KiB encoded / 192 KiB UTF-8, and no
        // allocation per nested tag. Oversized/deep replacements use ordinary mappings.
        if self.depth == 0 || self.depth > 128 || bytes.len() > 64 * 1024 {
            return false;
        }
        let replacement = crate::import_scan::text_string(bytes);
        let empty = replacement.is_empty();
        *self = Self { depth: self.depth, owner: Some(self.depth), empty, gathering: !empty, replacement, ..Self::default() };
        true
    }

    /// A glyph of the owner's span was placed: `part` is the part of the replacement it took (a
    /// byte range), if any, and `started` tells whether it started a line. A glyph without a part
    /// that starts a line goes on past the line the last part went to ([`Self::within_part`]).
    pub(super) fn placed(&mut self, part: Option<Range<usize>>, started: bool) {
        let Some(part) = part else {
            self.continued |= started;
            return;
        };
        self.continued = false;
        let text = self.replacement.get(part.clone()).unwrap_or_default();
        self.part = self.part.end..self.part.end + text.chars().count();
        let ink = text.trim_end().len();
        if ink > 0 {
            self.part_ink_end = part.start + ink;
        }
        // A stroke may take an earlier part again ([`Builder::take_filled_part`]).
        if part.start >= self.last.start {
            self.last = part;
        }
    }

    /// Record a fill at `place` for the last part of the replacement. `owner` says whether this glyph
    /// took the part. Later fills at the same place inherit ownership within the same part's group.
    /// A glyph on a line after that part's line is drawn without its text.
    fn filled(&mut self, place: Place, owner: bool) {
        if self.fills < MAX_SPAN_FILLS && !self.last.is_empty() && !self.continued {
            self.fills += 1;
            self.filled_at.insert((place.0, place.2));
            let fills = self.unstroked.entry(place).or_default();
            let owner = owner || fills.back().is_some_and(|fill| fill.part == self.last && fill.owner);
            fills.push_back(FilledGlyph { part: self.last.clone(), owner });
        }
    }

    /// The number of the style of `stroke`: that of an earlier stroke drawn alike.
    fn style(&mut self, stroke: SpanStroke) -> usize {
        if let Some(i) = self.styles.iter().rposition(|s| *s == stroke) {
            return i;
        }
        if self.styles.len() < MAX_SPAN_STYLES {
            self.styles.push(stroke);
            return self.styles.len() - 1;
        }
        self.unlisted += 1;
        MAX_SPAN_STYLES + self.unlisted
    }

    /// Start a new run if there is no active run or the style changes. Return the run number.
    fn stroke_run(&mut self, style: usize) -> usize {
        if self.last_stroke_style != Some(style) {
            self.stroke_runs += 1;
            self.last_stroke_style = Some(style);
        }
        self.stroke_runs
    }

    /// End the run of strokes: art drawn now may cover them, so a stroke after it repeats none.
    pub(super) fn end_stroke_run(&mut self) {
        self.last_stroke_style = None;
    }

    /// Record the stroke if a glyph is filled at `place`. Return the previous stroke there, if any.
    fn note_stroke(&mut self, place: &Place, stroke: LastStroke) -> Option<LastStroke> {
        if self.unstroked.contains_key(place) { self.strokes.insert(*place, stroke) } else { None }
    }

    /// Does the same stroke in this run and text object already draw over every fill at `place`?
    /// A fill anywhere in the span after that stroke may cover it.
    fn repeats_stroke(&self, place: &Place, stroke: LastStroke) -> bool {
        stroke.object.is_some() && self.unstroked.get(place).is_some_and(VecDeque::is_empty) && self.strokes.get(place) == Some(&stroke)
    }

    /// What a stroke over the last glyph filled at `place`, whose line is open yet
    /// ([`Builder::hold_stroke`]), is drawn by. The type draws one stroke over all the text of a part:
    /// the first one over the glyph that took it, including where another glyph was filled there
    /// after it. That stroke consumes the group of fills for that part at `place`.
    /// A stroke over another glyph of the part in the same `style` is drawn by it too. So is one that
    /// repeats the last one at the same exact placement in the same run and changes nothing there:
    /// it is `opaque`, or in the same text object, whose later glyphs replace the earlier ones.
    /// The type draws one fill and one stroke even if the glyph was filled again at `place`. Every other
    /// stroke is an outline, and so are all those of a part with an outline before the glyph that took it is stroked.
    /// A `blank` glyph shows nothing.
    fn stroked_on_line(&mut self, place: &Place, style: usize, stroke: LastStroke, opaque: bool, blank: bool) -> StrokeOver {
        let last = self.note_stroke(place, stroke);
        let repeats = last.is_some_and(|previous| {
            previous.run == stroke.run
                && previous.matrix == stroke.matrix
                && (opaque || (stroke.object.is_some() && previous.object == stroke.object))
        });
        let Some(fills) = self.unstroked.get_mut(place) else { return StrokeOver::Fill };
        let shown = |drawn: bool| if drawn || blank { StrokeOver::Fill } else { StrokeOver::Apart };
        // Each fill there is stroked already.
        let Some(fill) = fills.pop_back() else { return shown(repeats) };
        if fill.owner {
            while fills.back().is_some_and(|again| again.part == fill.part) {
                fills.pop_back();
            }
        }
        match self.stroked.get(&fill.part.start).copied() {
            Some(None) => shown(false),
            Some(Some(on_type)) if !fill.owner => shown(if last.is_some() { repeats } else { on_type == style }),
            None if !fill.owner => {
                if !blank {
                    self.stroked.insert(fill.part.start, None);
                }
                shown(false)
            }
            _ => {
                self.stroked.insert(fill.part.start, Some(style));
                StrokeOver::Replacement
            }
        }
    }

    /// Where the character at `index` of the replacement ([`Self::draws`]) is in the part placed
    /// last (in characters). `None` when that part doesn't hold it, or went to a line before the
    /// open one: type on the open line can't draw the character there.
    fn within_part(&self, index: usize) -> Option<usize> {
        (!self.continued && self.part.contains(&index)).then(|| index - self.part.start)
    }

    /// Note a blank painted glyph in a kept font without advancing or mismatching the replacement.
    pub(super) fn note_blank(&mut self) {
        self.kept = true;
    }

    /// Match a painted glyph with ink in a font kept with the document. Its own characters are
    /// `own`, and the font draws the replacement's characters with the glyphs it holds.
    /// `Some`: `own` are the replacement's next characters (after whitespace no glyph draws), so
    /// the kept font draws this glyph for them; the value is the index (in characters) of the
    /// first of them in the replacement. A glyph mismatches if the replacement names other
    /// characters (#13142) or the glyph names none. It and all later glyphs of the span return `None`.
    pub(super) fn draws(&mut self, own: &str) -> Option<usize> {
        if self.mismatched {
            return None;
        }
        self.kept = true;
        if own.is_empty() {
            self.mismatched = true;
            return None;
        }
        let rest = self.replacement.get(self.drawn..).unwrap_or_default();
        // Try to match at the current position before skipping undrawn whitespace.
        let next = if rest.starts_with(own) { rest } else { rest.trim_start() };
        if !next.starts_with(own) {
            self.mismatched = true;
            return None;
        }
        let skipped = rest.len() - next.len();
        let start = self.drawn_chars + rest.get(..skipped).unwrap_or_default().chars().count();
        self.drawn += skipped + own.len();
        self.drawn_chars = start + own.chars().count();
        Some(start)
    }

    /// The owner's span drew glyphs in a font kept with the document, and the parts of its
    /// replacement placed so far still name characters beyond those its glyphs drew
    /// ([`Self::draws`]): the open line, if it ends now, holds characters the kept font would draw
    /// though the file did not draw them there.
    /// Returns `false` after a mismatch, since the caller marks that glyph's line and later
    /// lines with painted glyphs with ink as conflicting through [`Self::draws`], and on a line
    /// after the last part's ([`Self::continued`]), which holds none of its characters.
    pub(super) fn undrawn(&self) -> bool {
        self.active() && self.kept && !self.mismatched && !self.continued && self.drawn < self.part_ink_end
    }

    /// How many glyphs wait for the end of the owner's span.
    pub(super) fn waiting_len(&self) -> usize {
        self.waiting.len()
    }

    /// Take the waiting glyphs aside while a nested reading runs ([`Builder::take_type`]), so that it
    /// doesn't place them in its own art.
    pub(super) fn take_waiting(&mut self) -> Vec<SpanGlyph> {
        std::mem::take(&mut self.waiting)
    }

    /// Go on waiting with the `glyphs` taken aside ([`Self::take_waiting`]).
    pub(super) fn give_back_waiting(&mut self, glyphs: Vec<SpanGlyph>) {
        self.waiting = glyphs;
    }

    /// The owner's span is ending while [`Self::undrawn`].
    pub(super) fn ends_undrawn(&self) -> bool {
        self.ending() && self.undrawn()
    }
}

/// What is drawn where in a span: the font, the glyph in it, its exact origin, and its direction,
/// size, horizontal scale and slant, rounded. A stroke over a filled glyph has the same.
type Place = (u128, Option<u32>, [u64; 2], [i64; 5]);

/// How a stroke of a span is drawn: as type and as an outline, whether it overprints, its opacity, its
/// blend mode, and whether a soft mask is set.
#[derive(PartialEq)]
struct SpanStroke {
    stroke: TypeStroke,
    /// The line as the file sets it, also past the ranges a document takes, and the linear part of the
    /// matrix it is under: an outline is drawn from these.
    pen: Option<(StrokeLayer, [f64; 4])>,
    overprint: bool,
    opacity: f32,
    blend: BlendMode,
    masked: bool,
}

/// The last stroke's run, text object, exact outline placement and the span's fill count at that stroke.
#[derive(Clone, Copy, PartialEq)]
struct LastStroke {
    run: usize,
    object: Option<usize>,
    matrix: [f64; 6],
    fills: usize,
}

/// A filled glyph of a span, for a stroke drawn over it later.
struct FilledGlyph {
    /// The part of the replacement (a byte range) whose text draws it.
    part: Range<usize>,
    /// It took this part, or was filled where the glyph that took it was, with neither stroked yet.
    owner: bool,
}

/// What [`Builder::actual_glyph`] needs of a glyph in a span beyond its placement and look.
pub(super) struct ActualGlyph {
    /// The characters the glyph itself stands for (its ToUnicode mapping or font program), which
    /// may be empty.
    pub(super) own: String,
    /// Its stroke when it is kept as an outline, as for [`Builder::keep_glyph`]. Its look has the
    /// paint: none for an invisible glyph, which does not take part in replacement matching.
    pub(super) stroke: Option<StrokeProps>,
    /// The matrix its stroke is drawn under, as for [`Builder::keep_glyph`].
    pub(super) ctm: Affine,
    /// Whether it overprints, as for [`Builder::keep_glyph`].
    pub(super) overprint: bool,
    /// Whether the file places the glyph upright in a vertical column.
    pub(super) upright: bool,
}

/// A glyph of a span, waiting to be placed.
pub(super) struct SpanGlyph {
    font: u128,
    /// The glyph in its font; `None` for a Type 3 glyph.
    glyph: Option<u32>,
    at: Placement,
    /// The glyphs one after another in the same look share it.
    look: Arc<Look>,
    opacity: f32,
    /// How far the next glyph is along the line (points).
    advance: f64,
    /// Where it is in a vertical column, if it is set in one.
    top: Option<Upright>,
    /// The characters the glyph itself stands for, which may be empty.
    own: String,
    /// What it is drawn from; `None` for a Type 3 glyph.
    outline: Option<Box<SpanOutline>>,
}

/// A glyph of a span in an outline font (see [`ActualGlyph`]).
struct SpanOutline {
    glyph: craft::pdf::interpret::font::OutlineGlyph,
    m: Affine,
    stroke: Option<StrokeProps>,
    ctm: Affine,
    overprint: bool,
    /// The text-showing operator that shows it: another one may be open when it is placed.
    text: GlyphText,
    width: Option<f32>,
    /// The horizontal center of a glyph set upright (thousandths of an em).
    vx: Option<f64>,
}

impl SpanGlyph {
    /// It strokes and doesn't fill, as a glyph of a stroke pass does.
    fn strokes(&self) -> bool {
        self.look.fill.is_none() && self.look.stroke.is_some()
    }

    /// What is drawn where, which a stroke over it has too.
    fn place(&self) -> Place {
        let at = &self.at;
        let rounded = [at.dir.x * 1e4, at.dir.y * 1e4, at.size * 100.0, at.h_scale * 10.0, at.slant * 1e3].map(|v| v.round() as i64);
        (self.font, self.glyph, [at.origin.x.to_bits(), at.origin.y.to_bits()], rounded)
    }

    /// It stands for whitespace.
    fn space(&self) -> bool {
        !self.own.is_empty() && self.own.trim().is_empty()
    }

    /// The paint it is drawn with; `None` for an invisible glyph.
    fn paint(&self) -> Option<&Paint> {
        self.look.fill.as_ref().or(self.look.stroke.as_ref().map(|s| &s.paint))
    }

    /// It shows nothing: a space, or a glyph with no outline that is painted or stands for nothing.
    fn blank(&self) -> bool {
        self.space()
            || self.outline.as_ref().is_some_and(|o| (self.paint().is_some() || self.own.is_empty()) && o.glyph.outline().elements().is_empty())
    }

    /// The characters it draws: a blank one that takes up room draws a space, whatever it stands for.
    fn draws(&self, blank: bool) -> &str {
        match blank && !self.space() {
            true if self.top.is_some() || self.advance > 0.0 => " ",
            true => "",
            false => &self.own,
        }
    }

    /// How many characters of whitespace it draws if it shows nothing; `None` if it shows something.
    fn spaces(&self) -> Option<usize> {
        self.blank().then(|| self.draws(true).chars().count())
    }

    /// How many bytes its look's names and paints keep, which the file may make very long.
    fn look_bytes(&self) -> usize {
        let name = |name: &Option<String>| name.as_ref().map_or(0, String::len);
        let paint = |paint: Option<&Paint>| match paint {
            Some(Paint::Solid { swatch, .. }) => name(swatch),
            Some(Paint::Gradient(g)) => {
                let stops = g.gradient.stops.as_slice();
                std::mem::size_of_val(stops) + stops.iter().map(|s| name(&s.swatch)).sum::<usize>()
            }
            Some(Paint::Pattern { pattern, .. }) => pattern.len(),
            Some(Paint::None) | None => 0,
        };
        let look = &self.look;
        look.family.len() + look.style.len() + name(&look.version) + paint(look.fill.as_ref()) + paint(look.stroke.as_ref().map(|s| &s.paint))
    }

    /// Add it to `line`, if it continues the line.
    fn push(&self, line: &mut TextLine, content: TextContent<'_>) -> bool {
        match self.top {
            Some(top) => line.push_upright_content(&self.look, self.at, self.opacity, top, content),
            None => line.push_content(&self.look, self.at, self.opacity, self.advance, content),
        }
    }
}

/// The baseline the glyphs of a span are on: where its first glyph is, the direction the glyphs go
/// along it (down a column), and where the last one is.
struct Row {
    first: Placement,
    along: kurbo::Vec2,
    last: kurbo::Point,
}

impl Row {
    fn new(g: &SpanGlyph) -> Self {
        let along = if g.top.is_some() { -g.at.up() } else { g.at.dir };
        Self { first: g.at, along, last: g.at.origin }
    }

    /// Where `g`, the first glyph of another line of type, is next to the glyph before it.
    fn start(&self, g: &SpanGlyph) -> Start {
        let size = self.first.size.max(g.at.size);
        let off = (g.at.origin - self.first.origin).cross(self.along).abs();
        if Self::new(g).along.dot(self.along) <= 0.9995 || off >= size * 0.15 {
            Start::Line
        } else if (g.at.origin - self.last).dot(self.along) > size * 0.01 {
            Start::Along
        } else {
            Start::Back
        }
    }
}

impl Builder<'_> {
    /// A glyph of an outline font in a span with replacement text.
    /// The authored path never enters ordinary visual glyph reordering. The font was matched
    /// against the glyph's original Unicode (`own`), not against this replacement's characters.
    pub(super) fn actual_glyph(
        &mut self,
        o: &craft::pdf::interpret::font::OutlineGlyph,
        m: Affine,
        at: Placement,
        look: Look,
        opacity: f32,
        glyph: ActualGlyph,
    ) {
        let ActualGlyph { own, stroke, ctm, overprint, upright } = glyph;
        let font = o.font_cache_key();
        let width = o.advance_width().filter(|w| w.is_finite());
        let vx = upright.then(|| self.fonts.get(&font).and_then(|f| f.vertical.as_ref()).map_or(500.0, |v| v.centre(o.glyph_id().to_u32())));
        let advance = width.map_or(at.size * 0.5, |w| w as f64 / 1000.0 * at.size * at.h_scale / 100.0);
        let top = vx.map(|vx| Upright { top: m * kurbo::Point::new(vx, 880.0) });
        let outline = SpanOutline { glyph: o.clone(), m, stroke, ctm, overprint, text: self.glyph_text(), width, vx };
        let glyph = Some(o.glyph_id().to_u32());
        self.span_glyph(SpanGlyph { font, glyph, at, look: Arc::new(look), opacity, advance, top, own, outline: Some(Box::new(outline)) });
    }

    /// A Type 3 glyph in a span with replacement text, which stands for `own` itself.
    pub(super) fn actual_type3_glyph(&mut self, font: u128, at: Placement, look: Look, opacity: f32, advance: f64, own: String) {
        // Glyphs of a Type 3 font kept as art before the span are below its type.
        self.flush_type3();
        self.span_glyph(SpanGlyph { font, glyph: None, at, look: Arc::new(look), opacity, advance, top: None, own, outline: None });
    }

    /// Glyph `g` waits for the end of its span, or is placed if the span's glyphs were already.
    fn span_glyph(&mut self, mut g: SpanGlyph) {
        let mut bytes = self.actual.waiting_bytes.saturating_add(g.own.len());
        match self.actual.waiting.last() {
            Some(last) if last.look == g.look => g.look = last.look.clone(),
            _ => bytes = bytes.saturating_add(g.look_bytes()),
        }
        if self.actual.waiting.len() >= MAX_SPAN_GLYPHS || bytes > MAX_SPAN_BYTES {
            self.place_span();
        }
        if self.actual.gathering {
            self.actual.waiting_bytes = bytes;
            self.actual.waiting.push(g);
        } else {
            self.place_span_glyph(g);
        }
    }

    /// Place the glyphs of the open span that wait, each part of its replacement with the first
    /// glyph of the line and style it goes to ([`divide`]): the span ends, something else is drawn
    /// within it, or it holds too much ([`Self::span_glyph`]). Glyphs of the span after that are
    /// placed as they come, with no text.
    pub(super) fn place_span(&mut self) {
        if self.actual.waiting.is_empty() {
            return;
        }
        let waiting = std::mem::take(&mut self.actual.waiting);
        self.actual.waiting_bytes = 0;
        self.actual.gathering = false;
        let mut parts = self.span_parts(&waiting).into_iter().peekable();
        for (i, g) in waiting.into_iter().enumerate() {
            if let Some((_, part)) = parts.next_if(|(glyph, _)| *glyph == i) {
                self.actual.pending = Some(part);
            }
            self.place_span_glyph(g);
        }
    }

    /// The part of the replacement each line and style of the glyphs `waiting` takes ([`divide`]).
    fn span_parts(&self, waiting: &[SpanGlyph]) -> Vec<(usize, Range<usize>)> {
        let text = &self.actual.replacement;
        let starts = self.span_starts(waiting);
        // One line in one style takes it whole: the glyphs after the first that shows something
        // don't matter.
        let whole = starts.iter().skip(1).flatten().all(|start| *start == Start::No);
        let mut done = false;
        let marks: Vec<Mark<'_>> = waiting
            .iter()
            .zip(starts)
            .map(|(g, start)| match start {
                Some(start) => {
                    let blank = g.blank();
                    Mark { own: g.draws(blank), start, blank }
                }
                None => Mark { own: "", start: Start::No, blank: true },
            })
            .take_while(|mark| !std::mem::replace(&mut done, whole && !mark.blank))
            .collect();
        divide(text, &marks)
    }

    /// Where each of the glyphs `waiting` stands next to the one before it, on the lines they will
    /// make from the open one on. `None` for a glyph that strokes one of them filled before it.
    fn span_starts(&self, waiting: &[SpanGlyph]) -> Vec<Option<Start>> {
        let probe = |line: &mut TextLine, g: &SpanGlyph| line.probe_glyph(&g.look, g.at, g.opacity, g.advance, g.top, g.space());
        // A line of strokes over fills takes no glyph of a span ([`Self::push_span_glyph`]), and one
        // of strokes with no text none that takes a part.
        let mut line = self.text.as_ref().filter(|line| !line.over_fill && !line.textless).map(TextLine::probe);
        let mut row: Option<Row> = None;
        let mut filled = HashSet::new();
        let mut starts = Vec::with_capacity(waiting.len());
        // Whether a glyph showed something yet, and the look of the last blank one before that.
        let (mut shown, mut lead): (bool, Option<&Look>) = (false, None);
        for g in waiting {
            let place = g.place();
            if g.strokes() && filled.contains(&place) {
                starts.push(None);
                continue;
            }
            if g.look.fill.is_some() {
                filled.insert(place);
            }
            // A line of spaces takes the first glyph that shows something wherever it is.
            let moves = line.as_ref().is_some_and(|line| !line.has_text()) && row.as_ref().is_some_and(|row| row.start(g) == Start::Line);
            let start = match line.as_mut().and_then(|line| probe(line, g)) {
                Some(_) if moves => Start::Line,
                // The text may start with the spaces drawn first, which keep their own looks.
                Some(false) if lead.is_some_and(|look| !look.takes(&g.look)) => Start::Along,
                Some(true) => Start::Along,
                Some(false) => Start::No,
                None => {
                    probe(line.insert(TextLine::new(g.at, g.opacity)), g);
                    row.as_ref().map_or(Start::Line, |row| row.start(g))
                }
            };
            match &mut row {
                Some(row) if start != Start::Line => row.last = g.at.origin,
                row => *row = Some(Row::new(g)),
            }
            starts.push(Some(start));
            shown = shown || !g.blank();
            lead = (!shown).then_some(g.look.as_ref());
        }
        starts
    }

    /// Place glyph `g` of the open span with the part of the replacement that is pending, or with no
    /// text.
    fn place_span_glyph(&mut self, mut g: SpanGlyph) {
        let spaces = g.spaces();
        match g.outline.take() {
            Some(outline) => self.place_span_outline(&g, *outline, spaces),
            None => self.place_span_type3(&g, spaces),
        }
    }

    /// Place glyph `g` of a Type 3 font, which draws `spaces` ([`Self::place_span_glyph`]).
    fn place_span_type3(&mut self, g: &SpanGlyph, spaces: Option<usize>) {
        self.settle_strokes();
        self.glyphs.close();
        self.flush_type3();
        if let (Some(stroke), Some(line)) = (&g.look.stroke, &mut self.text)
            && g.strokes()
            && line.stroke_actual(g.font, g.at, g.opacity, stroke.clone(), g.look.overprint_stroke)
        {
            return;
        }
        self.push_span_glyph(g, spaces, false, Self::flush_text);
        if let Some(line) = &mut self.text {
            line.has_type3 = true;
        }
    }

    /// Place glyph `g` of an outline font, which draws `spaces` ([`Self::place_span_glyph`]).
    /// Like any other glyph, it is kept as the outline its line may come in as (`stroke`, `ctm`
    /// and `overprint` as for [`Builder::keep_glyph`]).
    /// Each stroke records its style and run before checking for repeats.
    fn place_span_outline(&mut self, g: &SpanGlyph, outline: SpanOutline, spaces: Option<usize>) {
        // A fill and stroke callback for the same glyph consumes its text only once: the stroke
        // goes over the glyph of the span filled, matched as the stroke pass ends as any other
        // (`Builder::hold_stroke`), on a line the operator's kerning finished too.
        // One given a part of the replacement is over no glyph of the span: it is type of its own.
        let stroking = g.strokes();
        let blank = spaces.is_some();
        let place = g.place();
        let stroke_style = g.look.stroke.as_ref().filter(|_| stroking).map(|stroke| {
            let (stroke, overprint) = (stroke.clone(), g.look.overprint_stroke);
            let pen = outline.stroke.as_ref().map(|p| {
                let [a, b, c, d, ..] = outline.ctm.as_coeffs();
                (stroke_layer(Paint::None, 1.0, p, (1.0, 1.0), false), [a, b, c, d])
            });
            let style = self.actual.style(SpanStroke { stroke, pen, overprint, opacity: g.opacity, blend: self.blend, masked: self.mask.is_some() });
            let run = self.actual.stroke_run(style);
            (style, LastStroke { run, object: outline.text.object, matrix: outline.m.as_coeffs(), fills: self.actual.fills })
        });
        if let (Some(stroke), Some((style, recorded))) = (&g.look.stroke, stroke_style)
            && self.actual.pending.is_none()
        {
            if self.mask.is_none() && self.actual.repeats_stroke(&place, recorded) {
                return;
            }
            let o = &outline;
            let drawn = g.paint().cloned().map(|paint| (paint, o.stroke.clone()));
            let h = HeldStroke {
                font: g.font,
                at: g.at,
                opacity: g.opacity,
                text: String::new(),
                stroke: stroke.clone(),
                overprint: g.look.overprint_stroke,
                glyph: glyph_run(&o.glyph, o.m, drawn, g.opacity, o.ctm, o.overprint, o.text),
                actual: true,
                over: StrokeOver::Fill,
                first: (0, 0),
            };
            if self.hold_stroke(h) {
                // On a line of outlines alone the stroke is one of them.
                if self.text.as_ref().is_some_and(|line| line.textless) {
                    self.actual.note_stroke(&place, recorded);
                } else {
                    let opaque = !self.composites(g.opacity);
                    let over = self.actual.stroked_on_line(&place, style, recorded, opaque, blank);
                    if let Some(held) = self.held.last_mut() {
                        held.over = over;
                    }
                }
                return;
            }
        }
        let textless = match stroke_style {
            Some((style, _)) => self.take_filled_part(&place, style, blank),
            None => !blank && self.fills_again(&place),
        };
        if let Some((style, recorded)) = stroke_style {
            self.actual.note_stroke(&place, recorded);
            if let Some(part) = &self.actual.pending {
                self.actual.stroked.insert(part.start, Some(style));
            }
        } else if textless {
            // The fill may cover earlier strokes, so the next stroke starts a new run.
            self.actual.end_stroke_run();
        }
        self.settle_strokes();
        self.glyphs.close();
        // Stroked type of its own ends the stroke pass of the glyphs filled before it.
        if stroking {
            self.end_fills();
        }
        let owner = self.actual.pending.is_some();
        self.push_span_glyph(g, spaces, textless, |builder| builder.park_text(!stroking));
        if g.look.fill.is_some() {
            self.actual.filled(place, owner);
        }
        self.keep_span_outline(g, outline);
    }

    /// Whether a glyph with no part of the replacement fills where one was filled before it whose line
    /// is finished (the blend mode or the soft mask changed, or other art was drawn between them): it
    /// comes in as an outline, since its line would have no text.
    fn fills_again(&self, place: &Place) -> bool {
        self.actual.pending.is_none()
            && self.actual.unstroked.contains_key(place)
            && self.parked.is_empty()
            && self.text.as_ref().is_none_or(|line| line.textless)
    }

    /// A stroke in `style` ([`ActualText::style`]) over the glyph filled at `place`, whose line is
    /// finished (the blend mode or the soft mask changed, or other art was drawn between them), takes
    /// the part of the replacement that one took: it is type of its own, which would have no text
    /// without it. Over a glyph that took no part, it is drawn by the type of the stroke that took the
    /// part, if that one is in the same style. In another style, or when no stroke took the part yet, it
    /// comes in as an outline (`true`). So do the strokes over the other glyphs of that part then, whose
    /// type would draw it again, and a stroke that starts where a glyph was filled but has another glyph,
    /// size or angle than any there. The type that strokes a part draws one stroke at each place, so every
    /// further stroke there comes in as an outline, also where a glyph was filled more than once for that
    /// part. A `blank` glyph shows nothing.
    fn take_filled_part(&mut self, place: &Place, style: usize, blank: bool) -> bool {
        if self.actual.pending.is_some() {
            return false;
        }
        let Some(fills) = self.actual.unstroked.get_mut(place) else {
            return !blank && self.actual.filled_at.contains(&(place.0, place.2));
        };
        // Each fill there is stroked already.
        let Some(fill) = fills.pop_front() else { return !blank };
        while fills.front().is_some_and(|again| again.part == fill.part) {
            fills.pop_front();
        }
        match self.actual.stroked.get(&fill.part.start).copied() {
            Some(None) => !blank,
            Some(Some(on_type)) if !fill.owner => !blank && on_type != style,
            None if !fill.owner => {
                if !blank {
                    self.actual.stroked.insert(fill.part.start, None);
                }
                !blank
            }
            _ => {
                self.actual.pending = Some(fill.part);
                false
            }
        }
    }

    /// Add glyph `g` to the open line with the part of the replacement that is pending, or start
    /// another line with it after `finish` ends the open one. The glyph draws `spaces`
    /// ([`SpanGlyph::spaces`]). A `textless` one goes on a line of such glyphs alone
    /// ([`TextLine::textless`]).
    fn push_span_glyph(&mut self, g: &SpanGlyph, spaces: Option<usize>, textless: bool, finish: impl FnOnce(&mut Self)) {
        let part = self.actual.pending.take();
        let text = part.clone().and_then(|part| self.actual.replacement.get(part)).unwrap_or_default().to_string();
        let content = match &part {
            Some(part) if part.start == 0 => TextContent::Actual(&text),
            Some(_) => TextContent::Divided(&text),
            None => TextContent::Pen,
        };
        let mut started = false;
        if !self.text.as_mut().is_some_and(|line| !line.over_fill && line.textless == textless && g.push(line, content)) {
            self.note_undrawn();
            finish(self);
            // A line without glyphs takes any glyph.
            let mut line = TextLine::new(g.at, g.opacity);
            g.push(&mut line, content);
            line.textless = textless;
            self.text = Some(line);
            started = true;
        }
        if let Some(line) = &mut self.text {
            line.note_spaces(spaces);
            line.note_span_glyph(&text, g.draws(spaces.is_some()));
            if let Some(part) = &part {
                line.runs_on = part.end < self.actual.replacement.len();
            }
        }
        self.actual.placed(part, started);
    }

    /// The open line ends: in a font kept with the document it comes in as outlines if it holds
    /// replacement characters its glyphs haven't drawn (#13142).
    pub(super) fn note_undrawn(&mut self) {
        if self.actual.undrawn()
            && let Some(line) = &mut self.text
            && line.file_font
        {
            line.file_conflict = true;
        }
    }

    /// Keep glyph `g`, just added to the open line, as the outline its line may come in as. A
    /// painted glyph goes into a font kept with the document under its own character if it names
    /// one, even when the replacement names another. Only painted glyphs with ink take part in
    /// matching the replacement. A mismatch makes the line come in as outlines (#13142), and so does
    /// a painted glyph with ink whose characters are not in the part of the replacement on its line.
    /// A matched glyph marks where the file put the characters it draws.
    fn keep_span_outline(&mut self, g: &SpanGlyph, o: SpanOutline) {
        let SpanOutline { glyph, m, stroke, ctm, overprint, text, width, vx } = o;
        let drawn = g.paint().cloned().map(|paint| (paint, stroke));
        let outline = glyph.outline();
        // A font the file carries for a family that isn't available draws the replacement's
        // characters with the glyphs gathered for them: the line keeps this glyph only where the
        // replacement names its own characters and the font holds this glyph for them.
        if let Some(font) = self.file_font(g.font, &glyph, &g.look) {
            if let Some(line) = &mut self.text {
                line.file_font = true;
            }
            if drawn.is_some() {
                let mut conflict = false;
                let mut chars = g.own.chars();
                let first = chars.next();
                let multi_char = chars.next().is_some();
                if let (Some(ch), false) = (first, multi_char) {
                    let advance = match vx {
                        Some(vx) => 2.0 * vx,
                        None => width.map_or(500.0, f64::from),
                    };
                    if self.file_glyphs.wants(font, ch) {
                        self.file_glyphs.add(font, FileGlyph { ch, outline: outline.clone(), advance });
                    } else {
                        conflict = self.file_glyphs.conflicts(font, ch, &outline, advance);
                    }
                }
                if outline.elements().is_empty() {
                    self.actual.note_blank();
                } else {
                    let index = self.actual.draws(&g.own).and_then(|index| self.actual.within_part(index));
                    // The kept font stores only standalone glyphs.
                    conflict |= index.is_none() || multi_char;
                    // Where the file put the replacement's characters this glyph draws, so its
                    // spacing (a `TJ` adjustment within the span) is kept.
                    if let (Some(index), Some(line)) = (index, &mut self.text) {
                        line.place_actual(index);
                    }
                }
                if let Some(line) = &mut self.text {
                    line.file_conflict |= conflict;
                }
            }
        }
        let painted = drawn.is_some();
        self.text_glyphs.extend(glyph_run(&glyph, m, drawn, g.opacity, ctm, overprint, text));
        let mut ink = outline;
        if let Some(line) = &mut self.text
            && !ink.elements().is_empty()
        {
            ink.apply_affine(m);
            line.add_ink(&ink);
            line.has_painted_ink |= painted;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ActualText;

    /// A span with `replacement` as its ActualText, open.
    fn span(replacement: &[u8]) -> ActualText {
        let mut a = ActualText::default();
        a.begin();
        assert!(a.set(replacement));
        a
    }

    /// [`span`] whose replacement went whole to its first glyph, which started a line.
    fn placed(replacement: &[u8]) -> ActualText {
        let mut a = span(replacement);
        let whole = 0..a.replacement.len();
        a.placed(Some(whole), true);
        a
    }

    /// Glyphs draw the replacement in order, past whitespace no glyph draws, a ligature's
    /// characters at once, each at the index (in characters) of its first character. A glyph for
    /// another character or for none makes the span mismatch.
    #[test]
    fn glyphs_draw_the_replacement_in_order() {
        let mut a = placed(b"fi x");
        assert_eq!(a.draws("fi"), Some(0));
        assert_eq!(a.draws("x"), Some(3), "past the space no glyph draws");
        assert!(!a.ends_undrawn());

        let mut a = placed(b"a b");
        assert_eq!(a.draws("a"), Some(0));
        assert_eq!(a.draws(" "), Some(1), "a space glyph draws the space");
        assert_eq!(a.draws("b"), Some(2));
        assert!(!a.ends_undrawn());

        // Indexes count characters, not bytes: "é" takes two bytes in UTF-8.
        let mut a = placed(b"\xFE\xFF\x00\xE9\x00\x20\x00\x7A");
        assert_eq!(a.draws("é"), Some(0));
        assert_eq!(a.draws("z"), Some(2));

        let mut a = placed(b"abc");
        assert_eq!(a.draws("A"), None, "a capital for a lowercase letter");
        assert_eq!(a.draws("a"), None, "a later glyph of a mismatched span does not match");
        assert!(!a.undrawn());

        let mut a = placed(b"abc");
        assert_eq!(a.draws(""), None, "a glyph naming no character");
        assert_eq!(a.draws("a"), None, "a later glyph of a mismatched span does not match");
        assert!(!a.undrawn());
    }

    /// The span ends with characters no glyph drew only when a glyph went into a kept font; spaces
    /// left over draw nothing.
    #[test]
    fn a_span_ends_undrawn_only_with_characters_left() {
        let mut a = placed(b"ab");
        assert!(!a.ends_undrawn(), "no glyph in a kept font");
        assert_eq!(a.draws("a"), Some(0));
        assert!(a.undrawn(), "a line ending now shows the undrawn `b`");
        assert!(a.ends_undrawn());
        a.begin();
        assert!(a.undrawn() && !a.ends_undrawn(), "a tag nested in the span is not the span ending");
        assert!(!a.end());
        assert!(a.end());
        assert!(!a.ends_undrawn(), "the span is over");

        let mut a = placed(b"a ");
        assert_eq!(a.draws("a"), Some(0));
        assert!(!a.ends_undrawn());

        let mut a = placed(b"ab");
        assert_eq!(a.draws("a"), Some(0));
        a.placed(None, true);
        assert!(!a.undrawn() && !a.ends_undrawn(), "a line after the replacement's holds none of its characters");
    }

    /// The open line goes on with the replacement's characters until a glyph with no part of it
    /// starts another line; the next span starts on its replacement's line again.
    #[test]
    fn a_span_is_continued_only_past_its_replacements_line() {
        let mut a = placed(b"ab");
        assert_eq!(a.within_part(1), Some(1), "the replacement starts a line");
        a.placed(None, false);
        assert_eq!(a.within_part(1), Some(1), "a glyph after it on the same line");
        a.placed(None, true);
        assert_eq!(a.within_part(1), None, "a glyph after it starts a line");
        a.placed(None, false);
        assert_eq!(a.within_part(1), None, "and the glyphs after that one on its line");
        assert!(a.end());
        assert!(!a.continued, "no span is open");

        let mut a = span(b"ab");
        a.placed(None, true);
        assert_eq!(a.within_part(0), None);
        a.placed(Some(0..2), true);
        assert_eq!(a.within_part(0), Some(0), "the replacement placed after a line flush starts the span's line");
        a.placed(None, true);
        a.begin();
        assert!(a.set(b"c"), "a nested tag keeps the outer owner");
        assert_eq!(a.within_part(0), None, "the outer span goes on");
        assert!(!a.end());
        assert!(a.end());
        a.begin();
        assert!(a.set(b"c"));
        a.placed(Some(0..1), true);
        assert_eq!(a.within_part(0), Some(0), "a new span starts on its replacement's line");
    }

    /// Each part of a divided replacement holds the characters its line's glyphs draw, and a line
    /// that ends has undrawn characters only when a part placed so far does.
    #[test]
    fn a_divided_replacement_is_matched_part_by_part() {
        // "é b": the first part is 3 bytes and 2 characters long.
        let mut a = span(b"\xFE\xFF\x00\xE9\x00\x20\x00\x62");
        a.placed(Some(0..3), true);
        assert_eq!(a.draws("é"), Some(0));
        assert!(!a.undrawn(), "the first line shows all of its part but the space");
        assert_eq!(a.within_part(2), None, "`b` is not on the first line");
        a.placed(Some(3..4), true);
        assert!(a.undrawn(), "`b` is still to be drawn");
        assert_eq!(a.draws("b"), Some(2));
        assert_eq!((a.within_part(2), a.within_part(0)), (Some(0), None), "only `b` is on the second line");
        assert!(!a.ends_undrawn());
    }

    /// A blank glyph (a space) draws none of the replacement: a letter it stands under is still
    /// undrawn when the span ends, while a space is not.
    #[test]
    fn a_blank_kept_glyph_leaves_replacement_ink_undrawn() {
        let mut a = placed(b"a");
        a.note_blank();
        assert!(a.undrawn());
        assert!(a.ends_undrawn());

        let mut a = placed(b" ");
        a.note_blank();
        assert!(!a.undrawn());
        assert!(!a.ends_undrawn());
    }
}
