//! Bounded ownership of authored replacement text (ISO 32000-1, 14.9.4).
//!
//! The glyphs of a span wait until it ends ([`Builder::place_span`]), so that its replacement can be
//! divided over the lines and styles they cover ([`super::actual_text_parts`]). The clips, groups and
//! changes of the graphics state among them wait too ([`Change`]), so that each glyph is still placed
//! in those it was drawn in.

use super::actual_text_parts::{Mark, Start, divide};
use super::builder::glyph_run;
use super::entry::{SPAN_STROKES_OVER_FILLS, SPAN_TEXT_ON_FIRST_LINES};
use super::state::{Builder, FrameKind, GlyphRun, GlyphText, HeldStroke, OpenGroups, fill_rule, same_stroke};
use super::stretched::same_ctm;
use super::{
    Affine, AppearanceItem, BezPath, BlendMode, ClipPath, HashMap, HashSet, Look, MaskSpec, Node, Paint, Placement, Rect, StrokeProps, TextLine,
    Upright,
};
use crate::import_fonts::{FileProgram, NewGlyphs};
use crate::import_text::{SpanGlyphId, TextContent, draws_spaces, same_opacity};
use crate::unpainted::has_open_subpath;
use std::collections::VecDeque;
use std::hash::Hash;
use std::ops::Range;
use std::sync::Arc;
use vectorcraft_doc::stroke_geometry::stretched::LINE_OUTLINE;
use vectorcraft_text::FileGlyph;

/// The most glyphs of a span that wait for its end, for bounded memory on hostile input: the span
/// is placed with those it has then, and its later glyphs up to as many at a time, with no text.
const MAX_SPAN_GLYPHS: usize = 16_384;

/// The most bytes the characters and looks of a span's waiting glyphs keep
/// ([`SpanGlyph::look_bytes`]), those of a longer single one aside, and the changes among them
/// ([`Builder::waits`]): a `ToUnicode` map or a font name may give every glyph a very long string, and a
/// clip may have a very long path. Past it the span is placed as past [`MAX_SPAN_GLYPHS`].
const MAX_SPAN_BYTES: usize = 8 << 20;

/// The most filled glyphs of a span kept for the strokes over them ([`ActualText::unstroked`]), for
/// bounded memory on hostile input. A stroke over a later one has no text.
const MAX_SPAN_FILLS: usize = 1 << 16;

/// The most glyphs drawn between two alike at one place that are compared with them in a span
/// ([`ActualText::again`]), for bounded work on hostile input. Past it the second one is drawn too.
const MAX_SPAN_PAIRS: usize = 1 << 22;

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
    /// None of the owner's glyphs is placed yet, so the first of them take the replacement
    /// ([`Builder::place_span`]).
    gathering: bool,
    /// The owner's first glyphs took all of the replacement because no more could wait
    /// ([`Builder::place_full_span`]), so the lines after theirs have no text.
    cut: bool,
    /// The owner's glyphs that wait to be placed, and the changes among them: all so far while
    /// [`Self::gathering`], and then those since the last ones placed.
    waiting: Waiting,
    /// During gathering, an invisible glyph waits for the replacement.
    waiting_unseen: bool,
    /// The part of [`Self::replacement`] (a byte range) the next glyph placed takes.
    pending: Option<Range<usize>>,
    /// The glyphs filled and not stroked yet, by what is drawn where ([`SpanGlyph::place`]), those
    /// alike in the order they were filled: a stroke that can't go on the line of its fill is type of
    /// its own with the part that one took. One stroke takes each, so strokes repeated over a glyph
    /// don't repeat a long replacement.
    unstroked: HashMap<Place, VecDeque<FilledGlyph>>,
    /// The font and exact origin of each glyph added to [`Self::unstroked`].
    filled_at: HashSet<(u128, [u64; 2])>,
    /// How many glyphs were added to [`Self::unstroked`].
    fills: usize,
    /// How the glyphs filled so far are placed, by font, glyph and exact origin
    /// ([`Self::placement`]).
    placements: HashMap<(u128, Option<u32>, [u64; 2]), Vec<Placement>>,
    /// The places of those glyphs.
    ways: HashSet<Place>,
    /// How the strokes over the glyphs of each part come in, by where the part starts (bytes), once
    /// one is drawn.
    stroked: HashMap<usize, PartStroke>,
    /// The places of the glyphs in [`Self::unstroked`] that show something, by where the part whose text
    /// draws them starts (bytes).
    shown: HashMap<usize, Vec<Place>>,
    /// The last part of the replacement went to an invisible glyph, so its text draws no other.
    unseen: bool,
    /// Only invisible glyphs take the replacement, and the visible ones beside them in a font kept with the
    /// document are outlines ([`Builder::text_for_seen`]): no line lacks a glyph for it ([`Self::undrawn`]).
    unseen_keeps: bool,
    /// The origins of the invisible glyphs placed so far ([`Self::hidden_at`]).
    unseen_at: HashSet<[u64; 2]>,
    /// Whether the type of a space of a font [draws it](Builder::space_shows), by font and glyph.
    spaces: HashMap<(u128, Option<u32>), bool>,
    /// The last part of the replacement placed so far (a byte range).
    last: Range<usize>,
    /// Where the glyphs are in the replacement.
    cursor: Cursor,
    /// Where they are, while strokes over glyphs filled before draw a part of the replacement again
    /// with a [`Self::cursor`] of their own ([`Self::repeat`]).
    aside: Option<Cursor>,
    /// A glyph over others ([`Again::Over`]) ended the line of the last part, and no glyph took a part
    /// since: those filled since are drawn by the text of that part ([`Self::past_text`]).
    past_over: bool,
    /// The owner's span has a painted glyph in a font kept with the document.
    kept: bool,
    /// What was drawn last at each place ([`Self::again`]).
    drawn: HashMap<Place, Drawn>,
    /// How many bytes were put in [`Self::drawn`], those replaced since included. Past [`MAX_SPAN_BYTES`]
    /// it is given up.
    drawn_bytes: usize,
    /// How many glyphs of the span were drawn ([`Self::again`]).
    glyphs: usize,
    /// A box round all that each glyph noted there paints, in the order they were drawn, and the place
    /// among the glyphs of the span of the last one that repeats it.
    reaches: Vec<(Rect, usize)>,
    /// How many of [`Self::reaches`] were compared with glyphs drawn again ([`MAX_SPAN_PAIRS`]).
    pairs: usize,
    /// How many times something else was drawn, or the blend mode or the soft mask changed
    /// ([`Self::end_pass`]).
    pass: usize,
    /// Where the span drew glyphs of Type 3 fonts ([`Self::draws_letter_again`]).
    letters: HashSet<Place>,
}

/// How the strokes over the glyphs of a part of the replacement come in ([`ActualText::stroked`]).
enum PartStroke {
    /// The text of the part draws strokes that match these settings.
    Type { look: Arc<Look>, opacity: f32, blend: BlendMode, mask: Option<Arc<MaskSpec>>, pen: Option<StrokeProps>, ctm: Affine },
    /// The strokes go over some of its glyphs alone, or over each in another way: they are outlines.
    Outlines,
}

/// The stroke a glyph is drawn with, and the matrix that one is under.
#[derive(Clone, Copy)]
struct Pen<'a> {
    stroke: Option<&'a StrokeProps>,
    ctm: Affine,
}

impl PartStroke {
    fn from_type(g: &SpanGlyph, drawn: Pen<'_>, blend: BlendMode, mask: Option<&Arc<MaskSpec>>) -> Self {
        Self::Type { look: g.look.clone(), opacity: g.opacity, blend, mask: mask.cloned(), pen: drawn.stroke.cloned(), ctm: drawn.ctm }
    }

    /// Does the text of the part draw this stroke?
    fn draws(&self, g: &SpanGlyph, drawn: Pen<'_>, blend: BlendMode, mask: Option<&Arc<MaskSpec>>) -> bool {
        let Self::Type { look, opacity, blend: own_blend, mask: own_mask, pen, ctm } = self else { return false };
        let same_mask = match (own_mask.as_ref(), mask) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        *own_blend == blend
            && same_mask
            && g.strokes_as(look, *opacity)
            && (look.stroke.as_ref().is_some_and(|s| s.round_pen) || (same_stroke(pen.as_ref(), drawn.stroke) && same_ctm(*ctm, drawn.ctm, true)))
    }
}

/// What a span drew last at a place ([`ActualText::spot`]).
#[derive(Default)]
struct Drawn {
    fill: Option<Drawing>,
    /// The last stroke over that fill, or with no fill below it.
    stroke: Option<Drawing>,
    /// That fill is on a line of type and no stroke is over it yet.
    unstroked: bool,
}

/// A glyph of a span as it was drawn, without its outline.
struct Drawing {
    run: GlyphRun,
    /// [`ActualText::pass`] then.
    pass: usize,
    /// Its place in [`ActualText::reaches`].
    index: usize,
}

/// What a glyph of a span is to those drawn before it at the same place ([`ActualText::again`]).
#[derive(Clone, Copy, PartialEq)]
enum Again {
    /// Nothing was drawn there, or it is the first stroke over a glyph filled there.
    First,
    /// It is drawn as before, so that it adds nothing.
    Repeats,
    /// It is drawn over them. The type of the span can't draw it, so it comes in as an outline.
    Over,
}

/// How far the glyphs of a span have drawn its replacement.
#[derive(Default)]
struct Cursor {
    /// The part placed last, in characters of the replacement.
    part: Range<usize>,
    /// The byte offset just past the last non-whitespace character of the parts placed so far, or
    /// zero if there is none: characters before it are still to be drawn while [`Self::drawn`] is
    /// below it.
    part_ink_end: usize,
    /// How far into the replacement (in bytes) the glyphs have drawn.
    drawn: usize,
    /// [`Self::drawn`] in characters, counted as glyphs match.
    drawn_chars: usize,
    /// A painted glyph with ink did not match the replacement.
    mismatched: bool,
    /// A glyph that took no part of the replacement started a line after the one the last part went
    /// to, so the open line holds glyphs whose characters are on an earlier line
    /// ([`ActualText::within_part`]).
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

    /// The owner's span ends, before its glyphs are placed. A soft hyphen that replaces one visible hyphen,
    /// all that the span draws, marks where a line breaks a word (ISO 32000-1, 14.8.2.2.3). The hyphen is its
    /// own text then, as a soft hyphen in type shows nothing inside a line.
    pub(super) fn keep_hyphen(&mut self) {
        if !self.gathering || self.replacement != "\u{ad}" {
            return;
        }
        let waiting = &self.waiting.glyphs;
        let Some(first) = waiting.first().filter(|g| matches!(g.own.as_str(), "-" | "\u{2010}")) else { return };
        // A glyph that is filled and stroked is there twice.
        if waiting.iter().any(SpanGlyph::seen) && waiting.iter().all(|g| g.own == first.own && g.origin() == first.origin()) {
            self.replacement.clone_from(&first.own);
        }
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
            self.cursor.continued |= started;
            return;
        };
        self.cursor.continued = false;
        // A stroke that takes an earlier part again does so aside from the other glyphs.
        self.past_over &= self.aside.is_some();
        let text = self.replacement.get(part.clone()).unwrap_or_default();
        self.cursor.part = self.cursor.part.end..self.cursor.part.end + text.chars().count();
        let ink = text.trim_end().len();
        if ink > 0 {
            self.cursor.part_ink_end = part.start + ink;
        }
        // A stroke may take an earlier part again ([`Builder::take_filled_part`]).
        if part.start >= self.last.start {
            self.last = part;
        }
    }

    /// The part of the replacement placed last, which ends at `end` (in bytes), went to a glyph whose type
    /// is not in a font kept with the document, or is invisible. That type holds all of it, whatever
    /// characters its glyphs stand for, so the visible glyphs in a kept font after them draw what follows
    /// it ([`Self::draws`]).
    fn drawn_by_type(&mut self, end: usize) {
        let cursor = &mut self.cursor;
        if cursor.drawn < end {
            (cursor.drawn, cursor.drawn_chars) = (end, cursor.part.end);
        }
    }

    /// Record a fill at `place` and whether it takes the last part of the replacement (`owner`).
    /// Stroke coverage counts visible glyphs the part draws, excluding later outlines in a kept font.
    fn filled(&mut self, place: Place, owner: bool, shows: bool, kept: bool) {
        if self.fills < MAX_SPAN_FILLS && !self.last.is_empty() {
            self.fills += 1;
            self.filled_at.insert((place.0, place.2));
            let outlined = kept && self.cursor.continued;
            if shows && !outlined {
                self.shown.entry(self.last.start).or_default().push(place);
            }
            let fill = FilledGlyph { part: self.last.clone(), first: self.cursor.part.start, owner, apart: self.cursor.continued, outlined };
            self.unstroked.entry(place).or_default().push_back(fill);
        }
    }

    /// The strokes among the glyphs `waiting`, those of one [stretch](SpanGlyph::stretch), over the glyphs
    /// of a part of the replacement filled before them are outlines ([`PartStroke::Outlines`]) unless alike
    /// strokes cover every visible glyph drawn by the part's text. The work is in proportion to the glyphs
    /// waiting and those filled.
    fn outline_uneven_strokes<'a>(&mut self, waiting: impl Iterator<Item = &'a SpanGlyph>) {
        if self.unstroked.is_empty() {
            return;
        }
        let mut strokes: HashMap<Place, (&SpanGlyph, &SpanOutline)> = HashMap::new();
        for g in waiting.filter(|g| g.strokes() && !g.over) {
            if let Some(outline) = g.outline.as_deref() {
                strokes.entry(self.kept_fill(g).unwrap_or_else(|| g.place())).or_insert((g, outline));
            }
        }
        // One blend mode and soft mask are on for all the glyphs of a stretch.
        let blend = BlendMode::Normal;
        let uneven = strokes.iter().filter_map(|(place, &(g, outline))| {
            let start = self.unstroked.get(place)?.front().filter(|fill| fill.owner)?.part.start;
            let stroke = PartStroke::from_type(g, outline.pen(), blend, None);
            let alike = |place: &Place| strokes.get(place).is_some_and(|&(g, outline)| stroke.draws(g, outline.pen(), blend, None));
            (!self.shown.get(&start)?.iter().all(alike)).then_some(start)
        });
        let uneven: Vec<usize> = uneven.collect();
        for start in uneven {
            self.stroked.entry(start).or_insert(PartStroke::Outlines);
        }
    }

    /// Whether no text of the span draws a glyph at `origin` that is the first to show something there: the
    /// last part of the replacement went to an invisible glyph, or one is at that origin.
    fn hidden_at(&self, origin: [u64; 2]) -> bool {
        self.unseen || self.unseen_at.contains(&origin)
    }

    /// An invisible glyph was placed at `origin` ([`Self::hidden_at`]).
    fn note_unseen(&mut self, origin: [u64; 2]) {
        if self.unseen_at.len() < MAX_SPAN_FILLS {
            self.unseen_at.insert(origin);
        }
    }

    /// The open line has no text, after a glyph over others ended the line of the last part: the type of
    /// that part draws its glyphs, and a stroke unlike that of the type is an outline
    /// ([`Builder::take_filled_part`]).
    fn past_text(&self) -> bool {
        self.past_over && self.cursor.continued
    }

    /// Which of the ways glyph `g` was filled at its origin so far is its own. For a stroke with none
    /// just the same, it is the last one that a stroke like it is over on a line
    /// ([`Placement::same_as`]), or `None`.
    fn placement(&mut self, g: &SpanGlyph) -> Option<Way> {
        /// The most ways a glyph was filled at one origin that are compared with that of a stroke, the
        /// last ones, for bounded work for each glyph.
        const MAX_PLACEMENTS: usize = 64;
        let own = way(&g.at);
        let (font, glyph, origin) = (g.drawn_from(), g.glyph, g.origin());
        let place = (font, glyph, origin, Some(own));
        if g.look.fill.is_none() {
            if self.ways.contains(&place) {
                return Some(own);
            }
            return self.placements.get(&(font, glyph, origin))?.iter().rev().find(|at| at.same_as(&g.at)).map(way);
        }
        if self.ways.len() < MAX_SPAN_FILLS && self.ways.insert(place) {
            let at = self.placements.entry((font, glyph, origin)).or_default();
            if at.len() >= MAX_PLACEMENTS {
                at.remove(0);
            }
            at.push(g.at);
        }
        Some(own)
    }

    /// Another filled glyph kept for the strokes over it ([`Self::unstroked`]) that stroke `g` is over
    /// on a line, when the last one filled there ([`Self::placement`]) isn't kept or is stroked already,
    /// and none was filled just as `g` is: the last one that no stroke is over yet, or the last one.
    fn kept_fill(&self, g: &SpanGlyph) -> Option<Place> {
        let (font, glyph, origin) = (g.font, g.glyph, g.origin());
        let free = |place: &Place| self.unstroked.get(place).is_some_and(|fills| !fills.is_empty());
        if free(&g.place()) || self.ways.contains(&(font, glyph, origin, Some(way(&g.at)))) {
            return None;
        }
        let near = self.placements.get(&(font, glyph, origin))?.iter().rev().filter(|at| at.same_as(&g.at));
        let mut near = near.map(|at| (font, glyph, origin, Some(way(at)))).filter(|place| self.unstroked.contains_key(place));
        near.clone().find(free).or_else(|| near.next())
    }

    /// Where glyph `g` is drawn, for the glyphs drawn there again ([`Self::again`]): for a stroke that is
    /// just as no glyph filled there, the last of those it is over on a line that no stroke is over yet,
    /// or the last one ([`Self::kept_fill`]).
    fn spot(&self, g: &SpanGlyph) -> Place {
        let (font, glyph, origin) = (g.drawn_from(), g.glyph, g.origin());
        let place = |turn| (font, glyph, origin, Some(turn));
        let own = place(g.placement.unwrap_or_else(|| way(&g.at)));
        let free = |spot: &Place| self.drawn.get(spot).is_some_and(|drawn| drawn.unstroked);
        if !g.strokes() || free(&own) || self.ways.contains(&place(way(&g.at))) {
            return own;
        }
        let near = self.placements.get(&(font, glyph, origin)).into_iter().flatten().rev().filter(|at| at.same_as(&g.at));
        near.map(|at| place(way(at))).find(free).unwrap_or(own)
    }

    /// What glyph `g`, drawn next, is to those the span drew before at the same place, which it is
    /// noted with. `until`: the place among the glyphs of the span of the last one waiting that repeats it
    /// ([`last_repeats`]). A glyph that [`adds_nothing`] over the one drawn last at its place repeats it,
    /// unless another one drawn between the two reaches it and isn't repeated after it: the last glyph over
    /// each point then looks the same. One of the text object of a glyph drawn last there is noted to
    /// replace that one ([`GlyphText::replaces`]). The first one there is over the others too where only
    /// invisible glyphs have the text for it ([`Self::hidden_at`]).
    fn again(&mut self, g: &mut SpanGlyph, until: usize) -> Again {
        let at = self.glyphs;
        self.glyphs = at.saturating_add(1);
        let hidden = self.hidden_at(g.origin());
        let Some((run, reach)) = g.drawing() else {
            // A space with ink, which may be over any of the others.
            if g.drawn().is_none() {
                return Again::First;
            }
            self.end_pass();
            return if hidden { Again::Over } else { Again::First };
        };
        if self.drawn_bytes > MAX_SPAN_BYTES {
            // What was drawn there isn't known: a glyph of a Type 3 font read as art comes in.
            return if g.art().is_empty() && !hidden { Again::First } else { Again::Over };
        }
        let pass = self.pass;
        let spot = self.spot(g);
        let drawn = self.drawn.entry(spot).or_default();
        let first = drawn.fill.is_none() && drawn.stroke.is_none();
        let last = if g.strokes() { &drawn.stroke } else { &drawn.fill };
        let alike = |last: &&Drawing| last.pass == pass && adds_nothing(&last.run, &run, g.shows_below()) && !g.draws_lines();
        let repeats = last.as_ref().filter(alike).is_some_and(|last| {
            let since = self.reaches.get(last.index.saturating_add(1)..).unwrap_or_default();
            self.pairs = self.pairs.saturating_add(since.len());
            self.pairs <= MAX_SPAN_PAIRS && !since.iter().any(|(a, until)| *until < at && overlap(a, &reach))
        });
        let again = if (first && !hidden) || (g.strokes() && drawn.unstroked) {
            Again::First
        } else if repeats {
            return Again::Repeats;
        } else {
            Again::Over
        };
        let object = run.text.object;
        let replaces = [&drawn.fill, &drawn.stroke].into_iter().flatten().any(|last| object.is_some() && last.run.text.object == object);
        g.set_replaces(replaces);
        let dashes = run.stroke.as_ref().map_or(0, |stroke| std::mem::size_of_val(stroke.dash_array.as_slice()));
        let bytes = std::mem::size_of::<Drawing>().saturating_add(look_bytes(&g.look)).saturating_add(dashes);
        let last = Some(Drawing { run, pass, index: self.reaches.len() });
        self.reaches.push((reach, until));
        if g.strokes() {
            (drawn.stroke, drawn.unstroked) = (last, false);
        } else {
            *drawn = Drawn { fill: last, stroke: None, unstroked: again == Again::First };
        }
        self.drawn_bytes = self.drawn_bytes.saturating_add(bytes);
        if self.drawn_bytes > MAX_SPAN_BYTES {
            (self.drawn, self.reaches) = (HashMap::new(), vec![]);
        }
        again
    }

    /// Count the waiting glyphs of Type 3 fonts drawn again that leave something in the art in
    /// [`Waiting::shown`], by the rule of [`Self::again`]: one that repeats the last at its place adds
    /// nothing, and one over others there comes in only as art. Each glyph is looked at once, where a
    /// change ends the open line: no glyph after it repeats one before it.
    fn note_letters_again(&mut self) {
        let mut looks = std::mem::take(&mut self.waiting.looks);
        let from = std::mem::replace(&mut looks.glyphs, self.waiting.glyphs.len());
        let glyphs = self.waiting.glyphs.get(from..).unwrap_or_default();
        let mut shown = self.waiting.shown;
        let until = if glyphs.iter().any(|g| g.letter.is_some()) { last_repeats(glyphs) } else { vec![] };
        for ((i, g), until) in (from..).zip(glyphs).zip(until) {
            if g.space() && g.drawn().is_some() {
                looks.pass = i;
            }
            let Some(letter) = g.letter.as_deref().filter(|_| g.look.fill.is_some()) else { continue };
            let Some((_, reach)) = g.drawing() else { continue };
            let place = g.place();
            let last = looks.drawn.get(&place).copied();
            let alike = |last: usize| self.waiting.glyphs.get(last).is_some_and(|last| last.stretch == g.stretch && repeats_letter(last, g));
            let repeats = last.filter(|(last, _)| *last >= looks.pass && alike(*last)).is_some_and(|(_, index)| {
                let since = looks.reaches.get(index.saturating_add(1)..).unwrap_or_default();
                looks.pairs = looks.pairs.saturating_add(since.len());
                looks.pairs <= MAX_SPAN_PAIRS && !since.iter().any(|(a, until)| *until < i && overlap(a, &reach))
            });
            if repeats {
                continue;
            }
            let forgotten = self.drawn_bytes > MAX_SPAN_BYTES;
            let over = last.is_some() || forgotten || self.drawn.contains_key(&place) || self.hidden_at(g.origin());
            let shows = if over { !letter.art.is_empty() } else { !g.blank() };
            if shows {
                shown = shown.max(i.saturating_add(1));
            }
            looks.drawn.insert(place, (i, looks.reaches.len()));
            looks.reaches.push((reach, from.saturating_add(until)));
        }
        self.waiting.shown = shown;
        self.waiting.looks = looks;
    }

    /// Something else is drawn next, or the blend mode or the soft mask changes: a glyph drawn just as
    /// before after it is drawn over it, or shows another way.
    pub(super) fn end_pass(&mut self) {
        self.pass = self.pass.wrapping_add(1);
    }

    /// Strokes over glyphs filled before go on with the part of the replacement that starts at
    /// `start` (in bytes and in characters), which the first of them takes, or with text that isn't
    /// their own (`None`). The glyphs after them go on where the others were ([`Self::resume`]).
    fn repeat(&mut self, start: Option<(usize, usize)>) {
        let (drawn, drawn_chars) = start.unwrap_or_default();
        let cursor = Cursor { part: drawn_chars..drawn_chars, drawn, drawn_chars, mismatched: start.is_none(), ..Cursor::default() };
        let before = std::mem::replace(&mut self.cursor, cursor);
        self.aside.get_or_insert(before);
    }

    /// The glyphs go on from the others after strokes that drew a part again ([`Self::repeat`]), on
    /// a line after that of the last part.
    fn resume(&mut self) {
        if let Some(cursor) = self.aside.take() {
            self.cursor = Cursor { continued: true, ..cursor };
        }
    }

    /// Stroke `g`, which is `blank` where it shows nothing, goes on the line of the glyph it is over,
    /// the last one filled at its place ([`Builder::hold_stroke`]). `true`: neither the type of that line
    /// nor that of the part shows the stroke. A visible stroke over an outlined fill stays an outline.
    fn stroked_on_line(&mut self, g: &SpanGlyph, drawn: Pen<'_>, blank: bool, blend: BlendMode, mask: Option<&Arc<MaskSpec>>) -> bool {
        let Some(fill) = self.unstroked.get_mut(&g.place()).and_then(VecDeque::pop_back) else { return false };
        if fill.outlined {
            return !blank;
        }
        let start = fill.part.start;
        let by_type = blank || !fill.apart || self.stroked.get(&start).is_some_and(|stroke| stroke.draws(g, drawn, blend, mask));
        if fill.owner {
            self.stroked.insert(start, PartStroke::from_type(g, drawn, blend, mask));
        } else if !blank {
            self.stroked.entry(start).or_insert(PartStroke::Outlines);
        }
        !by_type
    }

    /// Note a Type 3 glyph by its `key` and placement `at`. Read its art if it repeats at that place,
    /// if invisible glyphs keep its text there ([`Self::hidden_at`]), or if invisible glyphs waiting for
    /// the replacement may keep the text. `None`: its art isn't needed. `Some(false)`: only the last of
    /// these holds, so its art may not be.
    pub(super) fn draws_letter_again(&mut self, key: u128, at: &Placement) -> Option<bool> {
        let place = (key, None, [at.origin.x.to_bits(), at.origin.y.to_bits()], Some(way(at)));
        let drawn = |letters: &mut HashSet<Place>| letters.contains(&place) || (letters.len() < MAX_SPAN_FILLS && !letters.insert(place));
        let again = self.active() && (drawn(&mut self.letters) || self.hidden_at(place.2));
        (again || (self.active() && self.gathering && self.waiting_unseen)).then_some(again)
    }

    /// Where the character at `index` of the replacement ([`Self::draws`]) is in the part placed
    /// last (in characters). `None` when that part doesn't hold it, or went to a line before the
    /// open one: type on the open line can't draw the character there.
    fn within_part(&self, index: usize) -> Option<usize> {
        let Cursor { part, continued, .. } = &self.cursor;
        (!continued && part.contains(&index)).then(|| index - part.start)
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
        let cursor = &mut self.cursor;
        if cursor.mismatched {
            return None;
        }
        self.kept = true;
        if own.is_empty() {
            cursor.mismatched = true;
            return None;
        }
        let rest = self.replacement.get(cursor.drawn..).unwrap_or_default();
        // Try to match at the current position before skipping undrawn whitespace.
        let next = if rest.starts_with(own) { rest } else { rest.trim_start() };
        if !next.starts_with(own) {
            cursor.mismatched = true;
            return None;
        }
        let skipped = rest.len() - next.len();
        let start = cursor.drawn_chars + rest.get(..skipped).unwrap_or_default().chars().count();
        cursor.drawn += skipped + own.len();
        cursor.drawn_chars = start + own.chars().count();
        Some(start)
    }

    /// The owner's span drew glyphs in a font kept with the document, and the parts of its
    /// replacement placed so far still name characters beyond those its glyphs drew
    /// ([`Self::draws`]): the open line, if it ends now, holds characters the kept font would draw
    /// though the file did not draw them there.
    /// Returns `false` after a mismatch, since the caller marks that glyph's line and later
    /// lines with painted glyphs with ink as conflicting through [`Self::draws`], and on a line
    /// after the last part's ([`Cursor::continued`]), which holds none of its characters. So it does where
    /// invisible type keeps the replacement ([`Self::unseen_keeps`]), which shows none of it.
    pub(super) fn undrawn(&self) -> bool {
        let cursor = &self.cursor;
        self.active() && self.kept && !self.unseen_keeps && !cursor.mismatched && !cursor.continued && cursor.drawn < cursor.part_ink_end
    }

    /// How many glyphs of the owner's span wait to be placed.
    pub(super) fn waiting_len(&self) -> usize {
        self.waiting.glyphs.len()
    }

    /// Set the waiting glyphs in the font of `look` in the face it names ([`Look::take_face`]).
    pub(super) fn take_face(&mut self, look: &Look) {
        // The last look that the glyphs shared, and what it became.
        let mut taken: Option<(Arc<Look>, Arc<Look>)> = None;
        for g in self.waiting.glyphs.iter_mut().filter(|g| g.look.font == look.font) {
            let shared = taken.take().filter(|(old, _)| Arc::ptr_eq(old, &g.look));
            let (old, new) = shared.unwrap_or_else(|| {
                let mut new = Look::clone(&g.look);
                new.take_face(look);
                (g.look.clone(), Arc::new(new))
            });
            g.look = new.clone();
            taken = Some((old, new));
        }
    }

    /// Take what waits aside while a nested reading runs ([`Builder::take_type`]), so that it doesn't
    /// place it in its own art.
    pub(super) fn take_waiting(&mut self) -> Waiting {
        std::mem::take(&mut self.waiting)
    }

    /// Go on waiting with what was taken aside ([`Self::take_waiting`]).
    pub(super) fn give_back_waiting(&mut self, waiting: Waiting) {
        self.waiting = waiting;
    }

    /// The owner's span is ending while [`Self::undrawn`].
    pub(super) fn ends_undrawn(&self) -> bool {
        self.ending() && self.undrawn()
    }
}

/// What is drawn where in a span: the font, or the glyph itself of a Type 3 one
/// ([`SpanGlyph::drawn_from`]), the glyph in it, its exact origin, and which way of placing it there
/// ([`ActualText::placement`]). A stroke over a filled glyph has the same.
type Place = (u128, Option<u32>, [u64; 2], Option<Way>);

/// A way of placing a glyph at an origin: its exact direction, size, horizontal scale and slant.
type Way = [u64; 5];

/// The way of placing a glyph `at`.
fn way(at: &Placement) -> Way {
    [at.dir.x, at.dir.y, at.size, at.h_scale, at.slant].map(f64::to_bits)
}

/// A filled glyph of a span, for a stroke drawn over it later.
struct FilledGlyph {
    /// The last part of the replacement at this fill (a byte range).
    part: Range<usize>,
    /// Where that part starts, in characters.
    first: usize,
    /// It took that part: the glyphs after it have no text of their own.
    owner: bool,
    /// It is on a line after the one the part went to: the type of its own line doesn't draw it.
    apart: bool,
    /// This glyph uses a kept font and comes in as an outline on a later line.
    outlined: bool,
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

/// What the file does between the glyphs of a span other than draw: it waits with them, and is made
/// ([`Builder::change`]) once the glyphs drawn before it are placed.
pub(super) enum Change {
    /// The blend mode becomes this one.
    Blend(BlendMode),
    /// The soft mask becomes this one, or none.
    Mask(Option<Arc<MaskSpec>>),
    /// A clip begins, and the innermost one ends. One `to_box` clips to a box of the page.
    Clip {
        clip: ClipPath,
        to_box: bool,
    },
    EndClip,
    /// A transparency group begins, and the innermost one ends.
    Group {
        opacity: f32,
        mask: Option<Arc<MaskSpec>>,
        blend: BlendMode,
    },
    EndGroup,
    /// The interpreter asks about the group it draws next ([`super::state::OpenGroups::ask`]).
    Ask,
    /// The group that just began is a knockout group.
    Knockout,
    /// The group that just began is isolated.
    Isolated,
    /// The constant alpha and the soft mask become part of the shape, or of the opacity
    /// ([`Builder::alpha_is_shape`]).
    AlphaIsShape(bool),
}

/// The glyphs of a span that wait for its end, and the changes among them.
#[derive(Default)]
pub(super) struct Waiting {
    glyphs: Vec<SpanGlyph>,
    /// Each change with how many of [`Self::glyphs`] are drawn before it.
    changes: Vec<(usize, Change)>,
    /// How many bytes both keep ([`MAX_SPAN_BYTES`]).
    bytes: usize,
    /// How many of [`Self::changes`] can end the open line ([`SpanGlyph::stretch`]).
    stretch: usize,
    /// How many of [`Self::glyphs`] are drawn up to the last one that leaves something in the art:
    /// one that isn't [blank](SpanGlyph::blank), or a [space with ink](Builder::keeps_space_ink). Those of
    /// Type 3 fonts [drawn again](SpanGlyph::letter_again) count once they are
    /// [looked at](ActualText::note_letters_again).
    shown: usize,
    looks: LetterLooks,
    /// One of [`Self::glyphs`] has a stroke.
    stroked: bool,
    /// How many of [`Self::glyphs`] the changes have added to the art.
    emitted: usize,
    /// The blend mode after [`Self::changes`], when one of them sets it.
    blend: Option<BlendMode>,
    /// The soft mask after [`Self::changes`], when one of them sets it.
    mask: Option<Option<Arc<MaskSpec>>>,
    /// Whether alpha is shape after [`Self::changes`], when one of them sets it.
    alpha_is_shape: Option<bool>,
    /// The clips that begin among [`Self::changes`] and don't end there: which do nothing, and for the
    /// inner one of a pair ([`crate::unpainted`]) how many of [`Self::glyphs`] are drawn before it.
    clips: Vec<(bool, Option<usize>)>,
    /// The index of the last clip opening in [`Self::changes`] and how many waiting glyphs are in the
    /// art when replay records that opening. For a page box without its own frame, the count precedes
    /// any flush at the opening. Completing a pair or closing a clip clears the entry.
    last_clip: Option<(usize, usize)>,
    /// The clip that began or ended last among [`Self::changes`] is the inner one of a pair, which ended
    /// with no glyph in it that [leaves something in the art](Self::shown). `None`: no clip begins or ends among them.
    empty_pair: Option<bool>,
    /// How many of the clips that begin before [`Self::changes`] end there.
    ended: usize,
    /// The groups open after [`Self::changes`], when there are any changes.
    groups: Option<OpenGroups>,
}

impl Waiting {
    /// How many bytes it keeps with one more glyph, which stands for `own` in `look`. Glyphs one after
    /// another in the same look share it.
    fn bytes_with(&self, own: &str, look: &Look) -> usize {
        let bytes = self.bytes.saturating_add(own.len());
        let shared = self.glyphs.last().is_some_and(|last| *last.look == *look);
        if shared { bytes } else { bytes.saturating_add(look_bytes(look)) }
    }
}

/// What the waiting glyphs of Type 3 fonts draw, for [`ActualText::note_letters_again`].
#[derive(Default)]
struct LetterLooks {
    /// How many of [`Waiting::glyphs`] were looked at.
    glyphs: usize,
    /// The last filled one at each place that doesn't repeat the one before it there: its index in
    /// [`Waiting::glyphs`] and its place in [`Self::reaches`].
    drawn: HashMap<Place, (usize, usize)>,
    /// A box round all that each of those paints, and the index of the last glyph that repeats it.
    reaches: Vec<(Rect, usize)>,
    /// The index of the last space of an outline font with ink, after which no glyph repeats one before it
    /// ([`ActualText::end_pass`]).
    pass: usize,
    /// How many of [`Self::reaches`] were compared with glyphs drawn again ([`MAX_SPAN_PAIRS`]).
    pairs: usize,
}

/// What [`Builder::actual_type3_glyph`] needs of a glyph of a Type 3 font in a span beyond its
/// placement and look.
pub(super) struct ActualLetter {
    /// The characters the glyph itself stands for, which may be empty.
    pub(super) own: String,
    /// Tells it from the other glyphs of its font and of others.
    pub(super) key: u128,
    /// The art it draws where the span drew it before ([`ActualText::draws_letter_again`]), and how
    /// far that reaches if it is known.
    pub(super) art: Vec<Arc<Node>>,
    pub(super) reach: Option<Rect>,
    /// Maps the glyph to the page when its ink is read ([`Builder::reads_type3_ink`]).
    pub(super) over: Option<Affine>,
    /// Its art may show what is below it.
    pub(super) see_through: bool,
    /// The span drew it at this place before, or invisible glyphs keep the text there.
    pub(super) again: bool,
    /// How many of the import's objects the art takes, without the cells of patterns read for it.
    pub(super) objects: usize,
}

/// A glyph of a span, waiting to be placed.
pub(super) struct SpanGlyph {
    /// How many of the changes before it in the span can end the open line: glyphs with another number
    /// take parts of their own, also along one baseline.
    stretch: usize,
    /// A blend mode or a soft mask is on where it is drawn, after the changes before it.
    blended: bool,
    font: u128,
    /// The glyph in its font; `None` for a Type 3 glyph.
    glyph: Option<u32>,
    at: Placement,
    /// Which way of placing it at its origin that is ([`ActualText::placement`]).
    placement: Option<Way>,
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
    /// What a Type 3 glyph is drawn from; `None` for any other.
    letter: Option<Box<SpanLetter>>,
    /// It is drawn over glyphs of the span at the same place ([`Again::Over`]).
    over: bool,
    /// It is a mark of the letter drawn before it ([`note_marks`]).
    of_letter: bool,
}

/// A glyph of a span in a Type 3 font (see [`ActualLetter`]).
struct SpanLetter {
    key: u128,
    art: Vec<Arc<Node>>,
    reach: Option<Rect>,
    over: Option<Affine>,
    see_through: bool,
    again: bool,
    objects: usize,
    /// The text-showing operator that shows it.
    text: GlyphText,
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

impl SpanOutline {
    fn pen(&self) -> Pen<'_> {
        Pen { stroke: self.stroke.as_ref(), ctm: self.ctm }
    }

    /// The advance of the glyph in a font kept with the document.
    fn file_advance(&self) -> f64 {
        match self.vx {
            Some(vx) => 2.0 * vx,
            None => self.width.map_or(500.0, f64::from),
        }
    }
}

impl SpanGlyph {
    /// It strokes and doesn't fill, as a glyph of a stroke pass does.
    fn strokes(&self) -> bool {
        self.look.fill.is_none() && self.look.stroke.is_some()
    }

    /// What is drawn where, which a stroke over it has too.
    fn place(&self) -> Place {
        (self.drawn_from(), self.glyph, self.origin(), self.placement)
    }

    /// Its font, or itself for a Type 3 glyph, which has no number in its font.
    fn drawn_from(&self) -> u128 {
        self.letter.as_ref().map_or(self.font, |letter| letter.key)
    }

    /// The art read for a Type 3 glyph drawn again.
    fn art(&self) -> &[Arc<Node>] {
        self.letter.as_ref().map(|letter| letter.art.as_slice()).unwrap_or_default()
    }

    /// It is a filled Type 3 glyph that the span drew at its place before, or where invisible glyphs keep the text.
    fn letter_again(&self) -> bool {
        self.look.fill.is_some() && self.letter.as_ref().is_some_and(|letter| letter.again)
    }

    /// Its Type 3 art may show what is below it.
    fn see_through(&self) -> bool {
        self.letter.as_ref().is_some_and(|letter| letter.see_through)
    }

    /// It may show what is below it whatever its opacity and paint are: a blend mode or a soft mask is on
    /// where it is drawn, or [its art](Self::see_through) does.
    fn shows_below(&self) -> bool {
        self.blended || self.see_through()
    }

    /// Whether its art draws lines. The pen may be the one set where the glyph is shown, so one that looks
    /// the same otherwise may have drawn them another way.
    fn draws_lines(&self) -> bool {
        self.art().iter().any(|n| has_lines(n))
    }

    /// Whether it is the Type 3 glyph `key` `at` this place in this look and at this opacity, whose art is
    /// read, hides what is below it, and is the same each time.
    fn is_letter(&self, key: u128, at: &Placement, (look, opacity): (&Look, f32)) -> bool {
        let same_place = self.at.origin == at.origin && way(&self.at) == way(at);
        let same_look = self.opacity == opacity && *self.look == *look;
        self.letter.as_ref().is_some_and(|letter| letter.key == key)
            && same_place
            && same_look
            && !self.art().is_empty()
            && !self.see_through()
            && !self.draws_lines()
    }

    /// Whether it `replaces` one of its text object at the same place ([`GlyphText::replaces`]).
    fn set_replaces(&mut self, replaces: bool) {
        if let Some(outline) = &mut self.outline {
            outline.text.replaces = replaces;
        }
        if let Some(letter) = &mut self.letter {
            letter.text.replaces = replaces;
        }
    }

    /// The text-showing operator that shows it, and whether it strokes there, where its strokes and fills
    /// are drawn in passes of their own ([`new_with_strokes`]). `None` for a glyph of a Type 3 font and for
    /// a fill of an operator that doesn't stroke.
    fn pass(&self) -> Option<(usize, bool)> {
        let text = self.outline.as_ref()?.text;
        (self.strokes() || text.fill_stroke).then(|| (text.operator, self.strokes()))
    }

    /// Its exact origin.
    fn origin(&self) -> [u64; 2] {
        [self.at.origin.x.to_bits(), self.at.origin.y.to_bits()]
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

    /// It shows something and takes no room along its line, as the marks of a letter do.
    fn mark(&self) -> bool {
        self.top.is_none() && !self.over && self.advance.abs() <= self.at.size * 1e-3 && !self.blank()
    }

    /// Whether this [mark](Self::mark) is one of `letter`: near it, set the same way, and of a character that
    /// can be a part of it. That is a combining mark, or a letter of a script whose letters join where
    /// `letter` has no other kind of character: a font that draws the dots of its letters apart has the
    /// letter's character on either glyph, or on neither. A glyph that the file names U+0000 has no character.
    fn marks(&self, letter: &Self) -> bool {
        let (off, size) = (self.at.origin - letter.at.origin, letter.at.size);
        let combining = !self.own.is_empty() && self.own.chars().all(vectorcraft_text::is_mark);
        let part = |c: char| c == '\0' || vectorcraft_text::joins_letters(c) || vectorcraft_text::is_mark(c);
        let joining = |own: &str| own.chars().all(part);
        (combining || (joining(&self.own) && joining(&letter.own)))
            && same_opacity(self.opacity, letter.opacity)
            && self.at.dir.dot(letter.at.dir) > 1.0 - 1e-9
            && off.dot(letter.at.dir).abs() < size * 3.0
            && off.cross(letter.at.dir).abs() < size
    }

    /// Whether its fill and stroke are those of `other`.
    fn painted_as(&self, other: &Self) -> bool {
        (&self.look.fill, &self.look.stroke) == (&other.look.fill, &other.look.stroke)
    }

    /// The characters it draws: a blank one that takes up room draws a space, whatever it stands for.
    fn draws(&self, blank: bool) -> &str {
        match blank && !self.space() {
            true if self.top.is_some() || self.advance > 0.0 => " ",
            true => "",
            false => &self.own,
        }
    }

    /// It is painted and shows something other than a space.
    fn seen(&self) -> bool {
        // A Type 3 glyph with a recorded reach has its artwork available.
        self.paint().is_some() && !self.blank() && self.letter.as_ref().is_none_or(|letter| letter.reach.is_none() || !letter.art.is_empty())
    }

    /// How many characters of whitespace it draws if it shows nothing; `None` if it shows something.
    fn spaces(&self) -> Option<usize> {
        self.blank().then(|| self.draws(true).chars().count())
    }

    /// Its outline as drawn; `None` for a Type 3 glyph and one that shows nothing.
    fn drawn(&self) -> Option<GlyphRun> {
        let o = self.outline.as_ref()?;
        let drawn = self.paint().cloned().map(|paint| (paint, o.stroke.clone()));
        glyph_run(&o.glyph, o.m, drawn, self.opacity, o.ctm, o.overprint, GlyphText::default())
    }

    /// How it is drawn, without its outline, and a box round all it paints; `None` for a space of an
    /// outline font and one that shows nothing. A Type 3 glyph whose art isn't read may paint anywhere.
    fn drawing(&self) -> Option<(GlyphRun, Rect)> {
        if let Some(letter) = &self.letter {
            let (paint, overprint) = (self.paint()?.clone(), self.look.overprint_fill);
            let run =
                GlyphRun { path: BezPath::new(), paint, opacity: self.opacity, stroke: None, ctm: Affine::IDENTITY, overprint, text: letter.text };
            let anywhere = Rect::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY);
            return Some((run, letter.reach.unwrap_or(anywhere)));
        }
        let text = self.outline.as_ref().filter(|_| !self.space())?.text;
        let run = self.drawn()?;
        let reach = run.reach();
        Some((GlyphRun { path: BezPath::new(), text, ..run }, reach))
    }

    /// It as [`ActualText::again`] tells; `None` when it adds nothing, as a Type 3 glyph over others
    /// without art does.
    fn drawn_again(self, again: Again) -> Option<Self> {
        let over = again == Again::Over;
        let bare = self.letter.is_some() && self.art().is_empty();
        (again != Again::Repeats && !(over && bare)).then(|| Self { over, ..self })
    }

    /// Does it stroke as `other` does?
    fn strokes_like(&self, other: &Self) -> bool {
        self.strokes_as(&other.look, other.opacity)
    }

    /// Does it stroke as a glyph in this `look` at this `opacity` does?
    fn strokes_as(&self, look: &Arc<Look>, opacity: f32) -> bool {
        let (a, b) = (&self.look, look);
        same_opacity(self.opacity, opacity) && (Arc::ptr_eq(a, b) || (a.stroke == b.stroke && a.overprint_stroke == b.overprint_stroke))
    }

    /// Add it to `line`, if it continues the line.
    fn push(&self, line: &mut TextLine, content: TextContent<'_>) -> bool {
        if self.of_letter && matches!(content, TextContent::Pen) && line.push_mark(&self.look, self.at, self.opacity) {
            return true;
        }
        match self.top {
            Some(top) => line.push_upright_content(&self.look, self.at, self.opacity, top, content),
            None => line.push_content(&self.look, self.at, self.opacity, self.advance, content),
        }
    }
}

/// How many bytes the names and paints of `look` keep, which the file may make very long.
fn look_bytes(look: &Look) -> usize {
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
    look.family.len() + look.style.len() + name(&look.version) + paint(look.fill.as_ref()) + paint(look.stroke.as_ref().map(|s| &s.paint))
}

/// Whether the Type 3 glyph `later` adds nothing over `earlier`, the one drawn last at its place
/// ([`ActualText::again`]).
fn repeats_letter(earlier: &SpanGlyph, later: &SpanGlyph) -> bool {
    let drawn = earlier.drawing().zip(later.drawing());
    !later.draws_lines() && drawn.is_some_and(|((a, _), (b, _))| adds_nothing(&a, &b, later.shows_below()))
}

/// Whether `a` and `b` share some area.
fn overlap(a: &Rect, b: &Rect) -> bool {
    a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1
}

/// Whether `n` or art in it has a stroke, or is the outline of a line, also of one round glyphs.
fn has_lines(n: &Node) -> bool {
    n.name.as_deref() == Some(LINE_OUTLINE)
        || crate::is_glyph_line_outlines(n)
        || n.appearance.items.iter().any(|item| matches!(item, AppearanceItem::Stroke(_)))
        || n.children().is_some_and(|children| children.iter().any(|child| has_lines(child)))
}

/// Does `later`, drawn over `earlier` at the same place, look as it does alone? It is drawn alike, and
/// hides what is below it (`blended`: a blend mode, soft mask, or see-through glyph art) or replaces
/// the earlier one in their text object, where text knockout is on (ISO 32000-1, 9.3.8).
fn adds_nothing(earlier: &GlyphRun, later: &GlyphRun, blended: bool) -> bool {
    let hides = !blended && later.opacity >= 0.999 && matches!(later.paint, Paint::Solid { .. });
    let replaces = later.text.object.is_some() && later.text.object == earlier.text.object;
    (hides || replaces) && earlier.draws_as(later)
}

/// Whether the `glyphs` stand for the characters of `text` in order, including whitespace if requested.
/// One drawn again just at its place, or stroked there, counts once.
fn stand_for<'a>(text: &str, glyphs: impl Iterator<Item = &'a SpanGlyph>, whitespace: bool) -> bool {
    let mut places = HashSet::new();
    let shown = |c: &char| whitespace || !c.is_whitespace();
    glyphs.filter(|g| places.insert(g.place())).flat_map(|g| g.own.chars()).filter(shown).eq(text.chars().filter(shown))
}

/// Give each of the `parts` of the replacement that went to an invisible glyph of `waiting` to the first
/// one after it that is [seen](SpanGlyph::seen) and has no part, if there is one before the next part: the
/// type of that part draws the glyph. A stroke over a glyph filled before it is on the type of that one.
fn give_to_seen(parts: &mut [(usize, Range<usize>)], waiting: &[SpanGlyph]) {
    if waiting.iter().all(|g| g.paint().is_some()) {
        return;
    }
    let mut parts = parts.iter_mut().peekable();
    let mut unseen: Option<&mut (usize, Range<usize>)> = None;
    let mut filled = HashSet::new();
    for (i, g) in waiting.iter().enumerate() {
        if let Some(part) = parts.next_if(|part| part.0 == i) {
            unseen = g.paint().is_none().then_some(part);
        } else if !g.over
            && g.seen()
            && !(g.strokes() && filled.contains(&g.place()))
            && let Some(part) = unseen.take()
        {
            part.0 = i;
        }
        if g.look.fill.is_some() {
            filled.insert(g.place());
        }
    }
}

/// For each of the glyphs `waiting`, the index of the last one that repeats it: of those after it at the
/// same place, one after another, where each [`adds_nothing`] over the one before. Its own index where
/// none does, and none repeats one of another [stretch](SpanGlyph::stretch). It keeps the glyphs and not
/// their [`GlyphRun`]s, each of which has a paint of its own: the glyphs may share one long gradient.
fn last_repeats(waiting: &[SpanGlyph]) -> Vec<usize> {
    let mut until: Vec<usize> = (0..waiting.len()).collect();
    let mut next: HashMap<_, (usize, &SpanGlyph)> = HashMap::new();
    for (i, g) in waiting.iter().enumerate().rev() {
        let Some((run, _)) = g.drawing() else { continue };
        // Another paint is told without drawing the later one again.
        let alike = next.get(&(g.place(), g.strokes())).filter(|(_, later)| later.stretch == g.stretch && later.paint() == g.paint());
        let repeats = |later: &SpanGlyph| {
            let adds_none = later.drawing().is_some_and(|(over, _)| adds_nothing(&run, &over, later.shows_below()));
            adds_none && !later.draws_lines()
        };
        let last = match alike {
            Some((last, later)) if repeats(later) => *last,
            _ => i,
        };
        if let Some(until) = until.get_mut(i) {
            *until = last;
        }
        next.insert((g.place(), g.strokes()), (last, g));
    }
    until
}

/// Of the glyphs of a span only those that `kept` tells are left: each of the `changes` among them then
/// counts the ones left before it.
fn count_left(changes: &mut [(usize, Change)], kept: impl Iterator<Item = bool>) {
    let mut left = 0;
    let mut changes = changes.iter_mut().peekable();
    for (i, kept) in kept.enumerate() {
        while let Some((before, _)) = changes.next_if(|(before, _)| *before <= i) {
            *before = left;
        }
        left += usize::from(kept);
    }
    for (before, _) in changes {
        *before = left;
    }
}

/// Puts the letter that the first marks of a span belong to ([`SpanGlyph::mark`]) before them, with the
/// strokes over it, where none of the `changes` is among them. Right-to-left text is drawn from its end,
/// each mark before its letter. The first glyph with ink places the text, so skip leading blanks
/// and put the letter's baseline first.
fn letter_before_marks(waiting: &mut [SpanGlyph], changes: &[(usize, Change)]) {
    let first = waiting.iter().take_while(|g| g.blank()).count();
    let Some(waiting) = waiting.get_mut(first..) else { return };
    let marks = waiting.iter().take_while(|g| g.mark()).count();
    let Some(letter) = waiting.get(marks).filter(|g| marks > 0 && g.top.is_none() && !g.over && !g.blank()) else { return };
    let place = letter.place();
    let end = marks + waiting.iter().skip(marks).take_while(|g| g.place() == place).count();
    if changes.iter().any(|(before, _)| (first + 1..first + end).contains(before)) {
        return;
    }
    // Glyphs in one paint look the same in any order, as do those clear of each other.
    let clear = |mark: &SpanGlyph| {
        let mut letter = waiting.iter().take(end).skip(marks);
        letter.all(|g| g.painted_as(mark) || !g.drawing().zip(mark.drawing()).is_some_and(|((_, a), (_, b))| a.overlaps(b)))
    };
    if !waiting.iter().take(marks).all(|mark| mark.marks(letter) && clear(mark)) {
        return;
    }
    if let Some(first) = waiting.get_mut(..end) {
        first.rotate_left(marks);
    }
}

/// Notes which of the glyphs `waiting` are marks of a letter before them, painted as it is and under the
/// same stroke, if any, with no change between that can end the line.
fn note_marks(waiting: &mut [SpanGlyph]) {
    if !waiting.iter().any(SpanGlyph::mark) {
        return;
    }
    let strokes = strokes_over(waiting);
    let mut letter: Option<usize> = None;
    for i in 0..waiting.len() {
        let Some(g) = waiting.get(i) else { return };
        if !g.mark() {
            if !g.blank() {
                letter = Some(i);
            }
            continue;
        }
        let stroke = |at: usize| strokes.get(at).copied().flatten().and_then(|over| waiting.get(over));
        let of_letter = letter
            .and_then(|at| Some((waiting.get(at)?, stroke(at))))
            .is_some_and(|(letter, over)| g.stretch == letter.stretch && g.marks(letter) && g.painted_as(letter) && stroked_alike(over, stroke(i)));
        if let Some(g) = waiting.get_mut(i) {
            g.of_letter = of_letter;
        }
    }
}

/// What [`new_with_strokes`] needs of a glyph.
struct Shown<P> {
    /// [`SpanGlyph::pass`].
    pass: Option<(usize, bool)>,
    /// It is over others at the same place ([`Again::Over`]).
    over: bool,
    /// It takes a part of the replacement.
    part: bool,
    /// Where it is drawn: a stroke has the place of the fill it goes over.
    place: P,
}

/// Which stretch of a fill pass each of its glyphs `fills` is in, where a stretch can come in with its
/// strokes before the next one starts: the new glyphs up to one over others at the same place, or those
/// over others up to a new glyph. New glyphs of which the first takes no part of the replacement stay in
/// the stretch before them: the text of an earlier line draws that one.
fn stroked_stretches<P>(fills: &[Shown<P>]) -> Vec<usize> {
    let runs: Vec<&[Shown<P>]> = fills.chunk_by(|a, b| a.over == b.over).collect();
    let starts_text = |run: Option<&&[Shown<P>]>| run.and_then(|run| run.first()).is_none_or(|g| g.part);
    let mut stretches = Vec::with_capacity(fills.len());
    let mut stretch = 0;
    for (i, run) in runs.iter().enumerate() {
        let over = run.first().is_some_and(|g| g.over);
        if i > 0 && starts_text(runs.get(if over { i + 1 } else { i })) {
            stretch += 1;
        }
        stretches.resize(stretches.len() + run.len(), stretch);
    }
    stretches
}

/// The glyphs `drawn` where each text-showing operator that fills and strokes has the strokes of a
/// [stretch](stroked_stretches) of its glyphs right after their fills. The file fills and strokes them one
/// at a time (ISO 32000-1, 9.3.6), so a later letter covers the stroke of an earlier one, and the reader
/// gives all the fills first. A stroke over none of the operator's fills goes last among those of the
/// stretch it is drawn in.
fn strokes_by_stretch<T, P: Eq + Hash>(drawn: Vec<T>, tell: impl Fn(&T) -> Shown<P>) -> Vec<T> {
    let shown: Vec<Shown<P>> = drawn.iter().map(tell).collect();
    // Where each glyph goes: its operator, its stretch there, after the fills, and after the other strokes.
    let mut places: Vec<(usize, usize, bool, bool)> = Vec::with_capacity(drawn.len());
    let mut passes = shown.chunk_by(|a, b| a.pass == b.pass).peekable();
    let mut operator = 0;
    while let Some(fills) = passes.next() {
        operator += 1;
        let filled = fills.first().and_then(|g| g.pass).filter(|(_, strokes)| !strokes);
        let strokes = filled.and_then(|(shows, _)| passes.next_if(|pass| pass.first().is_some_and(|g| g.pass == Some((shows, true)))));
        let Some(strokes) = strokes else {
            places.resize(places.len() + fills.len(), (operator, 0, false, false));
            continue;
        };
        let mut filled_in: HashMap<(bool, &P), VecDeque<usize>> = HashMap::new();
        for (g, stretch) in fills.iter().zip(stroked_stretches(fills)) {
            places.push((operator, stretch, false, false));
            filled_in.entry((g.over, &g.place)).or_default().push_back(stretch);
        }
        let mut open = 0;
        for g in strokes {
            let own = filled_in.get_mut(&(g.over, &g.place)).and_then(VecDeque::pop_front);
            open = own.unwrap_or(open);
            places.push((operator, open, true, own.is_none()));
        }
    }
    let mut ordered: Vec<_> = places.into_iter().zip(drawn).collect();
    ordered.sort_by_key(|(place, _)| *place);
    ordered.into_iter().map(|(_, g)| g).collect()
}

/// The glyphs `drawn` with the new ones of each text-showing operator that have text right before their
/// strokes, in the order the file has them where the lines allow it ([`strokes_by_stretch`]).
///
/// Within a stretch, the fills over others at the same place go before the first new glyph that takes
/// a part of the replacement: a new glyph without one stays on the line before it, whose text draws it.
/// The strokes of the new glyphs filled after all those over others go first, then those
/// of the other new glyphs, and then those over others. The glyphs of a pass have one paint, opacity and
/// line, so they look the same in either order.
fn new_with_strokes<T, P: Eq + Hash>(drawn: Vec<T>, tell: impl Fn(&T) -> Shown<P>) -> Vec<T> {
    let drawn = strokes_by_stretch(drawn, &tell);
    let mut placed = Vec::with_capacity(drawn.len());
    // The glyphs of the open pass that go after the others: strokes of new glyphs on lines that ended, and
    // after them the glyphs that go last.
    let (mut ended, mut last) = (vec![], vec![]);
    // The places of the new glyphs filled after those over others: before the first one with a part, and
    // from it on.
    let (mut near, mut parted) = (HashSet::new(), HashSet::new());
    let (mut open, mut overs) = (None, false);
    for g in drawn {
        let Shown { pass, over, part, place } = tell(&g);
        if pass != open {
            placed.append(&mut ended);
            placed.append(&mut last);
            let strokes_fills = matches!((open, pass), (Some((filled, false)), Some((stroked, true))) if filled == stroked);
            if !strokes_fills {
                (near, parted, overs) = (HashSet::new(), HashSet::new(), false);
            }
            open = pass;
        }
        match pass {
            Some((_, false)) if over => {
                (near, overs) = (HashSet::new(), true);
                placed.push(g);
            }
            Some((_, false)) if part || !last.is_empty() => {
                parted.insert(place);
                last.push(g);
            }
            Some((_, false)) => {
                near.insert(place);
                placed.push(g);
            }
            Some((_, true)) if over => last.push(g),
            Some((_, true)) if overs && !near.contains(&place) && !parted.contains(&place) => ended.push(g),
            _ => placed.push(g),
        }
    }
    placed.append(&mut ended);
    placed.append(&mut last);
    placed
}

/// Which of the glyphs `waiting` strokes each of them, as the strokes are matched once they are placed
/// ([`Builder::settle_strokes`]): those drawn one after another go over the last glyphs filled before
/// them at the same places, in order. None goes over a glyph of another [stretch](SpanGlyph::stretch).
/// The work is in proportion to the number of glyphs.
fn strokes_over(waiting: &[SpanGlyph]) -> Vec<Option<usize>> {
    let mut over = vec![None; waiting.len()];
    let mut filled: HashMap<_, Vec<usize>> = HashMap::new();
    let mut stretch = 0;
    let mut glyphs = waiting.iter().enumerate().peekable();
    while let Some(&(_, first)) = glyphs.peek() {
        if std::mem::replace(&mut stretch, first.stretch) != first.stretch {
            filled.clear();
        }
        let stroking = first.strokes();
        let mut pass: HashMap<_, Vec<usize>> = HashMap::new();
        while let Some((i, g)) = glyphs.next_if(|(_, g)| g.stretch == stretch && g.strokes() == stroking) {
            if g.over {
                continue;
            }
            if stroking {
                pass.entry(g.place()).or_default().push(i);
            } else if g.look.fill.is_some() {
                filled.entry(g.place()).or_default().push(i);
            }
        }
        for (place, strokes) in pass {
            let fills = filled.remove(&place).unwrap_or_default();
            let last = fills.len().saturating_sub(strokes.len());
            for (fill, stroke) in fills.into_iter().skip(last).zip(strokes) {
                if let Some(over) = over.get_mut(fill) {
                    *over = Some(stroke);
                }
            }
        }
    }
    over
}

/// Whether two glyphs are under like strokes, those of the glyphs `a` and `b`, or both under none.
fn stroked_alike(a: Option<&SpanGlyph>, b: Option<&SpanGlyph>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.strokes_like(b),
        (a, b) => a.is_none() && b.is_none(),
    }
}

/// The stroke over the glyphs of a span in one style.
#[derive(Default)]
struct Stroked<'a> {
    /// The glyph that strokes them, or none does; `None` before the first glyph.
    stroke: Option<Option<&'a SpanGlyph>>,
    /// One of them shows something.
    shown: bool,
}

impl<'a> Stroked<'a> {
    /// Where a glyph is next to the one before it, which `start` tells without the `stroke` over it:
    /// one that `shows` something under another stroke starts another style.
    fn start(&mut self, start: Start, shows: bool, stroke: Option<&'a SpanGlyph>) -> Start {
        let unlike = self.stroke.is_some_and(|before| !stroked_alike(before, stroke));
        let start = if start == Start::No && unlike && shows { Start::Along } else { start };
        if start != Start::No {
            self.shown = false;
        }
        // The spaces drawn first have a stroke too, though they don't show it.
        if !self.shown {
            self.stroke = Some(stroke);
            self.shown = shows;
        }
        start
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
        let text = GlyphText { spanned: true, ..self.glyph_text() };
        let outline = SpanOutline { glyph: o.clone(), m, stroke, ctm, overprint, text, width, vx };
        let glyph = Some(o.glyph_id().to_u32());
        let (look, outline) = (Arc::new(look), Some(Box::new(outline)));
        let (stretch, blended, over, of_letter) = (0, false, false, false);
        let (placement, letter) = (None, None);
        self.span_glyph(SpanGlyph {
            stretch,
            blended,
            font,
            glyph,
            at,
            placement,
            look,
            opacity,
            advance,
            top,
            own,
            outline,
            letter,
            over,
            of_letter,
        });
    }

    /// A glyph of a Type 3 font in a span with replacement text.
    pub(super) fn actual_type3_glyph(&mut self, font: u128, at: Placement, look: Look, opacity: f32, advance: f64, letter: ActualLetter) {
        // Glyphs of a Type 3 font kept as art before the span are below its type.
        self.flush_type3();
        let ActualLetter { own, key, art, reach, over, see_through, again, objects } = letter;
        let text = GlyphText { spanned: true, ..self.glyph_text() };
        let letter = Some(Box::new(SpanLetter { key, art, reach, over, see_through, again, objects, text }));
        let (glyph, placement, top, outline, look) = (None, None, None, None, Arc::new(look));
        let (stretch, blended, over, of_letter) = (0, false, false, false);
        self.span_glyph(SpanGlyph {
            stretch,
            blended,
            font,
            glyph,
            at,
            placement,
            look,
            opacity,
            advance,
            top,
            own,
            outline,
            letter,
            over,
            of_letter,
        });
    }

    /// Read the art of `letter`, which Type 3 glyph `t3` draws in `paint` at `at`, if the span may need it
    /// ([`ActualText::draws_letter_again`]). `transforms`: those of the page and of the glyph. `drawn`: its look
    /// and opacity. `false`: it hides just the same one drawn right before it, so it adds nothing.
    pub(super) fn read_letter_again<'a>(
        &mut self,
        letter: &mut ActualLetter,
        t3: &craft::pdf::interpret::font::Type3Glyph<'a>,
        at: &Placement,
        transforms: [Affine; 2],
        paint: &craft::pdf::interpret::Paint<'a>,
        drawn: (&Look, f32),
    ) -> bool {
        let Some(again) = self.actual.draws_letter_again(letter.key, at) else { return true };
        letter.again = again;
        let hides = !self.composites(drawn.1) && matches!(drawn.0.fill, Some(Paint::Solid { .. }));
        // One before a change that can end the line may show another way.
        let waiting = &self.actual.waiting;
        let last = waiting.glyphs.last().filter(|last| last.stretch == waiting.stretch);
        if hides && last.is_some_and(|last| last.is_letter(letter.key, at, drawn)) {
            return false;
        }
        // Reading the art draws nothing over the glyphs of the span.
        let (pass, objects_left, apart) = (self.actual.pass, self.objects_left, self.objects_apart);
        letter.art = self.type3_art(t3, transforms, paint).unwrap_or_default();
        letter.see_through = !self.opaque_art(&letter.art);
        self.actual.pass = pass;
        // The cells of patterns read for it stay counted, whether it is placed or not.
        let cells = self.objects_apart.saturating_sub(apart);
        letter.objects = objects_left.saturating_sub(self.objects_left).saturating_sub(cells);
        // The frame open now can end before the letter is placed.
        self.objects_apart = self.objects_apart.saturating_add(letter.objects);
        let reach = letter.art.iter().filter_map(|n| self.reach(n)).reduce(|a, b| a.union(b));
        letter.reach = Some(reach.unwrap_or(Rect::ZERO));
        true
    }

    /// Glyph `g` as [`ActualText::again`] tells, if it adds something. The objects of art that isn't
    /// placed are free again.
    fn span_glyph_again(&mut self, g: SpanGlyph, again: Again) -> Option<SpanGlyph> {
        let objects = g.letter.as_ref().map_or(0, |letter| letter.objects);
        let g = g.drawn_again(again);
        if !g.as_ref().is_some_and(|g| g.over) {
            self.give_back(objects);
            self.objects_apart = self.objects_apart.saturating_sub(objects);
        }
        g
    }

    /// Glyph `g` waits for the end of its span or of the glyphs drawn one after another in it: a glyph
    /// may only repeat the ones before it with those that come after it.
    fn span_glyph(&mut self, mut g: SpanGlyph) {
        g.placement = self.actual.placement(&g);
        g.blended = self.composites(1.0);
        let waiting = &self.actual.waiting;
        let mut bytes = waiting.bytes_with(&g.own, &g.look);
        if let Some(last) = waiting.glyphs.last().filter(|last| last.look == g.look) {
            g.look = last.look.clone();
        }
        if waiting.glyphs.len() >= MAX_SPAN_GLYPHS || bytes > MAX_SPAN_BYTES {
            self.place_full_span();
            bytes = g.own.len().saturating_add(look_bytes(&g.look));
        }
        self.actual.waiting_unseen |= self.actual.gathering && g.paint().is_none();
        let shows = !g.letter_again() && (!g.blank() || self.keeps_space_ink(&g));
        let waiting = &mut self.actual.waiting;
        g.stretch = waiting.stretch;
        waiting.bytes = bytes;
        waiting.stroked |= g.look.stroke.is_some();
        if shows {
            waiting.shown = waiting.glyphs.len().saturating_add(1);
        }
        waiting.glyphs.push(g);
    }

    /// Whether `g` is a space that paints ink in a font kept with the document: it comes in as an outline where
    /// it has no text. One in another font leaves nothing in the art there, but for a space of a Type 3 font
    /// drawn again ([`ActualText::note_letters_again`]).
    fn keeps_space_ink(&self, g: &SpanGlyph) -> bool {
        let Some(o) = g.outline.as_deref().filter(|_| g.space() && g.paint().is_some()) else { return false };
        if o.glyph.outline().elements().is_empty() {
            return false;
        }
        self.file_fonts.get(&g.font).map_or_else(|| self.keeps_file_font(g.font, &o.glyph, &g.look), Option::is_some)
    }

    /// The open span holds too much to wait on: [place](Self::place_span) its glyphs so far. They take all
    /// of its replacement ([`ActualText::cut`]).
    fn place_full_span(&mut self) {
        self.actual.cut |= self.actual.gathering;
        self.place_span();
    }

    /// Returns whether to read the ink of the next Type 3 glyph, which stands for `own` in `look`. A stroke may
    /// be under it, or the open span has placed its replacement text ([`ActualText::cut`]) or can't wait on
    /// this glyph too ([`MAX_SPAN_GLYPHS`], [`MAX_SPAN_BYTES`]).
    pub(super) fn reads_type3_ink(&self, own: &str, look: &Look) -> bool {
        self.actual.cut
            || self.actual.waiting.glyphs.len() >= MAX_SPAN_GLYPHS
            || self.actual.waiting.bytes_with(own, look) > MAX_SPAN_BYTES
            || self.actual.waiting.stroked
            || !self.held.is_empty()
            || self.text.as_ref().is_some_and(TextLine::has_strokes_over)
    }

    /// Does `change` wait with the glyphs of the open span drawn before it? Not when none waits, nor when
    /// they would keep too much with it: they are placed then ([`Self::place_span`]). The caller makes a
    /// change that doesn't wait. It keeps `path` bytes of a clip path; the art of a soft mask is kept for
    /// the whole import anyway ([`Self::soft_mask`]).
    pub(super) fn waits(&mut self, path: usize, change: impl FnOnce() -> Change) -> bool {
        if self.actual.waiting.glyphs.is_empty() {
            return false;
        }
        let bytes = self.actual.waiting.bytes.saturating_add(std::mem::size_of::<(usize, Change)>()).saturating_add(path);
        if bytes > MAX_SPAN_BYTES {
            self.place_full_span();
            return false;
        }
        let change = change();
        let ends_line = self.note_change(&change);
        // A blend change leaves masked type waiting to be added to the art.
        let emits = ends_line && (!matches!(change, Change::Blend(_)) || self.next_mask().is_none());
        let waiting = &mut self.actual.waiting;
        waiting.stretch += usize::from(ends_line);
        if emits {
            waiting.emitted = waiting.glyphs.len();
        }
        waiting.changes.push((waiting.glyphs.len(), change));
        waiting.bytes = bytes;
        true
    }

    /// Note what `change`, which waits, does to the state of what is drawn next, as making it does
    /// ([`Self::change`]). Can it end the open line of type?
    fn note_change(&mut self, change: &Change) -> bool {
        let objects = self.frame_len();
        let waiting = &mut self.actual.waiting;
        let groups = waiting.groups.get_or_insert_with(|| self.open_groups.clone());
        // How many clips are open that begin before the changes.
        let before = self.clips.len().saturating_sub(waiting.ended);
        match change {
            Change::Blend(blend) => waiting.blend = Some(*blend),
            Change::Mask(mask) => waiting.mask = Some(mask.clone()),
            Change::Clip { clip, to_box } => {
                // The box of a group drawn without a layer, which has a frame of its own.
                let layerless = groups.begins_layerless();
                if layerless {
                    groups.layerless.push(before + waiting.clips.len());
                    groups.push();
                    waiting.blend = Some(BlendMode::Normal);
                }
                // A matching clip ends the line even at a page box if the art holds the same objects.
                // It forms a pair only when all glyphs drawn so far are already in the art.
                let rule = fill_rule(clip.fill);
                let glyphs = waiting.glyphs.len();
                let last_clip = waiting.last_clip.and_then(|(last, emitted)| waiting.changes.get(last).map(|change| (change, emitted)));
                let (matches_outer, repeats) = match last_clip {
                    Some(((_, Change::Clip { clip: outer, .. }), emitted)) => {
                        let matches =
                            waiting.emitted == emitted && fill_rule(outer.fill) == rule && outer.path == clip.path && has_open_subpath(&clip.path);
                        (matches, matches && waiting.emitted == glyphs)
                    }
                    // An outer clip that opens outside the queue precedes at least one waiting glyph.
                    _ => (waiting.empty_pair.is_none() && waiting.emitted == 0 && self.clip_pair.is_outer(&clip.path, rule, objects), false),
                };
                let has_frame = layerless || !*to_box;
                let ends_line = has_frame || matches_outer;
                let emitted = if has_frame { glyphs } else { waiting.emitted };
                waiting.last_clip = (!repeats).then_some((waiting.changes.len(), emitted));
                waiting.empty_pair = Some(false);
                waiting.clips.push((*to_box && !repeats, repeats.then_some(glyphs)));
                return ends_line;
            }
            Change::EndClip => {
                let (idle, inner) = waiting.clips.pop().unwrap_or_else(|| {
                    waiting.ended += 1;
                    (before.checked_sub(1).and_then(|last| self.clips.get(last)).is_some_and(|(_, to_box)| *to_box), None)
                });
                let open = self.clips.len().saturating_sub(waiting.ended) + waiting.clips.len();
                let layerless = groups.layerless.last() == Some(&open);
                if layerless {
                    groups.layerless.pop();
                    groups.pop();
                }
                // The outer clip of a pair ends the line if the inner clip is empty.
                // A clip from before the queue is empty if its frame holds nothing, no line of
                // type is open, and none of the waiting glyphs show anything.
                let empty_repeated_frame = !idle
                    && waiting.empty_pair.is_none()
                    && self.text.is_none()
                    && self.stack.last().is_some_and(|frame| matches!(frame.kind, FrameKind::Repeated(_)) && frame.children.is_empty());
                // How many glyphs are drawn before the clip, when it is empty if those in it show nothing.
                let before = inner.or(empty_repeated_frame.then_some(0));
                if before.is_some() {
                    self.actual.note_letters_again();
                }
                let waiting = &mut self.actual.waiting;
                let empty = before.is_some_and(|before| waiting.shown <= before);
                let after_empty = waiting.empty_pair.replace(empty).unwrap_or_else(|| self.clip_pair.ended_empty());
                waiting.last_clip = None;
                return layerless || !idle || after_empty;
            }
            Change::Group { .. } => {
                groups.push();
                // The group has the blend mode, not the objects in it.
                waiting.blend = Some(BlendMode::Normal);
            }
            Change::EndGroup => groups.pop(),
            Change::Ask => {
                groups.ask();
                return false;
            }
            Change::Knockout => {
                groups.set_knockout();
                return false;
            }
            Change::Isolated => return false,
            Change::AlphaIsShape(alpha_is_shape) => {
                waiting.alpha_is_shape = Some(*alpha_is_shape);
                return groups.in_knockout();
            }
        }
        true
    }

    /// The blend mode of what is drawn next, after the changes that wait ([`Self::waits`]).
    pub(super) fn next_blend(&self) -> BlendMode {
        self.actual.waiting.blend.unwrap_or(self.blend)
    }

    /// The soft mask of what is drawn next, after the changes that wait ([`Self::waits`]).
    pub(super) fn next_mask(&self) -> Option<&Arc<MaskSpec>> {
        self.actual.waiting.mask.as_ref().unwrap_or(&self.mask).as_ref()
    }

    /// Whether what is drawn next has its alpha in its shape ([`Self::alpha_is_shape`]), after the changes that
    /// wait ([`Self::waits`]).
    pub(super) fn next_alpha_is_shape(&self) -> bool {
        self.actual.waiting.alpha_is_shape.unwrap_or(self.alpha_is_shape)
    }

    /// The groups that what is drawn next goes in, after the changes that wait ([`Self::waits`]).
    pub(super) fn next_groups(&self) -> &OpenGroups {
        self.actual.waiting.groups.as_ref().unwrap_or(&self.open_groups)
    }

    /// Place the glyphs of the open span that wait, and make the changes among them ([`Change`]), in the
    /// order the file has them: the span ends, something else is drawn within it, or it holds too much
    /// ([`Self::span_glyph`], [`Self::waits`]). The first ones placed take the replacement
    /// ([`Self::start_span`]), and those after them have no text.
    pub(super) fn place_span(&mut self) {
        if self.actual.waiting.glyphs.is_empty() {
            return;
        }
        let Waiting { glyphs: waiting, mut changes, .. } = std::mem::take(&mut self.actual.waiting);
        let starts = std::mem::take(&mut self.actual.gathering);
        let waiting = if starts { self.text_for_seen(waiting, &mut changes) } else { waiting };
        let mut waiting = self.waiting_drawn(waiting, &mut changes);
        if starts {
            letter_before_marks(&mut waiting, &changes);
        }
        note_marks(&mut waiting);
        let mut parts = if starts { self.start_span(&waiting) } else { vec![] }.into_iter().peekable();
        let mut parted: VecDeque<(SpanGlyph, Option<Range<usize>>)> = VecDeque::with_capacity(waiting.len());
        for (i, g) in waiting.into_iter().enumerate() {
            parted.push_back((g, parts.next_if(|(glyph, _)| *glyph == i).map(|(_, part)| part)));
        }
        let shown = |(g, part): &(SpanGlyph, Option<Range<usize>>)| Shown { pass: g.pass(), over: g.over, part: part.is_some(), place: g.place() };
        let mut changes = changes.into_iter().peekable();
        let (mut placed, mut stretch) = (0, 0);
        while let Some((first, _)) = parted.front() {
            let next_stretch = first.stretch;
            while let Some((_, change)) = changes.next_if(|(before, _)| *before <= placed) {
                self.change(change);
            }
            // A change that can end the line does end it.
            let ends = std::mem::replace(&mut stretch, next_stretch) != next_stretch;
            if ends {
                self.flush_text();
            }
            if ends || placed == 0 {
                self.actual.outline_uneven_strokes(parted.iter().map(|(g, _)| g).take_while(|g| g.stretch == stretch));
            }
            // The glyphs up to the next change: none moves past it.
            let run = changes.peek().map_or(parted.len(), |(before, _)| before.saturating_sub(placed).min(parted.len()));
            let run: Vec<_> = parted.drain(..run).collect();
            placed += run.len();
            for (g, part) in new_with_strokes(run, shown) {
                if part.is_some() {
                    self.actual.pending = part;
                }
                self.place_span_glyph(g);
            }
        }
        // What ended the span is over the art of its glyphs, whether it ends such art or not.
        self.flush_type3();
        for (_, change) in changes {
            self.change(change);
        }
    }

    /// Visible glyphs take the replacement when they can draw it all. In a kept font, invisible glyphs
    /// otherwise keep it and the visible glyphs, before or after them, come in as outlines or art when all
    /// Type 3 art is read.
    /// In other cases, visible glyphs displace invisible glyphs at the same origin. The `changes` among the
    /// glyphs then count those left ([`count_left`]).
    fn text_for_seen(&mut self, mut waiting: Vec<SpanGlyph>, changes: &mut [(usize, Change)]) -> Vec<SpanGlyph> {
        if waiting.iter().all(|g| g.paint().is_some()) {
            return waiting;
        }
        let seen: HashSet<[u64; 2]> = waiting.iter().filter(|g| g.seen()).map(SpanGlyph::origin).collect();
        if seen.is_empty() {
            return waiting;
        }
        let (kept, unfit, inked_space) = self.kept_glyphs_fit(&waiting);
        let keep_invisible = kept
            && waiting.iter().any(|g| g.paint().is_none() && !g.blank())
            && !waiting.iter().any(|g| g.seen() && g.letter.as_ref().is_some_and(|letter| letter.reach.is_none()));
        // An inked space makes the match include every painted glyph, including ordinary spaces.
        let marks = waiting.iter().filter(|g| if inked_space { g.paint().is_some() } else { g.seen() });
        let takes_text = !unfit && stand_for(&self.actual.replacement, marks, inked_space);
        if keep_invisible && !takes_text {
            self.actual.unseen = true;
            self.actual.unseen_keeps = true;
            return waiting;
        }
        let kept = |g: &SpanGlyph| g.paint().is_some() || !(takes_text || seen.contains(&g.origin()));
        count_left(changes, waiting.iter().map(kept));
        waiting.retain(kept);
        waiting
    }

    /// Whether a kept font paints ink, whether the visible glyphs are unfit to take the replacement,
    /// and whether a kept space paints ink. Painted blanks also claim their characters. A mix of seen
    /// glyphs from kept and other fonts is unfit because only the kept font's glyphs count on its line.
    fn kept_glyphs_fit(&self, waiting: &[SpanGlyph]) -> (bool, bool, bool) {
        let mut kept = false;
        let mut seen_kept = false;
        let mut seen_other = false;
        let mut inked_space = false;
        let mut unfit = false;
        let mut fonts = HashMap::new();
        let mut new = NewGlyphs::default();
        for g in waiting {
            if g.paint().is_none() {
                continue;
            }
            let Some(o) = g.outline.as_deref() else {
                seen_other |= g.seen();
                continue;
            };
            let (keep, font) = *fonts.entry(g.font).or_insert_with(|| match self.file_fonts.get(&g.font) {
                Some(program) => (program.is_some(), program.map(|p| p.font)),
                None => (self.keeps_file_font(g.font, &o.glyph, &g.look), self.file_glyphs.font_index(&g.look.family, &g.look.style)),
            });
            if !keep {
                seen_other |= g.seen();
                continue;
            }
            let outline = o.glyph.outline();
            let inked = !outline.elements().is_empty();
            let space = g.space();
            kept |= inked;
            inked_space |= inked && space;
            seen_kept |= inked && !space;
            if unfit {
                // Only whether a glyph after an unfit one has ink counts.
                if kept {
                    break;
                }
                continue;
            }
            let mut chars = g.own.chars();
            let (Some(ch), None) = (chars.next(), chars.next()) else {
                unfit = inked;
                continue;
            };
            let glyph = FileGlyph { ch, outline, advance: o.file_advance() };
            unfit = !self.file_glyphs.fits_with(font, (&g.look.family, &g.look.style), glyph, &mut new);
        }
        (kept, unfit || (seen_kept && seen_other), inked_space)
    }

    /// The open span starts with the glyphs `waiting`: which of them take a part of its replacement, each
    /// the first glyph of the line and style the part goes to ([`divide`]), or the first visible one after
    /// it where that one is invisible ([`give_to_seen`]). The span starts a line where
    /// the open one has a stroke of an earlier span that would be over it ([`Self::under_strokes`]).
    fn start_span(&mut self, waiting: &[SpanGlyph]) -> Vec<(usize, Range<usize>)> {
        // The changes that end the open line end it for the glyphs after them.
        let under = |g: &SpanGlyph| match &g.letter {
            Some(letter) => letter.over.is_some_and(|on_page| self.type3_under_strokes(letter.key, on_page)),
            None => self.under_strokes(|| g.drawn()),
        };
        if waiting.iter().take_while(|g| g.stretch == 0).any(under) {
            self.park_text(false);
        }
        if let Some(line) = &mut self.text {
            line.start_span();
        }
        let shows = self.glyphs_shown(waiting);
        let mut parts = self.span_parts(waiting, &shows);
        if !self.actual.unseen {
            give_to_seen(&mut parts, waiting);
        }
        parts
    }

    /// The glyphs `waiting` without those drawn just as before at the same place, and which are over
    /// others there ([`ActualText::again`]). The `changes` among them then count the glyphs left
    /// ([`count_left`]).
    fn waiting_drawn(&mut self, mut waiting: Vec<SpanGlyph>, changes: &mut [(usize, Change)]) -> Vec<SpanGlyph> {
        // Where the first of them is among all the glyphs of the span.
        let first = self.actual.glyphs;
        let until = last_repeats(&waiting).into_iter().map(|at| first.saturating_add(at));
        let mut stretch = 0;
        let mut again = Vec::with_capacity(waiting.len());
        for (g, until) in waiting.iter_mut().zip(until) {
            // After a change that can end the line, a glyph drawn just as before may show another way.
            if std::mem::replace(&mut stretch, g.stretch) != g.stretch {
                self.actual.end_pass();
            }
            again.push(self.actual.again(g, until));
        }
        let drawn: Vec<Option<SpanGlyph>> = waiting.into_iter().zip(again).map(|(g, again)| self.span_glyph_again(g, again)).collect();
        count_left(changes, drawn.iter().map(Option::is_some));
        drawn.into_iter().flatten().collect()
    }

    /// Which of the glyphs `waiting` show something, in a span with strokes a space too if the file gives
    /// it an outline and the font it is set in [draws one](draws_spaces): a stroke may go over it alone.
    /// The spaces of right-to-left text count as blank, since they stay with its letters.
    fn glyphs_shown(&mut self, waiting: &[SpanGlyph]) -> Vec<bool> {
        let strokes = waiting.iter().any(|g| g.look.stroke.is_some()) && vectorcraft_text::logical_order(&self.actual.replacement).is_none();
        let shows = waiting.iter().map(|g| match g.outline.as_deref().filter(|_| strokes && g.space() && g.paint().is_some()) {
            Some(outline) => self.space_shows(g, outline),
            None => !g.blank(),
        });
        shows.collect()
    }

    /// Whether the file gives the space `g`, drawn from `outline`, an outline that the font it is set in
    /// [draws](draws_spaces) too.
    fn space_shows(&mut self, g: &SpanGlyph, outline: &SpanOutline) -> bool {
        let key = (g.font, g.glyph);
        if let Some(shows) = self.actual.spaces.get(&key) {
            return *shows;
        }
        let inked = !outline.glyph.outline().elements().is_empty();
        let shows = inked && draws_spaces(self.file_font(g.font, &outline.glyph, &g.look).is_some(), &g.look, &g.own);
        self.actual.spaces.insert(key, shows);
        shows
    }

    /// The part of the replacement each line and style of the glyphs `waiting` takes ([`divide`]), of
    /// which those that `shows` tells show something ([`Self::glyphs_shown`]).
    fn span_parts(&self, waiting: &[SpanGlyph], shows: &[bool]) -> Vec<(usize, Range<usize>)> {
        let text = &self.actual.replacement;
        let starts = self.span_starts(waiting, shows);
        // One line in one style takes it whole: the glyphs after the first that shows something, any
        // space aside, don't matter.
        let whole = starts.iter().skip(1).flatten().all(|start| *start == Start::No);
        let mut done = false;
        let marks: Vec<Mark<'_>> = waiting
            .iter()
            .zip(shows)
            .zip(starts)
            .map(|((g, shows), start)| match start {
                Some(start) => {
                    let blank = if whole { g.blank() } else { !*shows };
                    Mark { own: g.draws(blank), start, blank }
                }
                None => Mark { own: "", start: Start::No, blank: true },
            })
            .take_while(|mark| !std::mem::replace(&mut done, whole && !mark.blank))
            .collect();
        divide(text, &marks)
    }

    /// Where each of the glyphs `waiting` stands next to the one before it, on the lines they will
    /// make from the open one on. A stroke over a glyph filled is of its style, as a stroke of its
    /// own look is. `None` for a glyph that strokes one of them filled before it, or that strokes where
    /// one that shows something was filled in an earlier [stretch](SpanGlyph::stretch): that one's text
    /// isn't its own ([`Self::take_filled_part`]). `None` too for one over others at the same place
    /// ([`Again::Over`]), whose outline ends the line. When invisible glyphs keep the text, painted blanks
    /// take no part either. `shows` tells which show something ([`Self::glyphs_shown`]).
    fn span_starts(&self, waiting: &[SpanGlyph], shows: &[bool]) -> Vec<Option<Start>> {
        let probe = |line: &mut TextLine, g: &SpanGlyph, blank: bool| line.probe_glyph(&g.look, g.at, g.opacity, g.advance, g.top, blank);
        // A line of strokes over fills takes no glyph of a span ([`Self::push_span_glyph`]), and one
        // of strokes with no text none that takes a part.
        let mut line = self.text.as_ref().filter(|line| !line.over_fill && !line.textless).map(TextLine::probe);
        let mut row: Option<Row> = None;
        let mut filled = HashSet::new();
        // The first stretch a glyph of a font that shows something was filled in at an origin, and the
        // stretch of the open line.
        let mut filled_in: HashMap<(u128, [u64; 2]), usize> = HashMap::new();
        let mut stretch = 0;
        let mut starts = Vec::with_capacity(waiting.len());
        // Whether a glyph showed something yet, and the look of the last blank one before that.
        let (mut shown, mut lead): (bool, Option<&Look>) = (false, None);
        let mut stroked = Stroked::default();
        for ((g, shows), stroke) in waiting.iter().zip(shows.iter().copied()).zip(strokes_over(waiting)) {
            let (place, blank) = (g.place(), g.space() && !shows);
            let origin = (place.0, place.2);
            if g.over {
                line = None;
                starts.push(None);
                continue;
            }
            if self.actual.unseen && g.paint().is_some() {
                starts.push(None);
                continue;
            }
            if g.strokes() && (filled.contains(&place) || filled_in.get(&origin).is_some_and(|before| *before < g.stretch)) {
                starts.push(None);
                continue;
            }
            if g.look.fill.is_some() {
                filled.insert(place);
                if shows {
                    filled_in.entry(origin).or_insert(g.stretch);
                }
            }
            let new_stretch = std::mem::replace(&mut stretch, g.stretch) != g.stretch;
            if new_stretch {
                line = None;
            }
            // The marks of a letter stay on its line, though they are above or below it.
            if g.of_letter && line.as_ref().is_some_and(|line| line.takes_mark(g.at, g.opacity)) {
                starts.push(Some(Start::No));
                shown |= shows;
                continue;
            }
            // A line of spaces takes the first glyph that shows something wherever it is.
            let moves = line.as_ref().is_some_and(|line| !line.has_text()) && row.as_ref().is_some_and(|row| row.start(g) == Start::Line);
            let start = match line.as_mut().and_then(|line| probe(line, g, blank)) {
                Some(_) if moves => Start::Line,
                // The text may start with the spaces drawn first, which keep their own looks.
                Some(false) if lead.is_some_and(|look| !look.takes(&g.look)) => Start::Along,
                Some(true) => Start::Along,
                Some(false) => Start::No,
                None => {
                    probe(line.insert(TextLine::new(g.at, g.opacity)), g, blank);
                    if new_stretch { Start::Line } else { row.as_ref().map_or(Start::Line, |row| row.start(g)) }
                }
            };
            let start = stroked.start(start, shows, stroke.and_then(|i| waiting.get(i)));
            match &mut row {
                Some(row) if start != Start::Line => row.last = g.at.origin,
                row => *row = Some(Row::new(g)),
            }
            starts.push(Some(start));
            shown |= shows;
            lead = (!shown).then_some(g.look.as_ref());
        }
        starts
    }

    /// Place glyph `g` of the open span with the part of the replacement that is pending, or with no
    /// text. One of a Type 3 font over others at the same place comes in as its art.
    fn place_span_glyph(&mut self, mut g: SpanGlyph) {
        let spaces = g.spaces();
        if g.paint().is_none() {
            self.actual.note_unseen(g.origin());
        }
        if let Some(outline) = g.outline.take() {
            self.flush_type3();
            self.place_span_outline(&g, *outline, spaces);
        } else if let Some(letter) = g.letter.take_if(|_| g.over) {
            self.actual.past_over = true;
            // From now on the art is that of the open frame.
            self.objects_apart = self.objects_apart.saturating_sub(letter.objects);
            self.note_type3_over(letter.text, g.opacity, letter.see_through);
            self.place_type3_art(letter.art);
        } else {
            self.place_span_type3(&g, spaces);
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
        self.resume_span();
        let over = g.letter.as_ref().and_then(|letter| Some((letter.key, letter.over?)));
        let covered = over.is_some_and(|(key, on_page)| self.type3_under_strokes(key, on_page));
        self.push_span_glyph(g, (spaces, false), false, Self::flush_text);
        if let Some(line) = &mut self.text {
            line.note_type3(g.letter.as_ref().and_then(|letter| letter.text.object), g.paint().is_some());
            // The strokes of the line's earlier glyphs come in over all of it. Another line has none yet.
            if covered && line.has_strokes_over() {
                self.warn(SPAN_STROKES_OVER_FILLS);
            }
        }
        if spaces.is_none() || over.is_some_and(|(key, _)| self.type3_sizes.may_draw(key)) {
            self.note_left_out(g);
        }
    }

    /// Place glyph `g` of an outline font, which draws `spaces` ([`Self::place_span_glyph`]).
    /// Like any other glyph, it is kept as the outline its line may come in as (`stroke`, `ctm`
    /// and `overprint` as for [`Builder::keep_glyph`]).
    fn place_span_outline(&mut self, g: &SpanGlyph, outline: SpanOutline, spaces: Option<usize>) {
        // A fill and stroke callback for the same glyph consumes its text only once: the stroke
        // goes over the glyph of the span filled, matched as the stroke pass ends as any other
        // (`Builder::hold_stroke`), on a line the operator's kerning finished too.
        // One given a part of the replacement is over no glyph of the span: it is type of its own.
        // A line with no text draws no stroke, but one in a font kept with the document comes in as
        // outlines with the strokes on it.
        let stroking = g.strokes();
        let shows = spaces.is_none() || self.space_shows(g, &outline);
        let undrawn_line = self.actual.past_text() && self.text.as_ref().is_some_and(|line| !line.file_font);
        if let Some(stroke) = &g.look.stroke
            && stroking
            && !g.over
            && !undrawn_line
            && self.actual.pending.is_none()
        {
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
                actual: Some(SpanGlyphId(g.glyph)),
                operator: None,
                apart: false,
                first: (0, 0),
            };
            if self.hold_stroke(h) {
                let apart = self.actual.stroked_on_line(g, o.pen(), !shows, self.blend, self.mask.as_ref());
                if let Some(h) = self.held.last_mut() {
                    h.apart = apart;
                }
                return;
            }
        }
        let textless = self.take_filled_part(g, &outline, !shows);
        self.settle_strokes();
        self.glyphs.close();
        // Stroked type of its own ends the stroke pass of the glyphs filled before it.
        if stroking {
            self.end_fills();
        }
        let owner = self.actual.pending.is_some();
        let kept = self.file_font(g.font, &outline.glyph, &g.look).is_some();
        // Nor does a stroke after a glyph over others go on a line below that one.
        self.push_span_glyph(g, (spaces, kept), textless, |builder| builder.park_text(!stroking && !g.over));
        if !kept && self.actual.cut && (spaces.is_none() || !outline.glyph.outline().elements().is_empty()) {
            self.note_left_out(g);
        }
        self.keep_span_outline(g, outline);
        if g.look.fill.is_some() && !g.over {
            self.actual.filled(g.place(), owner, shows, kept);
        }
    }

    /// Warn when glyph `g`, which shows something and was just added to the open line, is left out because
    /// the replacement is on lines before it ([`ActualText::cut`]). Type with no text shows nothing, but a
    /// textless line comes in as outlines.
    fn note_left_out(&mut self, g: &SpanGlyph) {
        if self.actual.cut && g.paint().is_some() && self.text.as_ref().is_some_and(|line| !line.textless && !line.has_text()) {
            self.warn(SPAN_TEXT_ON_FIRST_LINES);
        }
    }

    /// Glyph `g`, when it strokes one filled before it whose line is finished (the blend mode or the
    /// soft mask changed, or other art was drawn between them), takes the part of the replacement
    /// that one took: it is type of its own, which would have no text without it.
    ///
    /// `true`: `g` comes in as an outline. It is one of these, the strokes only where they aren't `blank`,
    /// which show nothing:
    /// - A glyph over others at the same place ([`Again::Over`]).
    /// - A stroke over a glyph that is itself an outline.
    /// - A stroke over some of the glyphs of a part alone ([`ActualText::outline_uneven_strokes`]).
    /// - A stroke over a glyph that took no part, where the type of the part draws no matching stroke.
    /// - A stroke that starts where a glyph was filled but has another glyph, size or angle than any there.
    ///
    /// The strokes over glyphs filled before draw their part again from its start, and any other glyph
    /// goes on where the glyphs before them were ([`ActualText::repeat`]).
    fn take_filled_part(&mut self, g: &SpanGlyph, outline: &SpanOutline, blank: bool) -> bool {
        if g.over {
            self.actual.past_over = true;
            self.repeat_span(None);
            return true;
        }
        let mut place = g.place();
        if !g.strokes() || self.actual.pending.is_some() || !self.actual.filled_at.contains(&(place.0, place.2)) {
            self.resume_span();
            return false;
        }
        if let Some(fill) = self.actual.kept_fill(g) {
            place = fill;
        }
        let Some(fills) = self.actual.unstroked.get_mut(&place) else {
            self.repeat_span(None);
            return !blank;
        };
        // Each fill there is stroked already.
        let Some(fill) = fills.pop_front() else {
            self.repeat_span(None);
            return false;
        };
        if fill.outlined {
            self.repeat_span(None);
            return !blank;
        }
        let stroked = self.actual.stroked.get(&fill.part.start);
        if fill.owner && !matches!(stroked, Some(PartStroke::Outlines)) {
            self.actual.stroked.insert(fill.part.start, PartStroke::from_type(g, outline.pen(), self.blend, self.mask.as_ref()));
            self.repeat_span(Some((fill.part.start, fill.first)));
            self.actual.pending = Some(fill.part);
            return false;
        }
        let by_type = stroked.is_some_and(|stroke| stroke.draws(g, outline.pen(), self.blend, self.mask.as_ref()));
        if stroked.is_none() && !blank {
            self.actual.stroked.insert(fill.part.start, PartStroke::Outlines);
        }
        self.repeat_span(None);
        !by_type && !blank
    }

    /// A stroke over a glyph filled before draws the part that starts at `start` again
    /// ([`ActualText::repeat`]), or goes on with the strokes that do.
    fn repeat_span(&mut self, start: Option<(usize, usize)>) {
        if start.is_some() || self.actual.aside.is_none() {
            self.note_undrawn();
            self.actual.repeat(start);
        }
    }

    /// A glyph of the span that strokes none filled before it comes next ([`ActualText::resume`]).
    fn resume_span(&mut self) {
        if self.actual.aside.is_some() {
            self.note_undrawn();
            self.actual.resume();
        }
    }

    /// Add glyph `g` to the open line with the part of the replacement that is pending, or start
    /// another line with it after `finish` ends the open one. The glyph draws `spaces`
    /// ([`SpanGlyph::spaces`]), and its font may be `kept` with the document. A `textless` one goes on a
    /// line of such glyphs alone ([`TextLine::textless`]).
    fn push_span_glyph(&mut self, g: &SpanGlyph, (spaces, kept): (Option<usize>, bool), textless: bool, finish: impl FnOnce(&mut Self)) {
        let part = self.actual.pending.take();
        let end = part.as_ref().map(|part| part.end);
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
            if g.look.fill.is_some() && g.look.stroke.is_none() && !textless {
                line.note_filled_glyph(SpanGlyphId(g.glyph), spaces.is_some());
            }
            line.note_span_glyph(&text, g.draws(spaces.is_some()));
            if let Some(part) = &part {
                line.runs_on = part.end < self.actual.replacement.len();
            }
        }
        // A stroke may take an earlier part again ([`Self::take_filled_part`]).
        if part.as_ref().is_some_and(|part| part.start >= self.actual.last.start) {
            self.actual.unseen = g.paint().is_none();
        }
        // An invisible glyph in a kept font that starts a line draws none of its part, and no glyph on
        // another line does.
        let drawn = end.filter(|_| !kept || (started && g.paint().is_none()));
        // The glyphs before it on its line may have left out characters of their own part.
        if drawn.is_some() && !started {
            self.note_undrawn();
        }
        self.actual.placed(part, started);
        if let Some(end) = drawn {
            self.actual.drawn_by_type(end);
        }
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
        let advance = o.file_advance();
        let SpanOutline { glyph, m, stroke, ctm, overprint, text, .. } = o;
        let drawn = g.paint().cloned().map(|paint| (paint, stroke));
        let outline = glyph.outline();
        let painted = drawn.is_some();
        if let Some(program) = self.file_font(g.font, &glyph, &g.look) {
            let conflict = painted && self.span_file_glyph_conflicts(g, program, &outline, advance);
            if let Some(line) = &mut self.text {
                line.note_file_glyph(program, &outline, conflict);
            }
        }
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

    /// Gather a painted glyph and match it against the replacement on its line.
    fn span_file_glyph_conflicts(&mut self, g: &SpanGlyph, program: FileProgram, outline: &BezPath, advance: f64) -> bool {
        let multi_char = g.own.chars().nth(1).is_some();
        let single = !multi_char && !g.own.is_empty();
        let conflict = single && !self.file_glyphs.gather_or_match(program, &g.own, outline, advance);
        if outline.elements().is_empty() {
            self.actual.note_blank();
            return conflict;
        }
        let index = self.actual.draws(&g.own).and_then(|index| self.actual.within_part(index));
        // Where the file put the replacement's characters this glyph draws, so its
        // spacing (a `TJ` adjustment within the span) is kept.
        if let (Some(index), Some(line)) = (index, &mut self.text) {
            line.place_actual(index);
        }
        // A kept font draws the replacement here with standalone glyphs.
        conflict || index.is_none() || multi_char
    }
}

#[cfg(test)]
mod tests {
    use super::super::state::type_stroke;
    use super::{
        ActualText, Affine, Arc, BlendMode, FilledGlyph, Look, MaskSpec, Paint, PartStroke, Pen, Placement, Shown, SpanGlyph, StrokeProps, VecDeque,
        new_with_strokes,
    };
    use vectorcraft_color::Color;

    /// A glyph of a span, stroked alone in black with `pen` under `ctm`.
    fn stroked(pen: &StrokeProps, ctm: Affine) -> SpanGlyph {
        let look = Look {
            font: 1,
            family: "Sans".into(),
            style: "Regular".into(),
            version: None,
            size: 20.0,
            h_scale: 100.0,
            fill: None,
            stroke: Some(type_stroke(Paint::solid(Color::rgb(0.0, 0.0, 0.0)), pen, ctm)),
            overprint_fill: false,
            overprint_stroke: false,
        };
        SpanGlyph {
            stretch: 0,
            blended: false,
            font: 1,
            glyph: Some(3),
            at: Placement { origin: kurbo::Point::new(20.0, 100.0), dir: kurbo::Vec2::new(1.0, 0.0), size: 20.0, h_scale: 100.0, slant: 0.0 },
            placement: None,
            look: Arc::new(look),
            opacity: 1.0,
            advance: 10.0,
            top: None,
            own: "a".into(),
            outline: None,
            letter: None,
            over: false,
            of_letter: false,
        }
    }

    /// The type of a part draws the strokes under the soft mask it is under itself, and no others.
    #[test]
    fn the_type_of_a_part_draws_no_stroke_under_another_mask() {
        let pen = StrokeProps { line_width: 1.0, ..StrokeProps::default() };
        let g = stroked(&pen, Affine::IDENTITY);
        let drawn = Pen { stroke: Some(&pen), ctm: Affine::IDENTITY };
        // Two masks that are alike, each set on its own.
        let [mask, other] = [0.5, 0.5].map(|opacity| Arc::new(MaskSpec::Opacity(opacity)));
        let masked = PartStroke::from_type(&g, drawn, BlendMode::Normal, Some(&mask));
        let draws = |mask: Option<&Arc<MaskSpec>>| masked.draws(&g, drawn, BlendMode::Normal, mask);
        assert_eq!([draws(Some(&mask)), draws(Some(&other)), draws(None)], [true, false, false]);
        let unmasked = PartStroke::from_type(&g, drawn, BlendMode::Normal, None);
        assert!(!unmasked.draws(&g, drawn, BlendMode::Normal, Some(&mask)));
    }

    /// Two matrices stretch a line alike in the mean, one along the baseline and the other across it. The
    /// type of a part under one does not draw the strokes under the other.
    #[test]
    fn the_type_of_a_part_draws_no_stroke_stretched_another_way() {
        let pen = StrokeProps { line_width: 1.0, ..StrokeProps::default() };
        let [along, across] = [[2.0, 0.0, 0.0, 0.5, 0.0, 0.0], [0.5, 0.0, 0.0, 2.0, 0.0, 0.0]].map(Affine::new);
        let part = PartStroke::from_type(&stroked(&pen, along), Pen { stroke: Some(&pen), ctm: along }, BlendMode::Normal, None);
        let draws = |ctm: Affine| part.draws(&stroked(&pen, ctm), Pen { stroke: Some(&pen), ctm }, BlendMode::Normal, None);
        assert_eq!([along, across].map(draws), [true, false]);
    }

    /// A stroke over a glyph that took no part of the replacement leaves the strokes of its part outlines, so
    /// a glyph of that part on another line gets no stroke from the type. A blank stroke does not.
    #[test]
    fn a_stroke_over_a_glyph_without_a_part_leaves_the_strokes_of_its_part_outlines() {
        let pen = StrokeProps { line_width: 1.0, ..StrokeProps::default() };
        let g = stroked(&pen, Affine::IDENTITY);
        let drawn = Pen { stroke: Some(&pen), ctm: Affine::IDENTITY };
        let fill = |apart: bool| FilledGlyph { part: 0..2, first: 0, owner: false, apart, outlined: false };
        for blank in [true, false] {
            let mut actual = ActualText::default();
            // The last one is taken first.
            actual.unstroked.insert(g.place(), VecDeque::from([fill(true), fill(false)]));
            assert!(!actual.stroked_on_line(&g, drawn, blank, BlendMode::Normal, None), "the type of its own line draws it");
            assert_eq!(matches!(actual.stroked.get(&0), Some(PartStroke::Outlines)), !blank);
            assert_eq!(actual.stroked_on_line(&g, drawn, blank, BlendMode::Normal, None), !blank);
        }
    }

    /// The new glyphs of an operator that fills and strokes are right before their strokes, and so are those
    /// drawn over others, in the order of the file. Where a new one after those over others takes no part of
    /// the replacement, the new ones from the first one on that takes one are right before their strokes,
    /// with those drawn over others round the two, and the new ones before it stay before those. So are
    /// those of a stroke pass after other fills. The glyphs of other operators, and of a pass with none over
    /// others, keep their order, and a stroke over no fill of its operator comes after the others.
    #[test]
    fn new_glyphs_are_next_to_their_strokes() {
        // The glyphs of each pass in turn: those of `parts` take a part of the replacement, and the glyphs
        // `o` and `O` are over others.
        let order = |parts: &str, passes: &[(&str, Option<(usize, bool)>)]| -> String {
            let drawn = passes.iter().flat_map(|(glyphs, pass)| glyphs.chars().map(move |c| (c, *pass))).collect();
            let tell = |&(c, pass): &(char, Option<(usize, bool)>)| Shown {
                pass,
                over: c.eq_ignore_ascii_case(&'o'),
                part: parts.contains(c),
                place: c.to_ascii_lowercase(),
            };
            new_with_strokes(drawn, tell).into_iter().map(|g| g.0).collect()
        };
        let fills = Some((1, false));
        let strokes = |operator| Some((operator, true));
        for (parts, fill, stroke, want) in [
            ("a", "aob", "AOB", "oabABO"),
            ("b", "aob", "AOB", "aAoObB"),
            ("b", "oab", "OAB", "oabABO"),
            ("b", "ob", "OB", "oObB"),
            ("b", "abo", "ABO", "abABoO"),
            ("", "aob", "AOB", "aobBAO"),
            ("", "abo", "ABO", "abABoO"),
            ("", "oab", "OAB", "oabABO"),
            ("b", "ab", "AB", "abAB"),
            // `b` stays with what is before it, and `c` starts text of its own.
            ("c", "aoboc", "AOBOC", "aobBAOoOcC"),
            // The fill of `c` adds nothing.
            ("b", "abo", "CABO", "abABCoO"),
        ] {
            assert_eq!(order(parts, &[(fill, fills), (stroke, strokes(1))]), want, "{parts}: {fill} {stroke}");
        }
        assert_eq!(order("", &[("aob", None), ("AOB", strokes(2))]), "aobABO");
        assert_eq!(order("", &[("OA", strokes(1)), ("OB", strokes(2))]), "AOBO");
    }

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
        assert!(!a.cursor.continued, "no span is open");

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

    /// Strokes over glyphs filled before match their part of the replacement from its start again, and
    /// the glyphs after them go on where the ones before were.
    #[test]
    fn strokes_apart_from_their_fills_match_their_part_again() {
        // "é b c": the second part starts at byte 3 and character 2.
        let mut a = span(b"\xFE\xFF\x00\xE9\x00\x20\x00\x62\x00\x20\x00\x63");
        a.placed(Some(0..3), true);
        assert_eq!(a.draws("é"), Some(0));
        a.placed(Some(3..5), true);
        assert_eq!(a.draws("b"), Some(2));

        a.repeat(Some((3, 2)));
        assert!(!a.undrawn(), "no part is placed yet");
        a.placed(Some(3..5), true);
        assert!(a.undrawn(), "`b` is still to be stroked");
        assert_eq!(a.draws("b").and_then(|index| a.within_part(index)), Some(0));
        assert!(!a.undrawn());
        a.repeat(None);
        assert_eq!(a.draws("b"), None, "a stroke that has no text");

        a.resume();
        assert_eq!(a.within_part(2), None, "the fills' line is over");
        a.placed(Some(5..6), true);
        assert_eq!(a.draws("c").and_then(|index| a.within_part(index)), Some(0));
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
