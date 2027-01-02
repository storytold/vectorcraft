//! Which glyphs shapes become in a line when they match glyphs nearly
//! ([`RetypeIndex::near_matches`]).
//!
//! A bar is nearly an I, an l, a | or a dash in many fonts, at another size in each, so the letters
//! beside it tell which one it is. A shape becomes the glyph of its line's font that lies closest to
//! the line's size, turn and baseline, and starts a line of its own when none continues the line.
//! While a line holds only bars, dots and other solid shapes ([`inks::is_solid_shape`]), the next
//! letter can still change the line's font and every glyph on it. Bars and dots that lie one below the
//! other are a line that runs downward only when a letter continues it. The size, turn and baseline of a
//! line are the means over its glyphs, in which a small mark counts little ([`Fit`]). A letter or a digit
//! of Basic Latin comes before the other characters that lie about as close. These rules are
//! VectorCraft's own.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use kurbo::{Point, Shape as _, Vec2};
use unicode_script::{Script, UnicodeScript as _};
use vectorcraft_doc::NodeId;
use vectorcraft_text::FontDb;
use vectorcraft_text::retype::{GlyphMatch, MAX_CANDIDATES, Pose, RetypeIndex, is_combining_mark};

use super::touching::angle_apart;
use super::{FaceVote, Line, PartKey, Piece, draws_as_far, inks, is_spent, may_reach, near_in_face, new_line, part_key, reposed};

/// The most solid shapes a line holds before its font and its glyphs are settled.
const MAX_HELD: usize = 16;

/// The most fonts besides its own that a line is read again in.
const MAX_OTHER_FACES: usize = 4;

/// The most glyphs of each index that a lookup in one font adds to the matches of a shape. In the fonts that
/// come with the app a bar fits up to 26 glyphs of one font, and a dot up to 17.
const MAX_FACE_CANDIDATES: usize = 64;

/// How many ways to read the first shapes of a line are kept for the size, turn and baseline of their lines
/// ([`Choice::ways_on`]).
const MAX_WAYS: usize = 16;

/// How much closer a letter fits a font than the first of its fonts by the votes before bars and dots are read
/// with it in that font ([`Compared::is_read_in`]), as a share of the tolerance.
const CLOSER_FIT: f64 = 0.075;

/// Is the shape that `matches` are the near matches of a bar, a dot or another solid shape? Glyphs of
/// many fonts look like it, so it does not tell which font it is set in. The closest glyph decides it,
/// upright or turned.
pub(super) fn is_solid(matches: &[GlyphMatch]) -> bool {
    // An exact match comes before the near ones.
    let closest = matches.iter().min_by(|a, b| b.exact.cmp(&a.exact).then(a.residual.total_cmp(&b.residual)));
    closest.is_some_and(|m| !m.exact && m.contours == 1 && inks::is_solid_shape(&FontDb::global().outline_uncached(&m.face, m.gid)))
}

/// How many letters each font fits ([`super::face_votes`]).
pub(super) struct Votes {
    of: HashMap<u32, (usize, f64)>,
    /// The font that most letters fit: none when every shape is a solid one.
    most: Option<u32>,
}

impl Votes {
    pub(super) fn new(votes: &[FaceVote]) -> Self {
        let mut out = Votes { of: votes.iter().map(|(face, count, distance)| (*face, (*count, *distance))).collect(), most: None };
        out.most = votes.iter().map(|(face, ..)| *face).min_by(|a, b| out.order(*a, *b));
        out
    }

    /// The order fonts are taken in: the one that more letters fit, then the one whose glyphs lie
    /// closer to those letters in all.
    fn order(&self, a: u32, b: u32) -> Ordering {
        let of = |face: u32| self.of.get(&face).copied().unwrap_or((0, f64::INFINITY));
        let ((more_a, apart_a), (more_b, apart_b)) = (of(a), of(b));
        more_b.cmp(&more_a).then(apart_a.total_cmp(&apart_b))
    }

    /// How many letters fit the face with id `face`.
    fn letters(&self, face: u32) -> usize {
        self.of.get(&face).map_or(0, |(letters, _)| *letters)
    }

    /// The font of `matches` taken first, the first of them where fonts come level.
    fn first<'m>(&self, matches: impl Iterator<Item = &'m GlyphMatch>) -> Option<u32> {
        matches.map(|m| m.face.id()).min_by(|a, b| self.order(*a, *b))
    }

    /// The fonts of `matches` in the order they are taken, and as they come where fonts come level.
    fn ranked(&self, matches: &[GlyphMatch]) -> Vec<u32> {
        let mut seen = HashSet::new();
        let mut faces: Vec<u32> = matches.iter().map(|m| m.face.id()).filter(|face| seen.insert(*face)).collect();
        faces.sort_by(|a, b| self.order(*a, *b));
        faces
    }
}

/// The scripts besides Latin that the shapes show: those of a letter that no character of another
/// script, and no sign, fits. A solid shape shows none.
#[derive(Default)]
pub(super) struct Scripts(HashSet<Script>);

impl Scripts {
    pub(super) fn new(found: &[Vec<Vec<GlyphMatch>>]) -> Self {
        let only = |matches: &Vec<GlyphMatch>| {
            let first = matches.first()?.ch.script();
            let named = !matches!(first, Script::Latin | Script::Common | Script::Inherited | Script::Unknown);
            (named && matches.iter().all(|m| m.ch.script() == first && !is_combining_mark(m.ch)) && !is_solid(matches)).then_some(first)
        };
        Scripts(found.iter().flatten().filter_map(only).collect())
    }

    /// How unusual character `c` is beside the others: 0 for a letter or a digit of Basic Latin and a
    /// letter of a script the shapes show, 1 for another character of Basic Latin, and 2 for the rest.
    fn rareness(&self, c: char) -> u8 {
        if c.is_ascii_alphanumeric() || self.0.contains(&c.script()) {
            0
        } else if c.is_ascii() {
            1
        } else {
            2
        }
    }

    /// The distance that the rareness of `c` counts as: at most half of `slack`.
    fn distance(&self, c: char, slack: f64) -> f64 {
        f64::from(self.rareness(c)) * slack * 0.25
    }
}

/// What the glyphs of a command's shapes are chosen by.
#[derive(Clone, Copy)]
pub(super) struct Choice<'a> {
    pub(super) votes: &'a Votes,
    pub(super) scripts: &'a Scripts,
}

impl Choice<'_> {
    /// How far glyph `m` in its own pose is from starting a line, as the sum of the squared distances: what its
    /// fit leaves over, its rareness, and a turn from upright.
    fn start_cost(&self, m: &GlyphMatch, slack: f64) -> f64 {
        sum_of_squares([m.pose_residual, self.scripts.distance(m.ch, slack), slack * (1.0 - m.angle.cos())])
    }

    /// The same for glyph `m` on `line`, which another glyph starts: its differences from the line's size,
    /// turn and baseline take the place of the turn from upright.
    fn next_cost(&self, line: &Track, m: &GlyphMatch) -> f64 {
        let above = (m.origin - line.origin).cross(line.dir) / line.size;
        let (size, turn) = (m.scale / line.scale - 1.0, angle_apart(m.angle, line.angle));
        sum_of_squares([m.pose_residual, self.scripts.distance(m.ch, line.slack), size, turn, above])
    }

    /// Of `poses`, the closest one that continues `line`.
    fn next<'m>(&self, line: &Track, poses: &'m [GlyphMatch]) -> Option<&'m GlyphMatch> {
        let costs = poses.iter().filter(|m| line.takes(m)).map(|m| (self.next_cost(line, m), m));
        costs.min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, m)| m)
    }

    /// The closest line that `shapes` make: the pose of each. The line takes its size and turn from them as
    /// [`Fit`] does. The turn of its first glyph is at most `slack` from `turn` when one is given.
    fn closest_line<'m>(&self, shapes: &'m [Posed], turn: Option<f64>, slack: f64) -> Option<Vec<&'m GlyphMatch>> {
        let (first, rest) = shapes.split_first()?;
        let mut closest: Option<(f64, Vec<&GlyphMatch>)> = None;
        let starts = |m: &&GlyphMatch| !is_combining_mark(m.ch) && turn.is_none_or(|turn| angle_apart(m.angle, turn) <= slack);
        for m in first.poses.iter().filter(starts) {
            let least = closest.as_ref().map_or(f64::INFINITY, |(cost, _)| *cost);
            let cost = self.start_cost(m, slack);
            if cost >= least {
                continue;
            }
            // The ways to read the shapes up to each one.
            let mut steps = vec![vec![Way { glyph: m, before: 0, cost, line: Track::new(m, slack) }]];
            for (last, next) in shapes.iter().zip(rest) {
                let ways = steps.last().map(|ways| self.ways_on(ways, last, next, least)).unwrap_or_default();
                if ways.is_empty() {
                    break;
                }
                steps.push(ways);
            }
            if steps.len() == shapes.len()
                && let Some(way) = steps.last().and_then(|ways| ways.first())
            {
                closest = Some((way.cost, cheapest_glyphs(&steps)));
            }
        }
        closest.map(|(_, glyphs)| glyphs)
    }

    /// The ways to go on from `ways`, which end with shape `last`, with a pose of shape `next`, which cost
    /// less than `least`. The cheapest way comes first. A dearer one is kept when the glyph after it can
    /// start farther back than after every cheaper one, and up to [`MAX_WAYS`] of them when their lines differ
    /// in size, turn or baseline from those of the cheaper ones.
    fn ways_on<'m>(&self, ways: &[Way<'m>], last: &Posed, next: &'m Posed, least: f64) -> Vec<Way<'m>> {
        let next = next.poses.iter().flat_map(|m| {
            let goes_on = move |way: &Way| way.line.takes(m) && (is_combining_mark(m.ch) || next.is_past(last, &way.line));
            ways.iter().enumerate().filter_map(move |(before, way)| {
                let cost = goes_on(way).then(|| way.cost + self.next_cost(&way.line, m)).filter(|cost| *cost < least)?;
                Some(Way { glyph: m, before, cost, line: way.line.after(m) })
            })
        });
        let mut next: Vec<Way> = next.collect();
        next.sort_by(|a, b| a.cost.total_cmp(&b.cost));
        let mut kept: Vec<Way> = vec![];
        let mut back = f64::INFINITY;
        for way in next {
            let earliest = way.line.earliest();
            let differs = || kept.len() < MAX_WAYS && !kept.iter().any(|k| k.line.earliest() <= earliest && k.line.lies_like(&way.line));
            if earliest < back || differs() {
                back = back.min(earliest);
                kept.push(way);
            }
        }
        kept
    }

    /// The glyph of `matches` that shape `part` is at the start of a line: none when it matches only
    /// combining marks. An exact match keeps the order of its matches. A solid shape is an upright
    /// glyph before a turned one, then a usual character before a rare one, and then the closest in the
    /// font most letters fit.
    fn first_glyph<'m>(&self, part: &Part, matches: &[&'m GlyphMatch]) -> Option<&'m GlyphMatch> {
        let characters = || matches.iter().copied().filter(|m| !is_combining_mark(m.ch));
        let closer = |a: &GlyphMatch, b: &GlyphMatch| self.start_cost(a, part.slack).total_cmp(&self.start_cost(b, part.slack));
        if part.solid {
            let likely = |m: &GlyphMatch| (angle_apart(m.angle, 0.0) > part.slack, self.scripts.rareness(m.ch) > 0);
            return characters().min_by(|a, b| {
                let font = || self.votes.order(a.face.id(), b.face.id());
                likely(a).cmp(&likely(b)).then_with(font).then_with(|| closer(a, b))
            });
        }
        let face = self.votes.first(characters())?;
        let mut own = characters().filter(|m| m.face.id() == face);
        if part.is_near() { own.min_by(|a, b| closer(a, b)) } else { own.next() }
    }
}

fn sum_of_squares<const N: usize>(distances: [f64; N]) -> f64 {
    distances.iter().map(|d| d * d).sum()
}

/// The glyph of each shape on the first way of the last of `steps`, which holds the ways up to each shape.
fn cheapest_glyphs<'m>(steps: &[Vec<Way<'m>>]) -> Vec<&'m GlyphMatch> {
    let mut at = 0;
    let back = steps.iter().rev().filter_map(|ways| {
        let way = ways.get(at)?;
        at = way.before;
        Some(way.glyph)
    });
    let mut glyphs: Vec<_> = back.collect();
    glyphs.reverse();
    glyphs
}

/// A way to read the first shapes of a line.
struct Way<'m> {
    /// The glyph of the last of these shapes.
    glyph: &'m GlyphMatch,
    /// The place of the way that it goes on from, among those up to the shape before.
    before: usize,
    /// The sum of the costs of the glyphs ([`Choice::start_cost`], [`Choice::next_cost`]).
    cost: f64,
    /// The line of the glyphs.
    line: Track,
}

/// A shape of a line that is read again, with its glyphs in one font.
struct Posed {
    /// The center of a solid shape: none for a letter, and for a part of a compound path.
    middle: Option<Point>,
    /// Each glyph in every pose it fits.
    poses: Vec<GlyphMatch>,
}

impl Posed {
    /// Can the shape come after shape `last` on `line`? The center of a bar or a dot lies farther along the
    /// line than that of a bar or a dot before it.
    fn is_past(&self, last: &Posed, line: &Track) -> bool {
        match (last.middle, self.middle) {
            (Some(from), Some(to)) => (to - from).dot(line.dir) > line.size * 0.05,
            _ => true,
        }
    }
}

/// A shape, or the part of one that is one glyph, and the glyphs it matches.
#[derive(Clone, Copy)]
pub(super) struct Part<'a> {
    pc: &'a Piece,
    matches: &'a [GlyphMatch],
    /// Where the glyphs of one font are looked up for the whole shape: nowhere for a part of it.
    indexes: &'a [RetypeIndex],
    tolerance: f64,
    /// The tolerance of the line that the part starts.
    slack: f64,
    choice: Choice<'a>,
    /// [`is_solid`].
    solid: bool,
}

impl<'a> Part<'a> {
    pub(super) fn new(pc: &'a Piece, matches: &'a [GlyphMatch], indexes: &'a [RetypeIndex], tolerance: f64, slack: f64, choice: Choice<'a>) -> Self {
        Self { pc, matches, indexes, tolerance, slack, choice, solid: is_solid(matches) }
    }

    /// Does the part match its glyphs only nearly?
    fn is_near(&self) -> bool {
        self.matches.iter().all(|m| !m.exact)
    }

    /// Is the part compared with the glyphs of the face with id `face` alone? Its matches in all faces
    /// hold at most [`MAX_CANDIDATES`] of one face, and none of it when the glyphs of other faces lie
    /// closer in proportion. In these two cases a near-matched shape is.
    fn is_looked_up_in(&self, face: u32) -> bool {
        self.is_near() && !(1..MAX_CANDIDATES).contains(&self.matches.iter().filter(|m| m.face.id() == face).count())
    }

    /// Do the part's matches in all faces hold its glyphs of the face with id `face`, and all of them?
    fn knows(&self, face: u32) -> bool {
        !self.is_looked_up_in(face) && self.matches.iter().any(|m| m.face.id() == face)
    }

    /// The glyphs of the face with id `face` that the part matches: those among its matches in all faces,
    /// then the others that the comparison with that face alone finds ([`Self::is_looked_up_in`]).
    fn in_face(&self, face: u32) -> Vec<GlyphMatch> {
        let mut found: Vec<GlyphMatch> = self.matches.iter().filter(|m| m.face.id() == face).cloned().collect();
        if self.is_looked_up_in(face) {
            let mut seen: HashSet<(u32, char)> = found.iter().map(|m| (m.gid, m.ch)).collect();
            let alone = near_in_face(self.pc, self.indexes, self.tolerance, face, MAX_FACE_CANDIDATES);
            found.extend(alone.into_iter().filter(|m| seen.insert((m.gid, m.ch))));
        }
        found
    }

    /// Does an index lack the comparisons to find the part's glyphs in the face with id `face` alone
    /// ([`Self::is_looked_up_in`])? It has none left, and it holds glyphs of that face in the shape's
    /// proportion.
    fn is_cut_short_in(&self, face: u32) -> bool {
        let cut_short = |ix: &RetypeIndex| is_spent(ix) && ix.has_near_candidates_in(&self.pc.path, face);
        self.tolerance > 0.0 && self.is_looked_up_in(face) && self.indexes.iter().any(cut_short)
    }

    /// The font most letters fit, when the part is a solid shape whose matches hold no glyph of that font or can
    /// leave some of them out ([`Self::is_looked_up_in`]). The part is looked up in it to start a line.
    fn left_out(&self) -> Option<u32> {
        self.choice.votes.most.filter(|face| self.solid && self.is_looked_up_in(*face))
    }

    /// Is the part kept from starting a line in the font most letters fit for lack of comparisons? `line` is the line
    /// that [`Held::start`] starts with it, if any.
    fn starts_cut_short(&self, line: Option<&Line>) -> bool {
        self.left_out().is_some_and(|face| line.is_none_or(|l| l.face.id() != face) && self.is_cut_short_in(face))
    }

    /// The other character the part is, when it is on a line as a combining mark: one of `own`, its
    /// glyphs in the mark's font, else one in the font most letters fit of those the part is another
    /// character in.
    fn beside_mark(&self, own: &[GlyphMatch]) -> Option<GlyphMatch> {
        if let Some(m) = own.iter().find(|m| !is_combining_mark(m.ch)) {
            return Some(m.clone());
        }
        let characters = || self.matches.iter().filter(|m| !is_combining_mark(m.ch));
        let face = self.choice.votes.first(characters())?;
        characters().find(|m| m.face.id() == face).cloned()
    }
}

/// A shape and the glyphs that it matches in each font it is compared with.
struct Compared<'a> {
    part: Part<'a>,
    /// By the id of a face, the glyphs of it that the part matches ([`Part::in_face`]).
    found: HashMap<u32, Vec<GlyphMatch>>,
}

impl<'a> Compared<'a> {
    fn new(part: Part<'a>) -> Self {
        Self { part, found: HashMap::new() }
    }

    /// The glyphs of the face with id `face` that the part matches. They are looked up once.
    fn in_face(&mut self, face: u32) -> &[GlyphMatch] {
        self.found.entry(face).or_insert_with(|| self.part.in_face(face))
    }

    /// [`Self::in_face`], each glyph in every pose it fits.
    fn poses_in(&mut self, face: u32) -> Vec<GlyphMatch> {
        self.in_face(face).iter().flat_map(|m| m.poses()).collect()
    }

    /// The part with its [poses](Self::poses_in) in the face with id `face`.
    fn posed_in(&mut self, face: u32) -> Posed {
        // A part of a compound path has the outline of the whole path.
        let is_whole = !self.part.indexes.is_empty();
        let middle = (self.part.solid && is_whole).then(|| self.part.pc.path.bounding_box().center());
        Posed { middle, poses: self.poses_in(face) }
    }

    /// Can this letter's line be read again in the face with id `face`? As many letters fit that font as the
    /// first one by the votes of those the letter matches, or the letter fits it closer than that first one,
    /// by more than [`CLOSER_FIT`] of the tolerance.
    fn is_read_in(&mut self, face: u32) -> bool {
        let part = self.part;
        let votes = part.choice.votes;
        let voted = votes.first(part.matches.iter());
        if voted.is_none_or(|voted| voted == face || votes.letters(voted) <= votes.letters(face)) {
            return true;
        }
        let leftover = closest_fit(part.matches.iter().filter(|m| Some(m.face.id()) == voted));
        closest_fit(self.in_face(face).iter()) < leftover - part.slack * CLOSER_FIT
    }
}

/// The least leftover distance of `matches` over the poses they fit.
fn closest_fit<'m>(matches: impl Iterator<Item = &'m GlyphMatch>) -> f64 {
    matches.flat_map(GlyphMatch::poses).map(|m| m.residual).fold(f64::INFINITY, f64::min)
}

/// The lines that shapes make, read in the order they are [added](Self::add) in.
#[derive(Default)]
pub(super) struct Reading<'a> {
    pub(super) lines: Vec<Line>,
    /// The shapes of each of `lines`, one for each glyph.
    parts: Vec<Vec<Part<'a>>>,
    /// The places in `lines` of those that stand beside the line before them as the letters of one word do
    /// ([`Line::beside`]), although their first shape started a line.
    pub(super) beside: Vec<usize>,
    /// The places in `lines` of those whose first shape comes right after the shapes of the line before them.
    after: Vec<usize>,
    /// Did the last line start right after the line before it, and not both with an exact match?
    follows: bool,
    /// The shapes that become no glyph of a line.
    pub(super) unmatched: Vec<NodeId>,
    /// Did a lack of comparisons keep a shape off a line, or from starting one in the font most letters fit?
    pub(super) truncated: bool,
    pub(super) held: Held<'a>,
    /// Can the next shape continue the last line?
    open: bool,
}

impl<'a> Reading<'a> {
    /// Puts `part` on the last line when it continues the line, and starts a line with it otherwise.
    pub(super) fn add(&mut self, part: Part<'a>) {
        let mut kept_off = self.join(Compared::new(part), false);
        if kept_off.is_some() && self.turn_back() {
            kept_off = kept_off.and_then(|next| self.join(next, false));
        }
        if let Some(first) = kept_off {
            self.start(first, self.open);
        }
        if self.held.parts.len() > MAX_HELD {
            self.turn_back();
        }
        if self.held.parts.len() > MAX_HELD {
            self.held.settle();
        }
    }

    /// Ends the last line with shape `id`, which matches no glyph: it stays as it is.
    pub(super) fn leave(&mut self, id: NodeId) {
        self.end_line();
        self.unmatched.push(id);
    }

    /// The last line is complete: the next shape starts another one.
    pub(super) fn end_line(&mut self) {
        self.turn_back();
        self.held.settle();
        self.complete();
        self.open = false;
    }

    /// Puts shape `next` on the last line when it continues the line, at the line's turn when `keeps_turn`.
    /// The shape when it does not.
    fn join(&mut self, next: Compared<'a>, keeps_turn: bool) -> Option<Compared<'a>> {
        let Some(l) = self.lines.last_mut().filter(|_| self.open) else { return Some(next) };
        let part = next.part;
        let kept_off = self.held.join(l, next, keeps_turn);
        self.truncated |= kept_off.is_some() && self.held.is_cut_short(l, &part);
        if kept_off.is_none()
            && let Some(parts) = self.parts.last_mut()
        {
            parts.push(part);
        }
        kept_off
    }

    /// No shape joins the last line after this: keeps it in [`Self::beside`] when it stands so.
    fn complete(&mut self) {
        if std::mem::take(&mut self.follows)
            && let [before @ .., last, next] = self.lines.as_slice()
            && self.beside.last() != Some(&(before.len() + 1))
            && last.beside(next, next.slack)
        {
            self.beside.push(before.len() + 1);
        }
    }

    /// Starts a line with shape `first`. No line starts with a combining mark, so a shape that matches
    /// nothing else stays an outline (a shape of several glyphs then is not whole type, see
    /// [`super::partial_lines`]), and the shape after it starts the next line. `follows` says that `first` comes
    /// right after the shapes of the last line.
    fn start(&mut self, first: Compared<'a>, follows: bool) {
        self.complete();
        let part = first.part;
        let line = self.held.start(first);
        self.truncated |= part.starts_cut_short(line.as_ref());
        // The tolerance does not hold between two exact matches ([`Track::holds`]).
        let before = self.lines.last().filter(|_| follows).zip(line.as_ref());
        self.follows = before.is_some_and(|(last, next)| !(last.fit.exact && next.fit.exact));
        // The first glyph can stand beside a shape that the line then goes on past.
        if self.follows && before.is_some_and(|(last, next)| last.beside(next, part.slack)) {
            self.beside.push(self.lines.len());
        }
        self.open = line.is_some();
        match line {
            Some(line) => {
                if follows {
                    self.after.push(self.lines.len());
                }
                self.lines.push(line);
                self.parts.push(vec![part]);
            }
            None => self.unmatched.push(part.pc.id),
        }
    }

    /// Sets each line again in the font that its letters fit better ([`Held::in_better_font`]), when type draws
    /// as much of the line there. The parts of a line that is taken apart there stand beside each other. The line right
    /// after it joins the last of them when all its shapes continue that one.
    pub(super) fn in_better_fonts(&mut self, system_layout: bool) {
        let beside: HashSet<usize> = std::mem::take(&mut self.beside).into_iter().collect();
        let after: HashSet<usize> = std::mem::take(&mut self.after).into_iter().collect();
        let read = std::mem::take(&mut self.lines).into_iter().zip(std::mem::take(&mut self.parts));
        // Is the last line the end of one that was taken apart, in the other font?
        let mut goes_on = false;
        for (k, (l, parts)) in read.enumerate() {
            if goes_on
                && after.contains(&k)
                && let Some(last) = self.lines.last_mut()
            {
                if let Some(longer) = self.held.longer(last, &parts) {
                    *last = longer;
                    continue;
                }
                self.truncated |= parts.iter().any(|p| p.is_cut_short_in(last.face.id()) && may_reach(last, p.pc));
            }
            let (others, cut_short) = self.held.in_better_font(&l, &parts);
            self.truncated |= cut_short;
            let mut from = 0;
            let all_drawn = others.iter().all(|other| {
                let to = from + other.pieces.len();
                let own = l.part(std::mem::replace(&mut from, to), to);
                own.is_some_and(|own| draws_as_far(other, &own, system_layout))
            });
            if beside.contains(&k) {
                self.beside.push(self.lines.len());
            }
            if others.is_empty() || !all_drawn {
                goes_on = false;
                self.lines.push(l);
                continue;
            }
            goes_on = others.len() > 1 && others.last().is_some_and(|last| last.face.id() != l.face.id());
            let first = self.lines.len();
            self.beside.extend((1..others.len()).map(|n| first + n));
            self.lines.extend(others);
        }
    }

    /// Takes the last line apart when it is turned and holds only solid shapes, the first of which started it
    /// upright: two bars on two rows fit the letters of a line that runs downward too. Each shape then
    /// continues the line before it at the turn of that line, or starts a line. The first of them starts a line
    /// again, which follows the line before it as the line taken apart did. Whether it did.
    fn turn_back(&mut self) -> bool {
        if !self.lines.last().is_some_and(|l| self.held.is_turned(l)) {
            return false;
        }
        self.lines.pop();
        self.parts.pop();
        self.beside.retain(|k| *k < self.lines.len());
        self.after.retain(|k| *k < self.lines.len());
        let mut follows = std::mem::take(&mut self.follows);
        self.open = false;
        for next in std::mem::take(&mut self.held.parts) {
            if let Some(first) = self.join(next, true) {
                self.start(first, follows || self.open);
            }
            follows = false;
        }
        true
    }
}

/// The shapes of the last line while no letter has settled which glyphs they are.
#[derive(Default)]
pub(super) struct Held<'a> {
    parts: Vec<Compared<'a>>,
    /// Was the first of them upright when it started the line?
    upright: bool,
    pub(super) others: Others,
}

/// The other glyphs that shapes of any line can be. They are kept by the glyph that the shape is on its
/// line, since the parts of a compound path share its id.
#[derive(Default)]
pub(super) struct Others {
    /// The other character that a shape, which is on its line as a combining mark, becomes should a split
    /// leave it first on a line ([`super::verified`]).
    pub(super) spacing: HashMap<PartKey, GlyphMatch>,
    /// The glyphs of the line's font that fit a shape at the same size and turn as its glyph, and set it
    /// or the glyph after it in another place ([`signs::read`](super::signs::read)).
    pub(super) signs: HashMap<PartKey, Vec<GlyphMatch>>,
}

impl<'a> Held<'a> {
    /// Puts shape `next` on the last line `l` when it continues the line: in the line's font, or, while the
    /// line is not settled, in the first of its [other fonts](Self::other_faces) that they make a line in,
    /// at the line's turn when `keeps_turn`. The shape when it does not. An exact match takes its first
    /// glyph that fits the line ([`super::join`]), unless the shapes that are not settled include a
    /// near-matched one. A line that is read again is settled unless it holds only solid shapes.
    fn join(&mut self, l: &mut Line, mut next: Compared<'a>, keeps_turn: bool) -> Option<Compared<'a>> {
        let part = next.part;
        if !part.is_near() && !self.parts.iter().any(|p| p.part.is_near()) {
            let voted = part.choice.votes.first(part.matches.iter());
            let own: Vec<GlyphMatch> = part.matches.iter().filter(|m| Some(m.face.id()) == voted).cloned().collect();
            if !super::join(l, part.pc, &own) {
                return Some(next);
            }
            // The second glyph of a line can change the first one.
            if let ([m, _], Some(first)) = (l.matches.as_slice(), self.parts.first()) {
                self.others.keep_signs(&first.part, m, &[]);
            }
            self.settle();
            if let Some(m) = l.matches.last() {
                self.keep_beside(&part, m, &own);
            }
            return None;
        }
        if !l.paints_like(part.pc) {
            return Some(next);
        }
        let face = l.face.id();
        if self.parts.is_empty() {
            let poses = next.poses_in(face);
            let Some(m) = part.choice.next(&l.track(), &poses) else { return Some(next) };
            l.push(part.pc.id, m);
            self.keep_beside(&part, m, &poses);
            return None;
        }
        let joins = self.read_again(l, &mut next, face, keeps_turn)
            || self.other_faces(face, &part).into_iter().any(|face| self.read_again(l, &mut next, face, keeps_turn));
        if !joins {
            return Some(next);
        }
        self.parts.push(next);
        if self.parts.iter().any(|p| !p.part.solid) {
            self.settle();
        }
        None
    }

    /// The fonts besides `face`, that of the line, in which its shapes are read again with `part`: those
    /// `part` matches, in the order of the votes, and at most [`MAX_OTHER_FACES`]. Only the first of them
    /// takes comparisons. The others are fonts whose glyphs every shape already has ([`Part::knows`]).
    fn other_faces(&self, face: u32, part: &Part) -> Vec<u32> {
        let is_known = |f: u32| part.knows(f) && self.parts.iter().all(|p| p.part.knows(f));
        let ranked = part.choice.votes.ranked(part.matches).into_iter().enumerate();
        ranked.filter(|(k, f)| *f != face && (*k == 0 || is_known(*f))).map(|(_, f)| f).take(MAX_OTHER_FACES).collect()
    }

    /// Does `part` stay off line `l` ([`Self::join`]) for lack of comparisons? The lookup of `part` or
    /// a held shape runs short in the line's font, and `part` may reach the line. While shapes are held,
    /// a lookup in the line's font or the first font `part` matches by the votes also counts if the first
    /// held shape may precede a glyph that `part` matches in that font.
    fn is_cut_short(&self, l: &Line, part: &Part) -> bool {
        if !l.paints_like(part.pc) {
            return false;
        }
        let face = l.face.id();
        let cut_short = |face: u32| part.is_cut_short_in(face) || self.parts.iter().any(|p| p.part.is_cut_short_in(face));
        let follows = |face: u32| {
            self.parts.first().is_some_and(|first| {
                part.matches
                    .iter()
                    .filter(|m| m.face.id() == face)
                    .flat_map(GlyphMatch::poses)
                    .any(|pose| reposed(l, part.pc.id, &pose).may_follow(first.part.pc))
            })
        };
        (cut_short(face) && (may_reach(l, part.pc) || follows(face)))
            || (!self.parts.is_empty()
                && part.choice.votes.first(part.matches.iter()).is_some_and(|voted| voted != face && cut_short(voted) && follows(voted)))
    }

    /// Starts a line with shape `first`: none when it matches only combining marks.
    fn start(&mut self, mut first: Compared<'a>) -> Option<Line> {
        self.settle();
        let part = first.part;
        let looked_up = part.left_out();
        let found: &[GlyphMatch] = match looked_up {
            Some(face) => first.in_face(face),
            None => &[],
        };
        // `found` holds the part's matches in that font too.
        let others = part.matches.iter().filter(|m| Some(m.face.id()) != looked_up);
        let matches: Vec<&GlyphMatch> = others.chain(found).collect();
        let m = part.choice.first_glyph(&part, &matches)?;
        let own: Vec<GlyphMatch> = matches.iter().copied().filter(|c| c.face.id() == m.face.id()).cloned().collect();
        self.others.keep_signs(&part, m, &own);
        let line = new_line(part.pc, m, own, part.slack);
        self.upright = angle_apart(m.angle, 0.0) <= part.slack;
        self.parts.push(first);
        Some(line)
    }

    /// Do the shapes turn line `l`, which the first of them started upright? A letter settles the line, so they
    /// are solid shapes.
    fn is_turned(&self, l: &Line) -> bool {
        self.upright && !self.parts.is_empty() && angle_apart(l.angle, 0.0) > l.slack
    }

    /// No shape of the last line becomes another glyph after this.
    fn settle(&mut self) {
        self.parts.clear();
    }

    /// Makes `l` the closest line that its shapes and `next` make in the face with id `face`, at the turn of
    /// `l` when `keeps_turn`. Whether they make one. The letter among them, `next` if it is one, decides
    /// whether they are read in that font ([`Compared::is_read_in`]).
    fn read_again(&mut self, l: &mut Line, next: &mut Compared<'a>, face: u32, keeps_turn: bool) -> bool {
        // When `next` matches no glyph of that face, the shapes of the line are not compared with it.
        if next.in_face(face).is_empty() {
            return false;
        }
        let letter = if next.part.solid { self.parts.iter_mut().find(|p| !p.part.solid) } else { Some(&mut *next) };
        if letter.is_some_and(|letter| !letter.is_read_in(face)) {
            return false;
        }
        let mut shapes: Vec<Posed> = self.parts.iter_mut().map(|p| p.posed_in(face)).collect();
        shapes.push(next.posed_in(face));
        let parts: Vec<_> = self.parts.iter().map(|p| p.part).chain([next.part]).collect();
        let Some(line) = self.line_of(l, &parts, &shapes, keeps_turn) else { return false };
        *l = line;
        true
    }

    /// The closest line that `parts` make, whose glyphs in one font `shapes` lists, at the turn of `l` when
    /// `keeps_turn`. It has the group, paint and transparency of `l`.
    fn line_of(&mut self, l: &Line, parts: &[Part], shapes: &[Posed], keeps_turn: bool) -> Option<Line> {
        let glyphs = parts.last()?.choice.closest_line(shapes, keeps_turn.then_some(l.angle), l.slack)?;
        let mut placed = parts.iter().zip(glyphs.iter().copied());
        let (first, m) = placed.next()?;
        let mut line = reposed(l, first.pc.id, m);
        for (p, m) in placed {
            line.push(p.pc.id, m);
        }
        for ((p, m), own) in parts.iter().zip(glyphs).zip(shapes) {
            self.keep_beside(p, m, &own.poses);
        }
        Some(line)
    }

    /// The line of `l`'s shapes `parts` in the font that they fit better than that of `l`, if there is one
    /// ([`better_face`]) and they make a line in it at the turn of `l`. Shapes that fit no glyph of that font are on
    /// lines of their own in the font of `l` ([`Self::lines_of`]). Also returns whether there is none for lack of
    /// comparisons.
    fn in_better_font(&mut self, l: &Line, parts: &[Part<'a>]) -> (Vec<Line>, bool) {
        let Some(face) = better_face(l.face.id(), parts) else { return (vec![], false) };
        let shapes: Vec<Posed> = parts.iter().map(|p| Compared::new(*p).posed_in(face)).collect();
        // A shape without a glyph in that font may have one that there are no comparisons left to find.
        let unknown = parts.iter().zip(&shapes).any(|(p, shape)| shape.poses.is_empty() && p.is_cut_short_in(face));
        let lines = if unknown { None } else { self.lines_of(l, parts, &shapes) };
        let cut_short = lines.is_none() && parts.iter().any(|p| p.is_cut_short_in(face));
        (lines.unwrap_or_default(), cut_short)
    }

    /// The lines that `parts`, the shapes of line `l`, make at its turn: those in a row that have glyphs in `shapes`, which
    /// lists the glyphs of one font, a line in that font, and the others between them a line in the font of `l`. A
    /// combining mark of `l` is on one line with the glyph before it: in the other font only when both have glyphs there.
    fn lines_of(&mut self, l: &Line, parts: &[Part], shapes: &[Posed]) -> Option<Vec<Line>> {
        // Of each glyph, whether it is a mark, and whether its shape has a glyph in the other font.
        let glyphs: Vec<(bool, bool)> = l.matches.iter().zip(shapes).map(|(m, shape)| (is_combining_mark(m.ch), !shape.poses.is_empty())).collect();
        let with_marks = glyphs.chunk_by(|_, next| next.0);
        let fits: Vec<bool> = with_marks.flat_map(|set| std::iter::repeat_n(set.iter().all(|(_, fits)| *fits), set.len())).collect();
        let mut lines = vec![];
        let mut from = 0;
        for run in fits.chunk_by(|a, b| a == b) {
            let to = from + run.len();
            let in_other = run.first() == Some(&true);
            lines.push(if in_other { self.line_of(l, parts.get(from..to)?, shapes.get(from..to)?, true)? } else { l.part(from, to)? });
            from = to;
        }
        Some(lines)
    }

    /// Line `last` with the shapes `parts` after its last glyph: none when one of them does not continue it nearly.
    fn longer(&mut self, last: &Line, parts: &[Part<'a>]) -> Option<Line> {
        let mut line = last.clone();
        for part in parts {
            if !part.is_near() || !line.paints_like(part.pc) {
                return None;
            }
            let poses = Compared::new(*part).poses_in(line.face.id());
            let m = part.choice.next(&line.track(), &poses)?;
            line.push(part.pc.id, m);
            self.keep_beside(part, m, &poses);
        }
        Some(line)
    }

    /// Keeps the other glyphs that `part` can be, which is on a line as glyph `m`: the other character, when
    /// `m` is a combining mark, and the signs drawn like `m`. `own` are its glyphs in the font of `m`.
    fn keep_beside(&mut self, part: &Part, m: &GlyphMatch, own: &[GlyphMatch]) {
        if is_combining_mark(m.ch)
            && let Some(other) = part.beside_mark(own)
        {
            self.others.spacing.insert(part_key(part.pc.id, m), other);
        }
        self.others.keep_signs(part, m, own);
    }
}

impl Others {
    /// Keeps the [signs](Self::signs) that `part` can be in place of glyph `m`, from its matches and `own`, its
    /// glyphs in the font of `m`.
    fn keep_signs(&mut self, part: &Part, m: &GlyphMatch, own: &[GlyphMatch]) {
        let mut seen = HashSet::from([m.gid]);
        let of_font = part.matches.iter().chain(own).filter(|o| o.face.id() == m.face.id());
        let signs: Vec<GlyphMatch> = of_font.filter_map(|o| o.poses().find(|o| is_sign_like(o, m))).filter(|o| seen.insert(o.gid)).collect();
        if !signs.is_empty() {
            self.signs.insert(part_key(part.pc.id, m), signs);
        }
    }
}

/// Does glyph `o` fit a shape at the size, the turn and the baseline that glyph `m` of the same font fits it at, and
/// start or end more than 1% of the type size away from it? The layout check allows that much
/// ([`super::first_mismatch_in`]).
fn is_sign_like(o: &GlyphMatch, m: &GlyphMatch) -> bool {
    let (dir, size) = (Vec2::from_angle(m.angle), m.scale * m.face.units_per_em());
    let start = o.origin - m.origin;
    let end = start + dir * ((m.face.advance(o.gid) - m.face.advance(m.gid)) * m.scale);
    o.gid != m.gid
        && !is_combining_mark(o.ch)
        && !is_combining_mark(m.ch)
        && (o.scale - m.scale).abs() <= m.scale * 1e-6
        && angle_apart(o.angle, m.angle) <= 1e-6
        && start.cross(dir).abs() <= size * 0.01
        && start.dot(dir).abs().max(end.dot(dir).abs()) > size * 0.01
}

/// The font that the letters among `parts`, the shapes of a line in the font `face`, fit better than that one, when the
/// matches of another of the letters leave that font out. More than half of the letters match it, and lie closer to its
/// glyphs in all than to those of `face`. Solid shapes and exact matches tell no such font.
fn better_face(face: u32, parts: &[Part]) -> Option<u32> {
    if parts.iter().any(|p| !p.is_near()) {
        return None;
    }
    let closest = |p: &Part, face: u32| p.matches.iter().filter(|m| m.face.id() == face).map(|m| m.residual).min_by(f64::total_cmp);
    let letters: Vec<&Part> = parts.iter().filter(|p| !p.solid).collect();
    let mut seen = HashSet::from([face]);
    let faces: Vec<u32> = letters.iter().flat_map(|p| p.matches).map(|m| m.face.id()).filter(|f| seen.insert(*f)).collect();
    let fits = faces.into_iter().filter_map(|f| {
        let both: Vec<(f64, f64)> = letters.iter().filter_map(|p| closest(p, f).zip(closest(p, face))).collect();
        let (other, own) = both.iter().fold((0.0, 0.0), |sum, (a, b)| (sum.0 + a, sum.1 + b));
        let left_out = || letters.iter().any(|p| closest(p, f).is_none());
        (both.len() * 2 > letters.len() && other < own && left_out()).then_some((both.len(), other, f))
    });
    fits.min_by(|a, b| b.0.cmp(&a.0).then(a.1.total_cmp(&b.1))).map(|(.., f)| f)
}

/// The size, turn and baseline that the glyphs of a line give it. The first glyph gives them when it is an exact match.
/// Else each is the mean over the glyphs, weighted by the square of how far their shapes spread: the smaller a shape is,
/// the less exactly it tells them. The line starts where its first glyph does. Combining marks, which a font can set off
/// the baseline, do not count.
#[derive(Clone, Copy)]
pub(super) struct Fit {
    first: Pose,
    exact: bool,
    /// How many glyphs count, and the sum of their weights.
    glyphs: usize,
    weight: f64,
    /// The sums of their sizes, of their turns as unit vectors and of their places from the first glyph, each
    /// times its weight.
    scale: f64,
    turn: Vec2,
    place: Vec2,
}

impl Fit {
    /// The fit of a line that holds glyph `m` alone.
    pub(super) fn new(m: &GlyphMatch) -> Self {
        let first = Pose { scale: m.scale, angle: m.angle, origin: m.origin };
        Fit { first, exact: m.exact, glyphs: 0, weight: 0.0, scale: 0.0, turn: Vec2::ZERO, place: Vec2::ZERO }.with(m)
    }

    /// The fit of a line that holds the glyphs `matches`, or none without any.
    pub(super) fn of(matches: &[GlyphMatch]) -> Option<Self> {
        let (first, rest) = matches.split_first()?;
        Some(rest.iter().fold(Fit::new(first), |fit, m| fit.with(m)))
    }

    /// How much glyph `m` counts: 0 when it does not.
    fn weight_of(&self, m: &GlyphMatch) -> f64 {
        let weight = m.spread * m.spread;
        if self.exact || is_combining_mark(m.ch) || !weight.is_finite() { 0.0 } else { weight }
    }

    /// The fit with glyph `m` on the line too.
    pub(super) fn with(self, m: &GlyphMatch) -> Self {
        let weight = self.weight_of(m);
        if weight <= 0.0 {
            return self;
        }
        Fit {
            glyphs: self.glyphs + 1,
            weight: self.weight + weight,
            scale: self.scale + m.scale * weight,
            turn: self.turn + Vec2::from_angle(m.angle) * weight,
            place: self.place + (m.origin - self.first.origin) * weight,
            ..self
        }
    }

    /// Does glyph `m` count more than all glyphs of the line together?
    fn is_outweighed_by(&self, m: &GlyphMatch) -> bool {
        self.weight_of(m) > self.weight
    }

    /// The size and turn of the line, and where it starts on its baseline.
    pub(super) fn pose(&self) -> Pose {
        // One glyph gives its own values, with no rounding.
        if self.glyphs < 2 {
            return self.first;
        }
        let angle = self.turn.y.atan2(self.turn.x);
        let dir = Vec2::from_angle(angle);
        let across = Vec2::new(-dir.y, dir.x);
        let off = self.place.dot(across) / self.weight;
        Pose { scale: self.scale / self.weight, angle, origin: self.first.origin + across * off }
    }
}

/// The font, size, turn and baseline of a line, and how far it reaches: what its next glyph is held
/// against.
#[derive(Clone, Copy)]
pub(super) struct Track {
    face: u32,
    size: f64,
    scale: f64,
    angle: f64,
    dir: Vec2,
    origin: Point,
    /// Where the last glyph starts, and where its advance ends.
    last: Point,
    end: Point,
    /// What the size, turn and baseline come from.
    fit: Fit,
    slack: f64,
}

impl Track {
    /// The line that glyph `m` starts, with near matches taken at tolerance `slack`.
    fn new(m: &GlyphMatch, slack: f64) -> Self {
        Self::fitted(Fit::new(m), m, slack)
    }

    /// The line with glyph `m` after its last one.
    fn after(&self, m: &GlyphMatch) -> Self {
        Self::fitted(self.fit.with(m), m, self.slack)
    }

    /// The line of fit `fit` that ends with glyph `m`.
    fn fitted(fit: Fit, m: &GlyphMatch, slack: f64) -> Self {
        let Pose { scale, angle, origin } = fit.pose();
        let dir = Vec2::from_angle(angle);
        Track {
            face: m.face.id(),
            size: scale * m.face.units_per_em(),
            scale,
            angle,
            dir,
            origin,
            last: m.origin,
            end: m.origin + dir * (m.face.advance(m.gid) * m.scale),
            fit,
            slack,
        }
    }

    /// How far point `p` lies along the line from its start.
    fn along(&self, p: Point) -> f64 {
        (p - self.origin).dot(self.dir)
    }

    /// The place along the line that the next glyph starts past: the line's end less a quarter em, or,
    /// for type tracked tighter than that, the last glyph's start (and more than rounding). The layout
    /// check decides whether the glyph fits there.
    fn earliest(&self) -> f64 {
        (self.along(self.end) - self.size * 0.25).min(self.along(self.last) + self.size * 1e-3)
    }

    /// Has glyph `m` the font, size, turn and baseline of the line? The type sets every glyph at the size
    /// and turn of the line ([`Fit`]). A near match, or an exact one after it, may differ from them by what the
    /// layout check allows ([`super::first_mismatch_in`]). A glyph that counts more than all before it together, as
    /// the letter after a bullet does, is held against the line with it, and so are the glyphs before it.
    fn fits(&self, m: &GlyphMatch) -> bool {
        if m.face.id() != self.face {
            return false;
        }
        if !self.fit.is_outweighed_by(m) {
            return self.holds(m);
        }
        let line = self.after(m);
        let turn = angle_apart(self.angle, line.angle);
        let height = (self.origin - line.origin).cross(line.dir).abs();
        line.holds(m) && height <= line.size * line.height_limit() && line.change(self.scale, turn) <= self.slack + 1e-9
    }

    /// Has the line the size, turn and baseline of `other`, which starts at the same place, but for a tenth of the
    /// tolerance?
    fn lies_like(&self, other: &Track) -> bool {
        let limit = self.slack * 0.1 + 1e-9;
        let height = (other.origin - self.origin).cross(self.dir).abs();
        height <= self.size * limit && self.change(other.scale, angle_apart(other.angle, self.angle)) <= limit
    }

    /// How far off the baseline a glyph may start, in ems.
    fn height_limit(&self) -> f64 {
        (0.01 + self.slack).min(0.05)
    }

    /// How far a glyph of size `scale`, turned by `turn` against the line, lies from itself when it is drawn at the
    /// line's size and turn.
    fn change(&self, scale: f64, turn: f64) -> f64 {
        let scale = self.scale / scale;
        let (sin, cos) = turn.sin_cos();
        (scale * cos - 1.0).hypot(scale * sin)
    }

    /// Has glyph `m`, of the line's font, the size, turn and baseline of the line as it is?
    fn holds(&self, m: &GlyphMatch) -> bool {
        let slack = if m.exact && self.fit.exact { 0.0 } else { self.slack };
        let turn = angle_apart(m.angle, self.angle);
        let height = (m.origin - self.origin).cross(self.dir).abs();
        if slack > 0.0 {
            // A font can set a combining mark off the baseline.
            let limit = if is_combining_mark(m.ch) { 0.05 } else { self.height_limit() };
            height <= self.size * limit && self.draws_within(m, turn, slack)
        } else {
            (m.scale - self.scale).abs() <= self.scale * 1e-4 && turn < 1e-5 && height < self.size * 0.05
        }
    }

    /// Does glyph `m`, turned by `turn` against the line, stay within `slack` of its shape when it is drawn
    /// at the line's size and turn? Its own leftover distance and the change of size and turn count
    /// together.
    fn draws_within(&self, m: &GlyphMatch, turn: f64, slack: f64) -> bool {
        let own = if m.exact { 0.0 } else { m.pose_residual };
        own.hypot(self.change(m.scale, turn)) <= slack + 1e-9
    }

    /// Does glyph `m` continue the line, as one that [fits](Self::fits) it and starts after the last one?
    pub(super) fn takes(&self, m: &GlyphMatch) -> bool {
        self.fits(m) && self.along(m.origin) > self.earliest()
    }
}

impl Line {
    /// What the next glyph of the line is held against.
    pub(super) fn track(&self) -> Track {
        let last = self.matches.last();
        Track {
            face: self.face.id(),
            size: self.size(),
            scale: self.scale,
            angle: self.angle,
            dir: self.dir(),
            origin: self.origin,
            last: last.map_or(self.origin, |m| m.origin),
            end: self.end,
            fit: self.fit,
            slack: self.slack,
        }
    }
}

#[cfg(test)]
#[path = "retype_reading_tests.rs"]
mod tests;
