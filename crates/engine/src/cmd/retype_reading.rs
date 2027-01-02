//! Which glyphs shapes become in a line when they match glyphs nearly
//! ([`RetypeIndex::near_matches`]).
//!
//! A bar is nearly an I, an l, a | or a dash in many fonts, at another size in each, so the letters
//! beside it tell which one it is. A shape becomes the glyph of its line's font that lies closest to
//! the line's size, turn and baseline, and starts a line of its own when none continues the line.
//! While a line holds only bars, dots and other solid shapes ([`inks::is_solid_shape`]), the next
//! letter can still change the line's font and every glyph on it. The size, turn and baseline of a line
//! are the means over its glyphs, in which a small mark counts little ([`Fit`]). A letter or a digit of Basic Latin
//! comes before the other characters that lie about as close. These rules are VectorCraft's own.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use kurbo::{Point, Vec2};
use unicode_script::{Script, UnicodeScript as _};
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
            (named && matches.iter().all(|m| m.ch.script() == first) && !is_solid(matches)).then_some(first)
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
pub(super) struct Choice<'a> {
    pub(super) votes: &'a Votes,
    pub(super) scripts: &'a Scripts,
}

impl Choice<'_> {
    /// How far glyph `m` is from starting a line, as the sum of the squared distances: what its fit
    /// leaves over, its rareness, and a turn from upright.
    fn start_cost(&self, m: &GlyphMatch, slack: f64) -> f64 {
        sum_of_squares([m.residual, self.scripts.distance(m.ch, slack), slack * (1.0 - m.angle.cos())])
    }

    /// The same for glyph `m` on `line`, which another glyph starts: its differences from the line's size,
    /// turn and baseline take the place of the turn from upright.
    fn next_cost(&self, line: &Track, m: &GlyphMatch) -> f64 {
        let above = (m.origin - line.origin).cross(line.dir) / line.size;
        let (size, turn) = (m.scale / line.scale - 1.0, angle_apart(m.angle, line.angle));
        sum_of_squares([m.residual, self.scripts.distance(m.ch, line.slack), size, turn, above])
    }

    /// Of `poses`, the closest one that continues `line`.
    fn next<'m>(&self, line: &Track, poses: &'m [GlyphMatch]) -> Option<&'m GlyphMatch> {
        let costs = poses.iter().filter(|m| line.takes(m)).map(|m| (self.next_cost(line, m), m));
        costs.min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, m)| m)
    }

    /// The closest line that shapes make whose poses in one font `shapes` lists: the pose of each. The
    /// line takes its size and turn from them as [`Fit`] does.
    fn closest_line<'m>(&self, shapes: &'m [Vec<GlyphMatch>], slack: f64) -> Option<Vec<&'m GlyphMatch>> {
        let (first, rest) = shapes.split_first()?;
        let mut closest: Option<Way> = None;
        for m in first.iter().filter(|m| !is_combining_mark(m.ch)) {
            let least = closest.as_ref().map_or(f64::INFINITY, |way| way.cost);
            let cost = self.start_cost(m, slack);
            let Some(line) = (cost < least).then(|| Track::new(m, slack)) else { continue };
            let ways = rest.iter().try_fold(vec![Way { glyphs: vec![m], cost, line }], |ways, poses| {
                let next = self.ways_on(&ways, poses, least);
                (!next.is_empty()).then_some(next)
            });
            closest = ways.and_then(|ways| ways.into_iter().next()).or(closest);
        }
        closest.map(|way| way.glyphs)
    }

    /// The ways to go on from `ways` with one of `poses`, those of the next shape, which cost less than
    /// `least`. The cheapest way comes first. A dearer one is kept only when the glyph after it can start
    /// farther back than after every cheaper one.
    fn ways_on<'m>(&self, ways: &[Way<'m>], poses: &'m [GlyphMatch], least: f64) -> Vec<Way<'m>> {
        let next = poses.iter().filter_map(|m| {
            let before = ways.iter().filter(|way| way.line.takes(m)).map(|way| (way.cost + self.next_cost(&way.line, m), way));
            let (cost, before) = before.min_by(|a, b| a.0.total_cmp(&b.0))?;
            (cost < least).then(|| (cost, before.line.after(m), before, m))
        });
        let mut next: Vec<_> = next.collect();
        next.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut back = f64::INFINITY;
        next.retain(|(_, line, ..)| {
            let earliest = line.earliest();
            let farther_back = earliest < back;
            back = back.min(earliest);
            farther_back
        });
        next.into_iter().map(|(cost, line, before, m)| Way { glyphs: before.glyphs.iter().copied().chain([m]).collect(), cost, line }).collect()
    }

    /// The glyph of `matches` that shape `part` is at the start of a line: none when it matches only
    /// combining marks. An exact match keeps the order of its matches. A solid shape is an upright
    /// glyph before a turned one and a usual character before a rare one, in the font most letters fit.
    fn first_glyph<'m>(&self, part: &Part, matches: &[&'m GlyphMatch], slack: f64) -> Option<&'m GlyphMatch> {
        let characters = || matches.iter().copied().filter(|m| !is_combining_mark(m.ch));
        let closer = |a: &GlyphMatch, b: &GlyphMatch| self.start_cost(a, slack).total_cmp(&self.start_cost(b, slack));
        if part.solid {
            let likely = |m: &GlyphMatch| (angle_apart(m.angle, 0.0) > slack, self.scripts.rareness(m.ch));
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

/// A way to read the first shapes of a line.
struct Way<'m> {
    /// The glyph of each shape.
    glyphs: Vec<&'m GlyphMatch>,
    /// The sum of the costs of the glyphs ([`Choice::start_cost`], [`Choice::next_cost`]).
    cost: f64,
    /// The line of the glyphs.
    line: Track,
}

/// A shape, or the part of one that is one glyph, and the glyphs it matches.
#[derive(Clone, Copy)]
pub(super) struct Part<'a> {
    pc: &'a Piece,
    matches: &'a [GlyphMatch],
    /// Where the glyphs of one font are looked up for the whole shape: nowhere for a part of it.
    indexes: &'a [RetypeIndex],
    tolerance: f64,
    /// [`is_solid`].
    solid: bool,
}

impl<'a> Part<'a> {
    pub(super) fn new(pc: &'a Piece, matches: &'a [GlyphMatch], indexes: &'a [RetypeIndex], tolerance: f64) -> Self {
        Self { pc, matches, indexes, tolerance, solid: is_solid(matches) }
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
    fn left_out(&self, votes: &Votes) -> Option<u32> {
        votes.most.filter(|face| self.solid && self.is_looked_up_in(*face))
    }

    /// Is the part kept from starting a line in the font most letters fit for lack of comparisons? `line` is the line
    /// that [`Held::start`] starts with it, if any.
    pub(super) fn starts_cut_short(&self, line: Option<&Line>, votes: &Votes) -> bool {
        self.left_out(votes).is_some_and(|face| line.is_none_or(|l| l.face.id() != face) && self.is_cut_short_in(face))
    }

    /// The other character the part is, when it is on a line as a combining mark: one of `own`, its
    /// glyphs in the mark's font, else one in the font most letters fit of those the part is another
    /// character in.
    fn beside_mark(&self, own: &[GlyphMatch], votes: &Votes) -> Option<GlyphMatch> {
        if let Some(m) = own.iter().find(|m| !is_combining_mark(m.ch)) {
            return Some(m.clone());
        }
        let characters = || self.matches.iter().filter(|m| !is_combining_mark(m.ch));
        let face = votes.first(characters())?;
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
}

/// The shapes of the last line while no letter has settled which glyphs they are.
#[derive(Default)]
pub(super) struct Held<'a> {
    parts: Vec<Compared<'a>>,
    /// The shape that [`Self::join`] last kept off a line. [`Self::start`] takes it with the glyphs it
    /// matches.
    kept_off: Option<Compared<'a>>,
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
    /// Puts `part` on the last line `l` when it continues the line: in the line's font, or, while the
    /// line is not settled, in the first of its [other fonts](Self::other_faces) that they make a line in.
    /// Whether it does. An exact match takes its first glyph that fits the line ([`super::join`]), unless
    /// the shapes that are not settled include a near-matched one. A line that is read again is settled
    /// unless it holds only solid shapes, at most [`MAX_HELD`] of them.
    pub(super) fn join(&mut self, l: &mut Line, part: Part<'a>, choice: &Choice) -> bool {
        self.kept_off = None;
        if !part.is_near() && !self.parts.iter().any(|p| p.part.is_near()) {
            let voted = choice.votes.first(part.matches.iter());
            let own: Vec<GlyphMatch> = part.matches.iter().filter(|m| Some(m.face.id()) == voted).cloned().collect();
            if !super::join(l, part.pc, &own) {
                return false;
            }
            // The second glyph of a line can change the first one.
            if let ([m, _], Some(first)) = (l.matches.as_slice(), self.parts.first()) {
                self.others.keep_signs(&first.part, m, &[]);
            }
            self.settle();
            if let Some(m) = l.matches.last() {
                self.keep_beside(&part, m, &own, choice.votes);
            }
            return true;
        }
        if !l.paints_like(part.pc) {
            return false;
        }
        let face = l.face.id();
        let mut next = Compared::new(part);
        if self.parts.is_empty() {
            let poses = next.poses_in(face);
            if let Some(m) = choice.next(&l.track(), &poses) {
                l.push(part.pc.id, m);
                self.keep_beside(&part, m, &poses, choice.votes);
                return true;
            }
        } else if self.read_again(l, &mut next, face, choice)
            || self.other_faces(face, &part, choice.votes).into_iter().any(|face| self.read_again(l, &mut next, face, choice))
        {
            self.parts.push(next);
            if self.parts.len() > MAX_HELD || self.parts.iter().any(|p| !p.part.solid) {
                self.settle();
            }
            return true;
        }
        self.kept_off = Some(next);
        false
    }

    /// The fonts besides `face`, that of the line, in which its shapes are read again with `part`: those
    /// `part` matches, in the order of the votes, and at most [`MAX_OTHER_FACES`]. Only the first of them
    /// takes comparisons. The others are fonts whose glyphs every shape already has ([`Part::knows`]).
    fn other_faces(&self, face: u32, part: &Part, votes: &Votes) -> Vec<u32> {
        let is_known = |f: u32| part.knows(f) && self.parts.iter().all(|p| p.part.knows(f));
        let ranked = votes.ranked(part.matches).into_iter().enumerate();
        ranked.filter(|(k, f)| *f != face && (*k == 0 || is_known(*f))).map(|(_, f)| f).take(MAX_OTHER_FACES).collect()
    }

    /// Does `part` stay off line `l` ([`Self::join`]) for lack of comparisons? The lookup of `part` or
    /// a held shape runs short in the line's font, and `part` may reach the line. While shapes are held,
    /// a lookup in the line's font or the first font `part` matches by the votes also counts if the first
    /// held shape may precede a glyph that `part` matches in that font.
    pub(super) fn is_cut_short(&self, l: &Line, part: &Part, choice: &Choice) -> bool {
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
                && choice.votes.first(part.matches.iter()).is_some_and(|voted| voted != face && cut_short(voted) && follows(voted)))
    }

    /// Starts a line with `part`: none when the part matches only combining marks. `slack` is the
    /// tolerance near matches are taken with.
    pub(super) fn start(&mut self, part: Part<'a>, choice: &Choice, slack: f64) -> Option<Line> {
        self.settle();
        let mut first = self.kept_off.take().unwrap_or_else(|| Compared::new(part));
        let looked_up = part.left_out(choice.votes);
        let found: &[GlyphMatch] = match looked_up {
            Some(face) => first.in_face(face),
            None => &[],
        };
        // `found` holds the part's matches in that font too.
        let others = part.matches.iter().filter(|m| Some(m.face.id()) != looked_up);
        let matches: Vec<&GlyphMatch> = others.chain(found).collect();
        let m = choice.first_glyph(&part, &matches, slack)?;
        let own: Vec<GlyphMatch> = matches.iter().copied().filter(|c| c.face.id() == m.face.id()).cloned().collect();
        self.others.keep_signs(&part, m, &own);
        let line = new_line(part.pc, m, own, slack);
        self.parts.push(first);
        Some(line)
    }

    /// No shape of the last line becomes another glyph after this.
    fn settle(&mut self) {
        self.parts.clear();
    }

    /// Makes `l` the closest line that its shapes and `next` make in the face with id `face`. Whether
    /// they make one.
    fn read_again(&mut self, l: &mut Line, next: &mut Compared<'a>, face: u32, choice: &Choice) -> bool {
        // When `next` matches no glyph of that face, the shapes of the line are not compared with it.
        if next.in_face(face).is_empty() {
            return false;
        }
        let mut poses: Vec<Vec<GlyphMatch>> = self.parts.iter_mut().map(|p| p.poses_in(face)).collect();
        poses.push(next.poses_in(face));
        let parts: Vec<_> = self.parts.iter().map(|p| p.part).chain([next.part]).collect();
        let Some(line) = self.line_of(l, &parts, &poses, choice) else { return false };
        *l = line;
        true
    }

    /// The closest line that `parts` make, whose poses in one font `poses` lists, with the group, paint and
    /// transparency of `l`.
    fn line_of(&mut self, l: &Line, parts: &[Part], poses: &[Vec<GlyphMatch>], choice: &Choice) -> Option<Line> {
        let glyphs = choice.closest_line(poses, l.slack)?;
        let mut placed = parts.iter().zip(glyphs.iter().copied());
        let (first, m) = placed.next()?;
        let mut line = reposed(l, first.pc.id, m);
        for (p, m) in placed {
            line.push(p.pc.id, m);
        }
        for ((p, m), own) in parts.iter().zip(glyphs).zip(poses) {
            self.keep_beside(p, m, own, choice.votes);
        }
        Some(line)
    }

    /// The line of `l`'s shapes `parts` in the font that they fit better than that of `l`, if there is one
    /// ([`better_face`]) and they make a line in it. Also returns whether there is none for lack of comparisons.
    pub(super) fn in_better_font(&mut self, l: &Line, parts: &[Part], choice: &Choice) -> (Option<Line>, bool) {
        let Some(face) = better_face(l.face.id(), parts) else { return (None, false) };
        let poses: Vec<Vec<GlyphMatch>> = parts.iter().map(|p| p.in_face(face).iter().flat_map(|m| m.poses()).collect()).collect();
        let line = if poses.iter().any(Vec::is_empty) { None } else { self.line_of(l, parts, &poses, choice) };
        let cut_short = line.is_none() && parts.iter().any(|p| p.is_cut_short_in(face));
        (line, cut_short)
    }

    /// Keeps the other glyphs that `part` can be, which is on a line as glyph `m`: the other character, when
    /// `m` is a combining mark, and the signs drawn like `m`. `own` are its glyphs in the font of `m`.
    fn keep_beside(&mut self, part: &Part, m: &GlyphMatch, own: &[GlyphMatch], votes: &Votes) {
        if is_combining_mark(m.ch)
            && let Some(other) = part.beside_mark(own, votes)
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

/// Sets each of `lines` again in the font that its letters fit better ([`Held::in_better_font`]), when type draws as much
/// of the line there. `placed` holds the shapes of the lines in order, each with the number of its line, and `choice`
/// gives what the glyphs of a shape are chosen by. Whether a line stays as it is for lack of comparisons.
pub(super) fn in_better_fonts<'a, 'c>(
    lines: &mut [Line],
    placed: &[(usize, Part<'a>)],
    held: &mut Held<'a>,
    choice: impl Fn(&Piece) -> Choice<'c>,
    system_layout: bool,
) -> bool {
    let mut cut_short = false;
    // Every line has at least one shape.
    for (l, parts) in lines.iter_mut().zip(placed.chunk_by(|a, b| a.0 == b.0)) {
        let parts: Vec<Part> = parts.iter().map(|(_, part)| *part).collect();
        let Some(first) = parts.first() else { continue };
        let (other, short) = held.in_better_font(l, &parts, &choice(first.pc));
        cut_short |= short;
        if let Some(other) = other.filter(|other| draws_as_far(other, l, system_layout)) {
            *l = other;
        }
    }
    cut_short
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
