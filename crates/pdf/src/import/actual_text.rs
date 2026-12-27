//! Bounded ownership of authored replacement text (ISO 32000-1, 14.9.4).
//!
//! The glyphs of a span wait until it ends ([`Builder::place_span`]), so that its replacement can be
//! divided over the lines and styles they cover ([`super::actual_text_parts`]). The clips, groups and
//! changes of the graphics state among them wait too ([`Change`]), so that each glyph is still placed
//! in those it was drawn in.

use super::actual_text_parts::{Mark, Start, divide};
use super::builder::glyph_run;
use super::state::{Builder, FrameKind, GlyphRun, GlyphText, HeldStroke, OpenGroups, fill_rule};
use super::{Affine, BezPath, BlendMode, ClipPath, HashMap, HashSet, Look, MaskSpec, Paint, Placement, Rect, StrokeProps, TextLine, Upright};
use crate::import_text::{SpanGlyphId, TextContent, draws_spaces, same_opacity};
use crate::unpainted::has_open_subpath;
use std::collections::VecDeque;
use std::ops::Range;
use std::sync::Arc;
use vectorcraft_text::FileGlyph;

/// The most glyphs of a span that wait for its end, for bounded memory on hostile input: the span
/// is placed with those it has then, and its later glyphs as they come.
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
    /// The owner's glyphs wait to be placed ([`Builder::place_span`]).
    gathering: bool,
    /// The owner's glyphs so far, and the changes among them, while [`Self::gathering`].
    waiting: Waiting,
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
    /// The parts whose text a stroke goes over, by where they start (bytes): `true` when the strokes
    /// over their glyphs come in as outlines instead ([`Builder::take_filled_part`]).
    stroked: HashMap<usize, bool>,
    /// The last part of the replacement placed so far (a byte range).
    last: Range<usize>,
    /// Where the glyphs are in the replacement.
    cursor: Cursor,
    /// Where they are, while strokes over glyphs filled before draw a part of the replacement again
    /// with a [`Self::cursor`] of their own ([`Self::repeat`]).
    aside: Option<Cursor>,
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

    /// The glyph just placed fills at `place`, and is the `owner` of the last part of the replacement
    /// if it took it. A glyph on a line after that part's is not drawn by its text.
    fn filled(&mut self, place: Place, owner: bool) {
        if self.fills < MAX_SPAN_FILLS && !self.last.is_empty() && !self.cursor.continued {
            self.fills += 1;
            self.filled_at.insert((place.0, place.2));
            let fill = FilledGlyph { part: self.last.clone(), first: self.cursor.part.start, owner };
            self.unstroked.entry(place).or_default().push_back(fill);
        }
    }

    /// Which of the ways glyph `g` was filled at its origin so far is its own. For a stroke with none
    /// just the same, it is the last one that a stroke like it is over on a line
    /// ([`Placement::same_as`]), or `None`.
    fn placement(&mut self, g: &SpanGlyph) -> Option<Way> {
        /// The most ways a glyph was filled at one origin that are compared with that of a stroke, the
        /// last ones, for bounded work for each glyph.
        const MAX_PLACEMENTS: usize = 64;
        let own = way(&g.at);
        let (font, glyph, origin) = (g.font, g.glyph, g.origin());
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
        let (font, glyph, origin) = (g.font, g.glyph, g.origin());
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
    /// noted with. `until`: the place among the glyphs of the span of the last one that repeats it
    /// ([`last_repeats`]), if they wait too. A glyph that [`adds_nothing`] over the one drawn last at its
    /// place repeats it, unless another one drawn between the two reaches it and isn't repeated after it:
    /// the last glyph over each point then looks the same.
    fn again(&mut self, g: &SpanGlyph, until: Option<usize>) -> Again {
        let at = self.glyphs;
        self.glyphs = at.saturating_add(1);
        let Some((run, reach)) = g.drawing() else {
            // One of a Type 3 font or a space with ink, which may be over any of the others.
            if g.outline.is_none() || g.drawn().is_some() {
                self.end_pass();
            }
            return Again::First;
        };
        if self.drawn_bytes > MAX_SPAN_BYTES {
            return Again::First;
        }
        let pass = self.pass;
        let spot = self.spot(g);
        let drawn = self.drawn.entry(spot).or_default();
        let first = drawn.fill.is_none() && drawn.stroke.is_none();
        let last = if g.strokes() { &drawn.stroke } else { &drawn.fill };
        let repeats = last.as_ref().filter(|last| last.pass == pass && adds_nothing(&last.run, &run, g.blended)).is_some_and(|last| {
            let since = self.reaches.get(last.index.saturating_add(1)..).unwrap_or_default();
            self.pairs = self.pairs.saturating_add(since.len());
            let meets = |a: &Rect| a.x0 < reach.x1 && reach.x0 < a.x1 && a.y0 < reach.y1 && reach.y0 < a.y1;
            self.pairs <= MAX_SPAN_PAIRS && !since.iter().any(|(a, until)| *until < at && meets(a))
        });
        let again = if first || (g.strokes() && drawn.unstroked) {
            Again::First
        } else if repeats {
            return Again::Repeats;
        } else {
            Again::Over
        };
        let dashes = run.stroke.as_ref().map_or(0, |stroke| std::mem::size_of_val(stroke.dash_array.as_slice()));
        let bytes = std::mem::size_of::<Drawing>().saturating_add(g.look_bytes()).saturating_add(dashes);
        let last = Some(Drawing { run, pass, index: self.reaches.len() });
        self.reaches.push((reach, until.unwrap_or(at)));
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

    /// A stroke goes on the line of the glyph it is over, the last one filled at `place`
    /// ([`Builder::hold_stroke`]).
    fn stroked_on_line(&mut self, place: &Place) {
        if let Some(fill) = self.unstroked.get_mut(place).and_then(VecDeque::pop_back)
            && fill.owner
        {
            self.stroked.insert(fill.part.start, false);
        }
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
    /// after the last part's ([`Cursor::continued`]), which holds none of its characters.
    pub(super) fn undrawn(&self) -> bool {
        let cursor = &self.cursor;
        self.active() && self.kept && !cursor.mismatched && !cursor.continued && cursor.drawn < cursor.part_ink_end
    }

    /// How many glyphs wait for the end of the owner's span.
    pub(super) fn waiting_len(&self) -> usize {
        self.waiting.glyphs.len()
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

/// What is drawn where in a span: the font, the glyph in it, its exact origin, and which way of
/// placing it there ([`ActualText::placement`]). A stroke over a filled glyph has the same.
type Place = (u128, Option<u32>, [u64; 2], Option<Way>);

/// A way of placing a glyph at an origin: its exact direction, size, horizontal scale and slant.
type Way = [u64; 5];

/// The way of placing a glyph `at`.
fn way(at: &Placement) -> Way {
    [at.dir.x, at.dir.y, at.size, at.h_scale, at.slant].map(f64::to_bits)
}

/// A filled glyph of a span, for a stroke drawn over it later.
struct FilledGlyph {
    /// The part of the replacement (a byte range) whose text draws it.
    part: Range<usize>,
    /// Where that part starts, in characters.
    first: usize,
    /// It took that part: the glyphs after it have no text of their own.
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
    /// How many of [`Self::glyphs`] the changes have added to the art.
    emitted: usize,
    /// The blend mode after [`Self::changes`], when one of them sets it.
    blend: Option<BlendMode>,
    /// The soft mask after [`Self::changes`], when one of them sets it.
    mask: Option<Option<Arc<MaskSpec>>>,
    /// The clips that begin among [`Self::changes`] and don't end there: which do nothing, and for the
    /// inner one of a pair ([`crate::unpainted`]) how many of [`Self::glyphs`] are drawn before it.
    clips: Vec<(bool, Option<usize>)>,
    /// The index of the last clip opening in [`Self::changes`] and how many waiting glyphs are in the
    /// art when replay records that opening. For a page box without its own frame, the count precedes
    /// any flush at the opening. Completing a pair or closing a clip clears the entry.
    last_clip: Option<(usize, usize)>,
    /// The clip that began or ended last among [`Self::changes`] is the inner one of a pair, which ended
    /// with no glyph in it. `None`: no clip begins or ends among them.
    empty_pair: Option<bool>,
    /// How many of the clips that begin before [`Self::changes`] end there.
    ended: usize,
    /// The groups open after [`Self::changes`], when there are any changes.
    groups: Option<OpenGroups>,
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
    /// It is drawn over glyphs of the span at the same place ([`Again::Over`]).
    over: bool,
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
        (self.font, self.glyph, self.origin(), self.placement)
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

    /// Its outline as drawn; `None` for a Type 3 glyph and one that shows nothing.
    fn drawn(&self) -> Option<GlyphRun> {
        let o = self.outline.as_ref()?;
        let drawn = self.paint().cloned().map(|paint| (paint, o.stroke.clone()));
        glyph_run(&o.glyph, o.m, drawn, self.opacity, o.ctm, o.overprint, GlyphText::default())
    }

    /// How it is drawn, without its outline, and a box round all it paints; `None` for a Type 3 glyph, a
    /// space and one that shows nothing.
    fn drawing(&self) -> Option<(GlyphRun, Rect)> {
        let text = self.outline.as_ref().filter(|_| !self.space())?.text;
        let run = self.drawn()?;
        let reach = run.reach();
        Some((GlyphRun { path: BezPath::new(), text, ..run }, reach))
    }

    /// It as [`ActualText::again`] tells; `None` when it adds nothing.
    fn drawn_again(self, again: Again) -> Option<Self> {
        (again != Again::Repeats).then(|| Self { over: again == Again::Over, ..self })
    }

    /// Does it stroke as `other` does?
    fn strokes_like(&self, other: &Self) -> bool {
        let (a, b) = (&self.look, &other.look);
        same_opacity(self.opacity, other.opacity) && (Arc::ptr_eq(a, b) || (a.stroke == b.stroke && a.overprint_stroke == b.overprint_stroke))
    }

    /// Add it to `line`, if it continues the line.
    fn push(&self, line: &mut TextLine, content: TextContent<'_>) -> bool {
        match self.top {
            Some(top) => line.push_upright_content(&self.look, self.at, self.opacity, top, content),
            None => line.push_content(&self.look, self.at, self.opacity, self.advance, content),
        }
    }
}

/// Does `later`, drawn over `earlier` at the same place, look as it does alone? It is drawn alike, and
/// hides what is below it (`blended`: a blend mode or a soft mask is on) or replaces the earlier one in
/// their text object, where text knockout is on (ISO 32000-1, 9.3.8).
fn adds_nothing(earlier: &GlyphRun, later: &GlyphRun, blended: bool) -> bool {
    let hides = !blended && later.opacity >= 0.999 && matches!(later.paint, Paint::Solid { .. });
    let replaces = later.text.object.is_some() && later.text.object == earlier.text.object;
    (hides || replaces) && earlier.draws_as(later)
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
        let last = match alike {
            Some((last, later)) if later.drawing().is_some_and(|(later, _)| adds_nothing(&run, &later, g.blended)) => *last,
            _ => i,
        };
        if let Some(until) = until.get_mut(i) {
            *until = last;
        }
        next.insert((g.place(), g.strokes()), (last, g));
    }
    until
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
        let unlike = self.stroke.is_some_and(|before| match (before, stroke) {
            (Some(before), Some(stroke)) => !before.strokes_like(stroke),
            (before, stroke) => before.is_some() || stroke.is_some(),
        });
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
        let outline = SpanOutline { glyph: o.clone(), m, stroke, ctm, overprint, text: self.glyph_text(), width, vx };
        let glyph = Some(o.glyph_id().to_u32());
        let (look, outline) = (Arc::new(look), Some(Box::new(outline)));
        let (stretch, blended, over) = (0, false, false);
        self.span_glyph(SpanGlyph { stretch, blended, font, glyph, at, placement: None, look, opacity, advance, top, own, outline, over });
    }

    /// A Type 3 glyph in a span with replacement text, which stands for `own` itself.
    pub(super) fn actual_type3_glyph(&mut self, font: u128, at: Placement, look: Look, opacity: f32, advance: f64, own: String) {
        // Glyphs of a Type 3 font kept as art before the span are below its type.
        self.flush_type3();
        let look = Arc::new(look);
        let (stretch, blended, over) = (0, false, false);
        let (glyph, placement, top, outline) = (None, None, None, None);
        self.span_glyph(SpanGlyph { stretch, blended, font, glyph, at, placement, look, opacity, advance, top, own, outline, over });
    }

    /// Glyph `g` waits for the end of its span, or is placed if the span's glyphs were already.
    fn span_glyph(&mut self, mut g: SpanGlyph) {
        g.placement = self.actual.placement(&g);
        g.blended = self.next_mask().is_some() || self.next_blend() != BlendMode::Normal;
        let waiting = &self.actual.waiting;
        g.stretch = waiting.stretch;
        let mut bytes = waiting.bytes.saturating_add(g.own.len());
        match waiting.glyphs.last() {
            Some(last) if last.look == g.look => g.look = last.look.clone(),
            _ => bytes = bytes.saturating_add(g.look_bytes()),
        }
        if waiting.glyphs.len() >= MAX_SPAN_GLYPHS || bytes > MAX_SPAN_BYTES {
            self.place_span();
        }
        if self.actual.gathering {
            self.actual.waiting.bytes = bytes;
            self.actual.waiting.glyphs.push(g);
        } else {
            let again = self.actual.again(&g, None);
            if let Some(g) = g.drawn_again(again) {
                self.place_span_glyph(g);
            }
        }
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
            self.place_span();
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
                    && self.stack.last().is_some_and(|frame| matches!(frame.kind, FrameKind::Repeated(_)) && frame.children.is_empty())
                    && waiting.glyphs.iter().all(SpanGlyph::blank);
                let empty = inner == Some(waiting.glyphs.len()) || empty_repeated_frame;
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

    /// Place the glyphs of the open span that wait, each part of its replacement with the first
    /// glyph of the line and style it goes to ([`divide`]), and make the changes among them
    /// ([`Change`]), in the order the file has them: the span ends, something else is drawn
    /// within it, or it holds too much ([`Self::span_glyph`], [`Self::waits`]). Glyphs of the span after
    /// that are placed as they come, with no text. The span starts a line where the open one has a stroke
    /// of an earlier span that would be over it ([`Self::under_strokes`]).
    pub(super) fn place_span(&mut self) {
        if self.actual.waiting.glyphs.is_empty() {
            return;
        }
        let Waiting { glyphs: waiting, mut changes, .. } = std::mem::take(&mut self.actual.waiting);
        self.actual.gathering = false;
        let waiting = self.waiting_drawn(waiting, &mut changes);
        // The changes that end the open line end it for the glyphs after them.
        if waiting.iter().take_while(|g| g.stretch == 0).any(|g| self.under_strokes(|| g.drawn())) {
            self.park_text(false);
        }
        if let Some(line) = &mut self.text {
            line.start_span();
        }
        let shows = self.glyphs_shown(&waiting);
        let mut parts = self.span_parts(&waiting, &shows).into_iter().peekable();
        let mut changes = changes.into_iter().peekable();
        let mut stretch = 0;
        for (i, g) in waiting.into_iter().enumerate() {
            while let Some((_, change)) = changes.next_if(|(before, _)| *before <= i) {
                self.change(change);
            }
            // A change that can end the line does end it.
            if std::mem::replace(&mut stretch, g.stretch) != g.stretch {
                self.flush_text();
            }
            if let Some((_, part)) = parts.next_if(|(glyph, _)| *glyph == i) {
                self.actual.pending = Some(part);
            }
            self.place_span_glyph(g);
        }
        for (_, change) in changes {
            self.change(change);
        }
    }

    /// The glyphs `waiting` without those drawn just as before at the same place, and which are over
    /// others there ([`ActualText::again`]). Each of the `changes` among them then counts the glyphs left
    /// before it.
    fn waiting_drawn(&mut self, waiting: Vec<SpanGlyph>, changes: &mut [(usize, Change)]) -> Vec<SpanGlyph> {
        // They are the first glyphs of the span, so their places here are those among all of its glyphs.
        let until = last_repeats(&waiting);
        let mut stretch = 0;
        let mut again = Vec::with_capacity(waiting.len());
        for (g, until) in waiting.iter().zip(until) {
            // After a change that can end the line, a glyph drawn just as before may show another way.
            if std::mem::replace(&mut stretch, g.stretch) != g.stretch {
                self.actual.end_pass();
            }
            again.push(self.actual.again(g, Some(until)));
        }
        let mut left = 0;
        let mut changes = changes.iter_mut().peekable();
        for (i, again) in again.iter().enumerate() {
            while let Some((before, _)) = changes.next_if(|(before, _)| *before <= i) {
                *before = left;
            }
            left += usize::from(*again != Again::Repeats);
        }
        for (before, _) in changes {
            *before = left;
        }
        waiting.into_iter().zip(again).filter_map(|(g, again)| g.drawn_again(again)).collect()
    }

    /// Which of the glyphs `waiting` show something, in a span with strokes a space too if the file gives
    /// it an outline and the font it is set in [draws one](draws_spaces): a stroke may go over it alone.
    /// The spaces of right-to-left text count as blank, since they stay with its letters.
    fn glyphs_shown(&mut self, waiting: &[SpanGlyph]) -> Vec<bool> {
        let strokes = waiting.iter().any(|g| g.look.stroke.is_some()) && vectorcraft_text::logical_order(&self.actual.replacement).is_none();
        // What was found for each glyph of a font.
        let mut found: HashMap<(u128, Option<u32>), bool> = HashMap::new();
        let shows = waiting.iter().map(|g| {
            let Some(o) = g.outline.as_ref().filter(|_| strokes && g.space() && g.paint().is_some()) else { return !g.blank() };
            *found.entry((g.font, g.glyph)).or_insert_with(|| {
                !o.glyph.outline().elements().is_empty() && draws_spaces(self.file_font(g.font, &o.glyph, &g.look).is_some(), &g.look, &g.own)
            })
        });
        shows.collect()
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
    /// ([`Again::Over`]), whose outline ends the line. `shows` tells which show something
    /// ([`Self::glyphs_shown`]).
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
        self.resume_span();
        self.push_span_glyph(g, spaces, false, Self::flush_text);
        if let Some(line) = &mut self.text {
            line.has_type3 = true;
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
        let stroking = g.strokes();
        if let Some(stroke) = &g.look.stroke
            && stroking
            && !g.over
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
                first: (0, 0),
            };
            if self.hold_stroke(h) {
                self.actual.stroked_on_line(&g.place());
                return;
            }
        }
        let textless = self.take_filled_part(g, spaces.is_some());
        self.settle_strokes();
        self.glyphs.close();
        // Stroked type of its own ends the stroke pass of the glyphs filled before it.
        if stroking {
            self.end_fills();
        }
        let owner = self.actual.pending.is_some();
        // Nor does a stroke after a glyph over others go on a line below that one.
        self.push_span_glyph(g, spaces, textless, |builder| builder.park_text(!stroking && !g.over));
        if g.look.fill.is_some() && !g.over {
            self.actual.filled(g.place(), owner);
        }
        self.keep_span_outline(g, outline);
    }

    /// Glyph `g`, when it strokes one filled before it whose line is finished (the blend mode or the
    /// soft mask changed, or other art was drawn between them), takes the part of the replacement
    /// that one took: it is type of its own, which would have no text without it. Over a glyph that
    /// took no part, it is drawn by the type of the stroke that took the part, or, when no stroke did
    /// yet, comes in as an outline (`true`). So do the strokes over the other glyphs of that part
    /// then, whose type would draw it again, and a stroke that starts where a glyph was filled but
    /// has another glyph, size or angle than any there, and a glyph over others at the same place
    /// ([`Again::Over`]). A `blank` glyph shows nothing. The strokes over
    /// glyphs filled before draw their part again from its start, and any other glyph goes on where the
    /// glyphs before them were ([`ActualText::repeat`]).
    fn take_filled_part(&mut self, g: &SpanGlyph, blank: bool) -> bool {
        if g.over {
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
        let stroked = self.actual.stroked.get(&fill.part.start).copied();
        if fill.owner && stroked != Some(true) {
            self.actual.stroked.insert(fill.part.start, false);
            self.repeat_span(Some((fill.part.start, fill.first)));
            self.actual.pending = Some(fill.part);
            return false;
        }
        if stroked.is_none() && !blank {
            self.actual.stroked.insert(fill.part.start, true);
        }
        self.repeat_span(None);
        stroked != Some(false) && !blank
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
            if g.look.fill.is_some() && g.look.stroke.is_none() && !textless {
                line.note_filled_glyph(SpanGlyphId(g.glyph), spaces.is_some());
            }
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
