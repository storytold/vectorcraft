//! Spacing and kerning for every character of a font in one step.
//!
//! The spacing is the fitted margin of automatic spacing. The kerning compares shapes: each side of a glyph is a list
//! of depths, one for each horizontal band, that says how far the ink stays behind the side's edge. Two facing sides
//! move together by the least sum of their depths, so straight and round sides keep their margins and only open shapes
//! such as those of A, T and V get a pair. Sides with the same depths form a group, and each two groups are compared
//! once.

use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

use craft_geom::{BezPath, PathEl, Point, Shape, kurbo};
use serde_json::{Value, json};
use unicode_script::{Script, UnicodeScript};
use vectorcraft_doc::{Document, cancel};

use crate::cmd::bad;
use crate::font_design::{Letters, MAX_PAIRS, parse_pairs, parse_pairs_up_to};
use crate::font_export::{KEY, OutlineUse, Settings, check_saved_option_shape, read_saved_settings};
use crate::font_kerning::ClassAmounts;

pub const COMMAND: &str = "document.autoSpaceAndKern";

/// The height of a band in font units.
const BAND: f64 = 10.;
/// The font height at which the first band starts. Ink outside the bands counts in the nearest one.
const LOWEST: f64 = -1000.;
const BANDS: usize = 300;
/// The largest depth that counts, so a glyph with a long arm does not take its neighbor in completely.
const DEEPEST: i16 = 125;
/// The least depth: ink this far past the edge. Two depths together fit the numbers used for them.
const FARTHEST_PAST: f64 = -10_000.;
/// The depth of a band without ink.
const NO_INK: i16 = i16::MAX;
/// How much the depths of one group can differ.
const ALIKE: i16 = 8;
/// The smallest adjustment that makes a pair.
const LEAST: i16 = 10;
/// The farthest that ink above or below a gap keeps the other glyph away.
const MOST_CLEARANCE: u16 = 100;
/// How many pairs the record of the last run holds: those it made, and those that a person set or deleted.
const MAX_RECORD: usize = 4 * MAX_PAIRS;
/// The adjustment that marks a pair in the record as deleted by a person.
const DELETED: i16 = i16::MIN;
/// The adjustment that marks a pair in the record as set by a person. A deleted pair can have it after an import.
const SET_BY_HAND: i16 = i16::MIN + 1;

type Pair = (char, char);
/// A pair with its adjustment.
type Kern = (char, char, i16);

/// The font settings with the new spacing and kerning.
#[derive(Clone, Debug, PartialEq)]
pub struct AutoKerning {
    /// The parameters for `document.setFontSettings`.
    pub settings: Value,
    /// How many pairs the font has, those set by hand included.
    pub pairs: usize,
    /// How many pairs set by hand were kept.
    pub by_hand: usize,
    /// How many pairs did not fit in the font.
    pub left_out: usize,
}

/// Fits a margin of `margin` units (the saved one when `None`) and kerns all mapped characters of the font settings
/// `saved` for `doc`. Custom glyph metrics stay. Pairs set by hand stay unless `replace` is set. It reports its
/// progress to [`cancel::progress`] and stops when the work on this thread is canceled.
pub fn auto_space_and_kern(doc: &Document, saved: &Value, margin: Option<u16>, replace: bool) -> crate::Result<AutoKerning> {
    let mut settings: Settings = read_saved_settings(saved).map_err(|e| bad(COMMAND, e))?;
    settings.auto_space = true;
    settings.margin = margin.unwrap_or(settings.margin);
    if settings.margin > 500 {
        return Err(bad(COMMAND, "Use an integer margin from 0 to 500."));
    }
    settings.features.font_metrics.validate(settings.baseline as i16).map_err(|e| bad(COMMAND, e))?;
    cancel::check()?;
    let kept = if replace { Kept::default() } else { Kept::read(&settings.pairs, &settings.auto_kerning).map_err(|e| bad(COMMAND, e))? };
    let font = Font::collect(doc, &settings);
    // A canceled collection fails with a message of its own.
    cancel::check()?;
    let font = font.map_err(|e| bad(COMMAND, e))?;
    crate::font_export::validate(&font.letters, &settings.family, &pairs_text(&kept.by_hand)).map_err(|e| bad(COMMAND, e))?;
    let set_by_hand = kept.by_hand.iter().map(|&(a, b, _)| ((a, b), SET_BY_HAND));
    let settled: BTreeMap<Pair, i16> = set_by_hand.chain(kept.removed.iter().map(|&pair| (pair, DELETED))).collect();
    let Some(recorded) = MAX_RECORD.checked_sub(settled.len()) else {
        let msg = "More than 43,680 pairs were set or deleted by hand. Turn off Keep pairs set by hand, or set replace to true.";
        return Err(bad(COMMAND, msg));
    };
    let room = MAX_PAIRS.saturating_sub(kept.by_hand.len()).min(recorded);
    let clearance = settings.margin.min(MOST_CLEARANCE);
    let (found, left_out) = kern(&font, settings.margin, clearance, &settled, room)?;

    let mut pairs = kept.by_hand.clone();
    pairs.extend(&found);
    settings.pairs = pairs_text(&pairs);
    // Pairs that a person set or deleted stay in the record, so a later run does not make them again.
    let mut automatic = found;
    automatic.extend(settled.into_iter().map(|((a, b), mark)| (a, b, mark)));
    automatic.sort_unstable();
    settings.auto_kerning = pairs_text(&automatic);
    let settings = serde_json::to_value(&settings).map_err(|e| bad(COMMAND, e.to_string()))?;
    // Work canceled after the last pairs were compared saves nothing either.
    cancel::check()?;
    Ok(AutoKerning { settings, pairs: pairs.len(), by_hand: kept.by_hand.len(), left_out })
}

/// `document.autoSpaceAndKern`: saves what [`auto_space_and_kern`] makes of the saved font settings.
pub(crate) fn command(session: &mut crate::Session, p: &Value) -> crate::Result<Value> {
    let params = p.as_object().ok_or_else(|| bad(COMMAND, "Use an object for the options."))?;
    if let Some(key) = params.keys().find(|key| !matches!(key.as_str(), "family" | "margin" | "replace")) {
        return Err(bad(COMMAND, format!("Unknown option {key}.")));
    }
    if session.tool_editing() {
        return Err(bad(COMMAND, "Wait for the current edit to finish before kerning the font."));
    }
    let margin = params
        .get("margin")
        .map(|v| v.as_u64().filter(|n| *n <= 500).ok_or_else(|| bad(COMMAND, "Use an integer margin from 0 to 500.")))
        .transpose()?
        .map(|n| n as u16);
    let replace = params.get("replace").map(|v| v.as_bool().ok_or_else(|| bad(COMMAND, "replace must be a boolean."))).transpose()?;
    let st = session.doc()?;
    let saved = st.doc.unknown.get(KEY);
    check_saved_option_shape(saved, COMMAND)?;
    let mut saved = saved.cloned().unwrap_or_else(|| json!({}));
    if let Some(family) = params.get("family") {
        let family = family.as_str().ok_or_else(|| bad(COMMAND, "family must be text."))?;
        saved["family"] = family.into();
    } else if saved.get("family").is_none() {
        return Err(bad(COMMAND, "Specify a font family."));
    }
    let doc = st.doc.clone();
    let made = auto_space_and_kern(&doc, &saved, margin, replace.unwrap_or(false))?;
    let changed = crate::font_export::save(session, &made.settings, COMMAND, "Auto Space and Kern")?;
    Ok(json!({"changed": changed, "pairs": made.pairs, "byHand": made.by_hand, "leftOut": made.left_out}))
}

/// The kerning text of `pairs`, as the pairs field takes it.
fn pairs_text(pairs: &[Kern]) -> String {
    pairs.iter().map(|(a, b, delta)| format!("{a}{b} {delta}")).collect::<Vec<_>>().join(", ")
}

/// The pairs in the record `automatic` of the last run.
pub(crate) fn parse_record(automatic: &str) -> Result<Vec<Kern>, String> {
    parse_pairs_up_to(automatic, MAX_RECORD, "Use at most 43,680 pairs in the record of Auto Space and Kern.")
}

/// The record of the last run after an import replaced the pairs `before` with `after`. A pair that the import took away
/// was not deleted by a person, so it leaves the record and the next run can make it again. When the pairs that a run
/// left were cleared from `before`, or it cannot be read, no missing pair counts as deleted.
pub fn record_after_import(before: &str, after: &str, automatic: &str) -> String {
    let present = |pairs: &str| parse_pairs(pairs).map(|pairs| pairs.into_iter().map(|(a, b, _)| (a, b)).collect::<BTreeSet<Pair>>());
    let (Ok(after), Ok(mut automatic)) = (present(after), parse_record(automatic)) else { return String::new() };
    let run_left_pairs = left_pairs(&automatic);
    let before = present(before).ok().filter(|before| !before.is_empty() || !run_left_pairs);
    let is_deleted = |pair: &Pair| before.as_ref().is_some_and(|before| !before.contains(pair));
    automatic.retain(|&(a, b, _)| after.contains(&(a, b)) || is_deleted(&(a, b)));
    if after.is_empty() {
        // The next run must not take a list that the import left empty for one that a person cleared.
        automatic.iter_mut().for_each(|(.., delta)| *delta = DELETED);
    } else if run_left_pairs && !left_pairs(&automatic) {
        // Only deleted pairs are left in the record. They take the other mark, so that the next run still starts over
        // when a person clears the imported pairs. Until then they stay deleted, because the font does not have them.
        automatic.iter_mut().for_each(|(.., delta)| *delta = SET_BY_HAND);
    }
    pairs_text(&automatic)
}

/// Whether the font had any pair after the run that wrote the record `automatic`.
fn left_pairs(automatic: &[Kern]) -> bool {
    automatic.iter().any(|(.., delta)| *delta != DELETED)
}

/// What a person changed in the kerning.
#[derive(Default)]
struct Kept {
    /// The pairs that no run made, or that have another value now.
    by_hand: Vec<Kern>,
    /// The deleted pairs.
    removed: Vec<Pair>,
}

impl Kept {
    /// Compares the kerning `pairs` with the record of the last run. When that run left pairs, its own or those set by
    /// hand, and a person then cleared the list, the next run starts over.
    fn read(pairs: &str, automatic: &str) -> Result<Self, String> {
        let (pairs, automatic) = (parse_pairs(pairs)?, parse_record(automatic)?);
        if pairs.is_empty() && left_pairs(&automatic) {
            return Ok(Self::default());
        }
        let made: BTreeSet<Kern> = automatic.iter().copied().filter(|(.., delta)| !matches!(*delta, DELETED | SET_BY_HAND)).collect();
        let present: BTreeSet<Pair> = pairs.iter().map(|&(a, b, _)| (a, b)).collect();
        Ok(Self {
            by_hand: pairs.into_iter().filter(|pair| !made.contains(pair)).collect(),
            removed: automatic.into_iter().map(|(a, b, _)| (a, b)).filter(|pair| !present.contains(pair)).collect(),
        })
    }
}

/// The placed outlines of a font, and which of them can be kerned.
struct Font {
    letters: Letters,
    kerned: Vec<char>,
    italic_angle: i8,
}

impl Font {
    fn collect(doc: &Document, settings: &Settings) -> Result<Self, String> {
        let features = &settings.features;
        let mapped: String = crate::font_export::glyph_artboards(doc, &settings.sequence)?.into_iter().map(|(ch, _)| ch).collect();
        // The kerning reads no named glyph, but the margin is saved for them too.
        crate::font_export::check_named_margins(doc, settings.baseline, settings.margin)?;
        if mapped.is_empty() {
            // A font of glyphs that have only a name gets the margin and no pairs, so nothing reads its outlines.
            let letters = crate::font_export::validated_draft_letters(doc, &settings.sequence, settings.baseline, true, features)?;
            return Ok(Self { letters, kerned: Vec::new(), italic_angle: features.italic_angle });
        }
        let use_for = OutlineUse::Kerning(&mapped);
        let mut letters = crate::font_export::collect_outlines(doc, &settings.sequence, settings.baseline, true, settings.margin, use_for, features)?;
        // An artboard without artwork has nothing to kern yet, and neither has a glyph composed of one.
        let recipes = crate::font_components::sources_by_target(&features.components)?;
        let drawn: String = mapped.chars().filter(|&ch| is_drawn(ch, &letters, &recipes)).collect();
        features.without_undrawn_masters(&drawn)?.apply_kerning_metrics(&mut letters, &drawn)?;
        // The weight masters of a glyph take its kerning.
        let masters: BTreeSet<char> = features.weight_master_families().into_iter().flat_map(|family| family.into_iter().skip(1)).collect();
        let anchors = &letters.plan.anchors;
        let kerned = drawn
            .chars()
            .filter(|&ch| takes_kerning(ch) && !masters.contains(&ch) && !anchors.is_mark(ch))
            .filter(|ch| letters.get(ch).is_some_and(|(outline, advance)| *advance > 0 && !outline.is_empty()))
            .collect();
        Ok(Self { kerned, italic_angle: features.italic_angle, letters })
    }
}

/// Whether `ch` has an outline, or every glyph its recipe places has one.
fn is_drawn(ch: char, letters: &Letters, recipes: &BTreeMap<char, Vec<char>>) -> bool {
    let mut seen = BTreeSet::from([ch]);
    let mut pending = vec![ch];
    while let Some(ch) = pending.pop() {
        if let Some(sources) = recipes.get(&ch) {
            pending.extend(sources.iter().copied().filter(|source| seen.insert(*source)));
        } else if letters.get(&ch).is_none_or(|(outline, _)| outline.is_empty()) {
            return false;
        }
    }
    true
}

/// Whether pairs with `ch` are useful: scripts set on a grid, right-to-left text, icons, combining marks and the
/// underscore, which joins its neighbors, are left out.
fn takes_kerning(ch: char) -> bool {
    let grid = matches!(ch.script(), Script::Han | Script::Hangul | Script::Hiragana | Script::Katakana | Script::Bopomofo | Script::Yi);
    let private = matches!(ch, '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..='\u{10ffff}');
    !grid
        && !private
        && ch != '_'
        && !vectorcraft_text::retype::is_combining_mark(ch)
        && !vectorcraft_text::char_is_rtl(ch.encode_utf8(&mut [0; 4]), None, 0)
}

/// How soon a pair gets a place in the font, lowest first; `None` for letters of two writing systems, which do not
/// stand side by side. Pairs that text seldom has come last.
fn rank(a: char, b: char) -> Option<u8> {
    let specific = |ch: char| Some(ch.script()).filter(|script| !matches!(script, Script::Common | Script::Inherited | Script::Unknown));
    if let (Some(a), Some(b)) = (specific(a), specific(b))
        && a != b
    {
        return None;
    }
    let seldom = (a.is_lowercase() && b.is_uppercase()) || (!a.is_alphanumeric() && !b.is_alphanumeric());
    Some(rarity(a) + rarity(b) + if seldom { 3 } else { 0 })
}

/// How rare a character is in text: the basic letters, digits and punctuation come first, then the letters of other
/// alphabets, the accented Latin letters, and last the symbols and phonetic letters.
fn rarity(ch: char) -> u8 {
    match ch {
        '.' | ',' | ':' | ';' | '!' | '?' | '-' | '\'' | '"' | '(' | ')' | '\u{2013}'..='\u{201e}' => 0,
        _ if ch.is_ascii_alphanumeric() => 0,
        '\u{391}'..='\u{3c9}' | '\u{410}'..='\u{44f}' => 1,
        '\u{531}'..='\u{1cff}' if ch.is_alphabetic() => 1,
        '\u{c0}'..='\u{17f}' => 2,
        '\u{370}'..='\u{52f}' | '\u{1e00}'..='\u{1fff}' => 3,
        _ => 4,
    }
}

/// One side of a glyph: how far the ink of each band is behind the edge. Ink past the edge has a negative depth.
#[derive(Clone, Debug, PartialEq)]
struct Side(Vec<i16>);

impl Side {
    /// The side whose ink ends at `ink` in each band, measured from `edge` in the direction of `sign`.
    fn new(ink: &[f64], edge: f64, sign: f64) -> Self {
        let depth = |x: &f64| if x.is_finite() { (sign * (edge - x)).round().clamp(FARTHEST_PAST, f64::from(DEEPEST)) as i16 } else { NO_INK };
        let mut depths: Vec<i16> = ink.iter().map(depth).collect();
        // Ink above and below closes a gap: a neighbor cannot move into C as it can under the arm of T.
        let least = |least: &mut i16, depth: &i16| {
            *least = (*least).min(*depth);
            Some(*least)
        };
        let below: Vec<i16> = depths.iter().scan(NO_INK, least).collect();
        let mut above: Vec<i16> = depths.iter().rev().scan(NO_INK, least).collect();
        above.reverse();
        for (depth, (below, above)) in depths.iter_mut().zip(below.into_iter().zip(above)) {
            if *depth != NO_INK {
                let open = below.max(above);
                *depth = open + (*depth - open) / 3;
            }
        }
        Self(depths)
    }

    /// The side whose ink also fills `bands` bands above and below it.
    fn with_clearance(&self, bands: usize) -> Self {
        let spread = |i: usize| self.0.get(i.saturating_sub(bands)..(i + bands + 1).min(self.0.len())).into_iter().flatten().min().copied();
        Self((0..self.0.len()).map(|i| spread(i).unwrap_or(NO_INK)).collect())
    }

    /// Whether the two sides can have the same kerning. Ink that only one of them has must be deep.
    fn is_like(&self, other: &Self) -> bool {
        self.0.iter().zip(&other.0).all(|(&a, &b)| match (a == NO_INK, b == NO_INK) {
            (false, false) => (a - b).abs() <= ALIKE,
            (true, true) => true,
            _ => a.min(b) >= DEEPEST - ALIKE,
        })
    }

    /// Makes the side hold the ink of both.
    fn join(&mut self, other: &Self) {
        for (depth, other) in self.0.iter_mut().zip(&other.0) {
            *depth = (*depth).min(*other);
        }
    }

    /// How far a glyph with the left side `next` can move toward this right side; `None` where no band has ink of both.
    fn room(&self, next: &Self) -> Option<i16> {
        self.0.iter().zip(&next.0).filter(|(a, b)| **a != NO_INK && **b != NO_INK).map(|(a, b)| a + b).min()
    }
}

/// The left and the right side of `outline`. The edges are those of the ink, or the ends of the advance less `margin`
/// where the ink goes past them, as it does in an i with a wide accent. In a slanted glyph the ends move as far as the
/// margins of an upright stem of the same height do when it is slanted, so its stems have no depth.
fn sides(outline: &BezPath, advance: u16, margin: u16, italic_angle: i8) -> (Side, Side) {
    let mut left = vec![f64::INFINITY; BANDS];
    let mut right = vec![f64::NEG_INFINITY; BANDS];
    // Slanted glyphs are measured upright: a slant shared by all glyphs opens no gap.
    let slant = f64::from(italic_angle).to_radians().tan();
    let band = |y: f64| ((y - LOWEST) / BAND).floor().clamp(0., (BANDS - 1) as f64) as usize;
    let mut add = |p: Point, q: Point| {
        let (p, q) = if p.y <= q.y { (p, q) } else { (q, p) };
        for i in band(p.y)..=band(q.y) {
            let at = |edge: usize| {
                // The first and the last band also hold the ink below and above them.
                let height = match edge {
                    0 => f64::NEG_INFINITY,
                    BANDS => f64::INFINITY,
                    _ => LOWEST + BAND * edge as f64,
                };
                let y = height.clamp(p.y, q.y);
                let t = if q.y > p.y { (y - p.y) / (q.y - p.y) } else { 0. };
                p.x + t * (q.x - p.x) + y * slant
            };
            let ends = if q.y > p.y { [at(i), at(i + 1)] } else { [p.x + p.y * slant, q.x + q.y * slant] };
            for x in ends {
                left[i] = left[i].min(x);
                right[i] = right[i].max(x);
            }
        }
    };
    let (mut first, mut last) = (Point::ZERO, Point::ZERO);
    kurbo::flatten(outline.iter(), 0.5, |el| {
        let to = match el {
            PathEl::MoveTo(p) => {
                (first, last) = (p, p);
                return;
            }
            PathEl::LineTo(p) => p,
            PathEl::ClosePath => first,
            _ => return,
        };
        add(last, to);
        last = to;
    });
    let ink = outline.bounding_box();
    let (foot, top) = (ink.y0 * slant, ink.y1 * slant);
    let margin = f64::from(margin);
    let left_edge = left.iter().copied().fold(f64::INFINITY, f64::min).max(margin + foot.max(top));
    let right_edge = right.iter().copied().fold(f64::NEG_INFINITY, f64::max).min(f64::from(advance) - margin + foot.min(top));
    (Side::new(&left, left_edge, -1.), Side::new(&right, right_edge, 1.))
}

/// Glyph sides with the same kerning.
struct Group {
    /// The side that the members are like.
    first: Side,
    /// The ink of all members.
    side: Side,
    members: Vec<char>,
}

fn add_to_group(groups: &mut Vec<Group>, ch: char, side: Side) {
    if let Some(group) = groups.iter_mut().find(|group| group.first.is_like(&side)) {
        group.side.join(&side);
        group.members.push(ch);
    } else {
        groups.push(Group { first: side.clone(), side, members: vec![ch] });
    }
}

/// The pairs of `font`, sorted, and how many more there were than the `room` for them. No pair of `settled` is made, and
/// none that a kerning class adjusts, because a pair takes the place of the class adjustment.
fn kern(font: &Font, margin: u16, clearance: u16, settled: &BTreeMap<Pair, i16>, room: usize) -> crate::Result<(Vec<Kern>, usize)> {
    let pairs = |classes: &ClassAmounts<'_>| {
        kern_apart_from(font, margin, clearance, room, |a, b| settled.contains_key(&(a, b)) || classes.get(a, b).is_some())
    };
    font.letters.plan.kerning_classes.with_amounts(pairs).map_err(|e| bad(COMMAND, e))?
}

/// The pairs of `font` as [`kern`] gives them, without those that `is_settled` has.
fn kern_apart_from(
    font: &Font,
    margin: u16,
    clearance: u16,
    room: usize,
    is_settled: impl Fn(char, char) -> bool,
) -> crate::Result<(Vec<Kern>, usize)> {
    let count = font.kerned.len() as u64;
    let (mut lefts, mut rights) = (Vec::new(), Vec::new());
    for (done, &ch) in font.kerned.iter().enumerate() {
        cancel::check()?;
        cancel::progress(done as u64, 2 * count, "glyph");
        let Some((outline, advance)) = font.letters.get(&ch) else { continue };
        crate::font_design::validate_coordinates(outline).map_err(|e| bad(COMMAND, format!("{e}\n{ch}")))?;
        let (left, right) = sides(outline, *advance, margin, font.italic_angle);
        add_to_group(&mut lefts, ch, left);
        add_to_group(&mut rights, ch, right.with_clearance((f64::from(clearance) / BAND).round() as usize));
    }
    let advance = |ch: char| font.letters.get(&ch).map_or(0, |(_, advance)| *advance);
    let (mut best, mut found) = (BinaryHeap::new(), 0);
    let groups = rights.len() as u64;
    for (done, right) in rights.iter().enumerate() {
        cancel::check()?;
        cancel::progress(count + count * done as u64 / groups, 2 * count, "glyph");
        for left in &lefts {
            let Some(gap) = right.side.room(&left.side).filter(|gap| *gap >= LEAST) else { continue };
            for &a in &right.members {
                // Two large groups have many pairs.
                cancel::check()?;
                for &b in &left.members {
                    let widths = [advance(a), advance(b)];
                    // Digits of one width line up in columns.
                    if is_settled(a, b) || (a.is_numeric() && b.is_numeric() && widths[0] == widths[1]) {
                        continue;
                    }
                    let Some(rank) = rank(a, b) else { continue };
                    let narrower = i16::try_from(widths[0].min(widths[1]) / 2).unwrap_or(i16::MAX);
                    let closer = gap.min(narrower);
                    if closer < LEAST {
                        continue;
                    }
                    found += 1;
                    best.push((rank, -closer, a, b));
                    if best.len() > room {
                        best.pop();
                    }
                }
            }
        }
    }
    let mut pairs: Vec<_> = best.into_iter().map(|(_, delta, a, b)| (a, b, delta)).collect();
    pairs.sort_unstable();
    let left_out = found - pairs.len();
    Ok((pairs, left_out))
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use super::*;
    use crate::{EngineError, Session};
    use craft_geom::{PathData, Rect};
    use vectorcraft_doc::{Appearance, Node};

    const TRIANGLE: &[(f64, f64)] = &[(0., 800.), (300., 100.), (600., 800.)];
    const WEDGE: &[(f64, f64)] = &[(0., 100.), (600., 100.), (300., 800.)];
    const STEM: &[(f64, f64)] = &[(100., 100.), (400., 100.), (400., 800.), (100., 800.)];
    const LEANING_STEM: &[(f64, f64)] = &[(300., 100.), (500., 100.), (351.2, 800.), (151.2, 800.)];

    /// A drawing with one artboard for each glyph. The baseline is at 800 from the top.
    fn session(glyphs: &[(char, &[(f64, f64)])]) -> Session {
        let mut doc = Document::new(600., 1000.);
        let template = doc.artboards[0].clone();
        doc.artboards.clear();
        let layer = doc.layers[0].id;
        for (index, (name, points)) in glyphs.iter().enumerate() {
            let mut board = template.clone();
            let x = index as f64 * 700.;
            board.id = (index + 1) as u32;
            board.name = name.to_string();
            board.rect = Rect::new(x, 0., x + 600., 1000.);
            doc.artboards.push(board);
            let Some((first, rest)) = points.split_first() else { continue };
            let mut path = BezPath::new();
            path.move_to((first.0 + x, first.1));
            rest.iter().for_each(|point| path.line_to((point.0 + x, point.1)));
            path.close_path();
            let node = Node::path(doc.alloc_id(), PathData::from_bezpath(&path), Appearance::default_art());
            doc.insert(Some(layer), 0, node).unwrap();
        }
        let mut session = Session::new();
        session.add_document(doc, None);
        session
    }

    fn run(session: &mut Session, p: Value) -> Value {
        session.execute(COMMAND, &p).unwrap()
    }

    fn saved(session: &Session) -> Value {
        session.active().unwrap().doc.unknown.get(KEY).cloned().unwrap_or_default()
    }

    /// The saved adjustment of the pair `ab`.
    fn kern_of(session: &Session, ab: &str) -> Option<i16> {
        let pair: Vec<char> = ab.chars().collect();
        parse_pairs(saved(session)["pairs"].as_str().unwrap()).unwrap().into_iter().find(|&(a, b, _)| [a, b] == *pair).map(|(.., delta)| delta)
    }

    /// Saves the kerning with `ab` set to `delta`, or without it, as a person does in Create Font.
    fn set_by_hand(session: &mut Session, ab: &str, delta: Option<i16>) {
        let mut settings = saved(session);
        let mut pairs: Vec<String> =
            settings["pairs"].as_str().unwrap().split(", ").filter(|pair| !pair.starts_with(ab)).map(str::to_owned).collect();
        pairs.extend(delta.map(|delta| format!("{ab} {delta}")));
        settings["pairs"] = pairs.join(", ").into();
        session.execute("document.setFontSettings", &settings).unwrap();
    }

    #[test]
    fn auto_kerning_refuses_saved_lists() -> crate::Result<()> {
        let mut session = session(&[('A', TRIANGLE)]);
        let list = json!(["Proof", {}, false, 70, "", 800, "", "", "", {}]);
        std::sync::Arc::make_mut(&mut session.doc_mut()?.doc).unknown.insert(KEY.into(), list.clone());
        let result = session.execute(COMMAND, &json!({"family": "Proof"}));
        let expected = format!("{}\nSpecify a font settings object.", crate::font_export::UNREADABLE_SETTINGS);
        assert!(matches!(&result, Err(EngineError::BadParams { msg, .. }) if msg == &expected), "{result:?}");
        assert_eq!(session.doc()?.doc.unknown.get(KEY), Some(&list));
        Ok(())
    }

    #[test]
    fn open_shapes_are_kerned_and_straight_ones_keep_the_margin() {
        let mut session = session(&[('A', TRIANGLE), ('H', STEM), ('V', WEDGE)]);
        let result = run(&mut session, json!({"family": "Proof", "margin": 60}));
        assert_eq!((&result["changed"], &result["byHand"], &result["leftOut"]), (&json!(true), &json!(0), &json!(0)));
        assert_eq!((&saved(&session)["autoSpace"], &saved(&session)["margin"]), (&json!(true), &json!(60)));
        for pair in ["AV", "VA"] {
            assert!(kern_of(&session, pair).is_some_and(|delta| delta <= -80), "{pair}: {:?}", kern_of(&session, pair));
        }
        for pair in ["HH", "AH", "HV", "AA", "VV"] {
            assert_eq!(kern_of(&session, pair), None, "{pair}");
        }
    }

    #[test]
    fn pairs_changed_added_and_deleted_by_hand_stay_in_the_next_run() {
        let narrow_top: &[(f64, f64)] = &[(100., 100.), (300., 100.), (400., 800.), (0., 800.)];
        let narrow_foot: &[(f64, f64)] = &[(0., 100.), (400., 100.), (300., 800.), (100., 800.)];
        let mut session = session(&[('A', TRIANGLE), ('H', STEM), ('M', narrow_top), ('V', WEDGE), ('W', narrow_foot)]);
        run(&mut session, json!({"family": "Proof"}));
        let automatic = (kern_of(&session, "AV"), kern_of(&session, "VA"), kern_of(&session, "MW"));
        assert!(automatic.0.is_some() && automatic.1.is_some() && automatic.2.is_some(), "{automatic:?}");
        set_by_hand(&mut session, "AV", Some(-5));
        set_by_hand(&mut session, "VA", None);
        set_by_hand(&mut session, "HH", Some(20));

        // Another margin gives the pairs of the run other values.
        let result = run(&mut session, json!({"margin": 10}));
        assert_eq!(result["byHand"], 2);
        assert_eq!((kern_of(&session, "AV"), kern_of(&session, "VA"), kern_of(&session, "HH")), (Some(-5), None, Some(20)));
        assert!(kern_of(&session, "MW").is_some_and(|delta| Some(delta) != automatic.2));

        let before = session.active().unwrap().revision;
        assert_eq!(run(&mut session, json!({}))["changed"], false);
        assert_eq!(session.active().unwrap().revision, before);

        // A pair that was set by hand and deleted later stays away too.
        set_by_hand(&mut session, "AV", None);
        assert_eq!(run(&mut session, json!({}))["byHand"], 1);
        assert_eq!(kern_of(&session, "AV"), None);

        assert_eq!(run(&mut session, json!({"margin": 50, "replace": true}))["byHand"], 0);
        assert_eq!((kern_of(&session, "AV"), kern_of(&session, "VA"), kern_of(&session, "MW")), automatic);
        assert_eq!(kern_of(&session, "HH"), None);
    }

    #[test]
    fn pairs_of_kerning_classes_get_no_automatic_pair() {
        let mut session = session(&[('A', TRIANGLE), ('V', WEDGE)]);
        run(&mut session, json!({"family": "Proof"}));
        assert!(kern_of(&session, "AV").is_some() && kern_of(&session, "VA").is_some());
        let mut settings = saved(&session);
        settings["features"]["kerningClasses"] = json!({
            "left": [{"name": "A", "glyphs": ["A"]}],
            "right": [{"name": "V", "glyphs": ["V"]}],
            "pairs": [{"left": "A", "right": "V", "amount": -5}],
        });
        session.execute("document.setFontSettings", &settings).unwrap();
        for replace in [false, true] {
            run(&mut session, json!({"replace": replace}));
            assert_eq!(kern_of(&session, "AV"), None, "the class keeps the pair, replace: {replace}");
            assert!(kern_of(&session, "VA").is_some());
            assert_eq!(saved(&session)["features"]["kerningClasses"], settings["features"]["kerningClasses"]);
        }
    }

    #[test]
    fn one_undo_takes_back_the_spacing_and_the_kerning() {
        let mut session = session(&[('A', TRIANGLE), ('V', WEDGE)]);
        session.execute("document.setFontSettings", &json!({"family": "Proof", "pairs": "AV -7", "margin": 20})).unwrap();
        let before = saved(&session);
        run(&mut session, json!({"margin": 60}));
        assert_ne!(saved(&session), before);
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(saved(&session), before);
    }

    #[test]
    fn glyphs_without_artwork_get_no_pairs() {
        let mut session = session(&[('A', TRIANGLE), ('V', WEDGE), ('W', &[]), ('Ẅ', &[])]);
        run(&mut session, json!({"family": "Proof"}));
        assert!(kern_of(&session, "AV").is_some());
        assert_eq!((kern_of(&session, "AW"), kern_of(&session, "AẄ")), (None, None));
        // A glyph composed of a drawn one is kerned like it.
        let mut settings = saved(&session);
        settings["features"]["components"] = "Ẅ=V".into();
        session.execute("document.setFontSettings", &settings).unwrap();
        run(&mut session, json!({}));
        assert_eq!(kern_of(&session, "AẄ"), kern_of(&session, "AV"));
    }

    #[test]
    fn a_font_of_named_glyphs_alone_takes_the_margin_and_gets_no_pairs() {
        // Artboards called `name` and 1, 2, ... with the artwork `glyphs`.
        let renamed = |name: &str, glyphs: &[&[(f64, f64)]]| {
            let glyphs: Vec<_> = ('A'..='Z').zip(glyphs.iter().copied()).collect();
            let mut doc = (*session(&glyphs).active().unwrap().doc).clone();
            for (index, board) in doc.artboards.iter_mut().enumerate() {
                board.name = format!("{name}{index}");
            }
            let mut session = Session::new();
            session.add_document(doc, None);
            session
        };
        let mut named = renamed("glyph:A.alt", &[TRIANGLE, WEDGE, &[]]);
        let result = run(&mut named, json!({"family": "Proof", "margin": 70}));
        assert_eq!(result, json!({"changed": true, "pairs": 0, "byHand": 0, "leftOut": 0}));
        assert_eq!((&saved(&named)["autoSpace"], &saved(&named)["margin"]), (&json!(true), &json!(70)));

        // A bar that leaves no room for the margin is an error, and so is a drawing without any glyph.
        let bar: &[(f64, f64)] = &[(-7450., 100.), (8050., 100.), (8050., 800.), (-7450., 800.)];
        for (name, glyph, message) in [("glyph:bar", bar, "16,000-unit advance.\nbar0"), ("Cover", TRIANGLE, "Name each glyph artboard")] {
            let mut session = renamed(name, &[glyph]);
            let error = session.execute(COMMAND, &json!({"family": "Proof", "margin": 500})).unwrap_err().to_string();
            assert!(error.contains(message), "{error}");
            assert_eq!(saved(&session), Value::Null);
        }
    }

    #[test]
    fn a_named_glyph_beside_mapped_ones_must_take_the_margin() {
        let bar: &[(f64, f64)] = &[(-7450., 100.), (8050., 100.), (8050., 800.), (-7450., 800.)];
        let glyphs = session(&[('A', TRIANGLE), ('V', WEDGE), ('B', bar), ('C', &[])]);
        let mut doc = (*glyphs.active().unwrap().doc).clone();
        doc.artboards[2].name = "glyph:bar".into();
        doc.artboards[3].name = "glyph:sketch".into();
        let mut open = BezPath::new();
        open.move_to((2200., 100.));
        open.line_to((2600., 100.));
        open.line_to((2400., 800.));
        let layer = doc.layers[0].id;
        let node = Node::path(doc.alloc_id(), PathData::from_bezpath(&open), Appearance::default_art());
        doc.insert(Some(layer), 0, node).unwrap();
        let mut session = Session::new();
        session.add_document(doc, None);
        let error = session.execute(COMMAND, &json!({"family": "Proof", "margin": 500})).unwrap_err().to_string();
        assert!(error.contains("16,000-unit advance.\nbar"), "{error}");
        assert_eq!(saved(&session), Value::Null);

        // The bar fits with a smaller margin, and the open path on the other artboard can be closed later.
        run(&mut session, json!({"family": "Proof", "margin": 60}));
        assert!(kern_of(&session, "AV").is_some());
    }

    #[test]
    fn a_combining_mark_with_a_width_gets_no_pairs() {
        // U+0903 is a spacing mark. It has the shape of the letter U+092A, which is kerned.
        let mut session = session(&[('\u{915}', TRIANGLE), ('\u{92a}', WEDGE), ('\u{903}', WEDGE)]);
        run(&mut session, json!({"family": "Proof"}));
        for (pair, is_kerned) in [("\u{915}\u{92a}", true), ("\u{92a}\u{915}", true), ("\u{915}\u{903}", false), ("\u{903}\u{915}", false)] {
            assert_eq!(kern_of(&session, pair).is_some(), is_kerned, "{}", pair.escape_unicode());
        }
    }

    #[test]
    fn ink_past_the_first_and_the_last_band_counts_in_them() {
        // The tip on the right is above or below all bands, 300 units past the stem.
        for (foot, shoulder, tip, outer) in [(0., 1900., 2500., BANDS - 1), (800., -900., -1500., 0)] {
            let mut outline = BezPath::new();
            outline.move_to((0., foot));
            [(100., foot), (100., shoulder), (400., tip), (0., shoulder)].into_iter().for_each(|point| outline.line_to(point));
            outline.close_path();
            let (_, Side(right)) = sides(&outline, 460, 60, 0);
            // Band 140 starts at a height of 400, beside the stem.
            assert_eq!((right[outer], right[140]), (0, DEEPEST), "tip at {tip}");
        }
    }

    #[test]
    fn the_slant_of_an_italic_opens_no_gap() {
        let glyphs: &[(char, &[(f64, f64)])] = &[('H', LEANING_STEM), ('N', LEANING_STEM)];
        let run_with = |italic_angle: i32| {
            let mut session = session(glyphs);
            let settings = json!({"family": "Proof", "features": {"style": "italic", "italicAngle": italic_angle}});
            session.execute("document.setFontSettings", &settings).unwrap();
            run(&mut session, json!({}));
            kern_of(&session, "HN")
        };
        assert_eq!(run_with(-12), None);
        assert!(run_with(0).is_some(), "without the angle the slant looks like a gap");
    }

    #[test]
    fn slanted_shapes_that_stand_as_close_as_stems_get_no_pair() {
        // M, W and V lean by 12 degrees. The slant uses up the gaps between M and W, but not the one under V.
        let narrow_top: &[(f64, f64)] = &[(248.8, 100.), (448.8, 100.), (400., 800.), (0., 800.)];
        let narrow_foot: &[(f64, f64)] = &[(148.8, 100.), (548.8, 100.), (300., 800.), (100., 800.)];
        let wedge: &[(f64, f64)] = &[(148.8, 100.), (548.8, 100.), (200., 800.)];
        let low: &[(f64, f64)] = &[(221.3, 700.), (321.3, 700.), (300., 800.), (200., 800.)];
        let mut session = session(&[('M', narrow_top), ('W', narrow_foot), ('V', wedge), ('u', low)]);
        let settings = json!({"family": "Proof", "margin": 40, "features": {"style": "italic", "italicAngle": -12}});
        session.execute("document.setFontSettings", &settings).unwrap();
        run(&mut session, json!({}));
        assert_eq!(kern_of(&session, "MW"), None);
        assert!(kern_of(&session, "Vu").is_some_and(|delta| delta <= -80), "{:?}", kern_of(&session, "Vu"));
    }

    #[test]
    fn a_weight_master_without_artwork_does_not_stop_a_font_with_custom_metrics() {
        let mut session = session(&[('A', TRIANGLE), ('B', &[]), ('H', STEM), ('V', WEDGE)]);
        let features = json!({"weightMasters": "A=B", "glyphMetrics": {"H": {"advance": 400, "leftBearing": 50}}});
        session.execute("document.setFontSettings", &json!({"family": "Proof", "features": features})).unwrap();
        run(&mut session, json!({}));
        assert!(kern_of(&session, "AV").is_some());
        assert_eq!(saved(&session)["features"]["weightMasters"], "A=B");
    }

    #[test]
    fn imported_pairs_keep_only_the_same_pairs_of_the_record() {
        let record = "AV -9, To -8, VA -9, WA -32768";
        assert_eq!(record_after_import("AV -9, To -8", "AV -9", record), "AV -9, VA -9, WA -32768");
        assert_eq!(record_after_import("AV -9, To -8", "AV -9, To -8", record), record);
        // The file replaced all pairs of the run. When its own pairs are cleared later, the next run starts over.
        let replaced = record_after_import("AV -9, To -8", "HH 5", record);
        assert_eq!(replaced, "VA -9, WA -32768");
        assert_eq!(Kept::read("HH 5", &replaced).unwrap().removed, [('V', 'A'), ('W', 'A')]);
        assert!(Kept::read("", &replaced).unwrap().removed.is_empty());
        // VA was deleted before the file emptied the list, so the next run does not start over.
        let emptied = record_after_import("AV -9, To -8", "", record);
        assert_eq!(emptied, "VA -32768, WA -32768");
        assert_eq!(Kept::read("", &emptied).unwrap().removed, [('V', 'A'), ('W', 'A')]);
        assert_eq!(record_after_import("", "AV -5", record), "AV -9");
        assert_eq!(record_after_import("", "AV -5", "AV -32767, VA -32768"), "AV -32767", "a list of pairs set by hand was cleared");
        assert_eq!(record_after_import("AV -9, To", "AV -9, To -8", record), "AV -9, To -8");
        // A run that made no pairs leaves an empty list and a record of the deleted ones.
        for after in ["", "To -8"] {
            assert_eq!(record_after_import("", after, "VA -32768"), "VA -32768", "after {after:?}");
        }
        assert_eq!(record_after_import("AV", "", "VA -32768"), "", "the pairs before cannot be read");
    }

    /// VA was deleted by hand, and AV is the only pair that the run left.
    #[test]
    fn a_cleared_import_starts_over_when_the_record_has_only_deleted_pairs() {
        let record = "AV -9, VA -32768";
        let removed = |pairs, automatic: &str| Kept::read(pairs, automatic).unwrap().removed;
        let replaced = record_after_import("AV -9", "HH 5", record);
        assert_eq!(removed("HH 5", &replaced), [('V', 'A')], "VA stays deleted while the font has the imported pairs");
        assert!(removed("", &replaced).is_empty(), "a person cleared the imported pairs: {replaced}");
        // A second import keeps both, and one that empties the list is not a person who clears it.
        let again = record_after_import("HH 5", "To -8", &replaced);
        assert_eq!(removed("To -8", &again), [('V', 'A')]);
        assert!(removed("", &again).is_empty(), "{again}");
        assert_eq!(removed("", &record_after_import("HH 5", "", &replaced)), [('V', 'A')]);
        // The list was cleared before the import, which brings VA back.
        let back = record_after_import("", "VA 5", record);
        assert_eq!(Kept::read("VA 5", &back).unwrap().by_hand, [('V', 'A', 5)]);
        assert!(removed("", &back).is_empty(), "{back}");
    }

    #[test]
    fn too_many_deleted_pairs_name_the_way_out() {
        let session = session(&[('A', TRIANGLE), ('V', WEDGE)]);
        let doc = session.active().unwrap().doc.clone();
        let record: Vec<Kern> = ('\u{4e00}'..).take(MAX_RECORD).map(|ch| (ch, 'A', DELETED)).collect();
        let settings = json!({"family": "Proof", "pairs": "AV -9", "autoKerning": pairs_text(&record)});
        let error = auto_space_and_kern(&doc, &settings, None, false).unwrap_err().to_string();
        assert!(error.contains("Keep pairs set by hand"), "{error}");
        assert!(auto_space_and_kern(&doc, &settings, None, true).is_ok());
    }

    #[test]
    fn a_large_font_keeps_the_pairs_of_plain_letters() {
        let letters: Vec<char> = ('A'..='Z').chain('\u{c0}'..='\u{d6}').chain('\u{100}'..='\u{17f}').filter(|ch| ch.is_alphabetic()).collect();
        let glyphs: Vec<(char, &[(f64, f64)])> =
            letters.iter().enumerate().map(|(index, &ch)| (ch, if index % 2 == 0 { TRIANGLE } else { WEDGE })).collect();
        let mut session = session(&glyphs);
        let result = run(&mut session, json!({"family": "Proof"}));
        assert_eq!(result["pairs"], MAX_PAIRS);
        assert!(result["leftOut"].as_u64().is_some_and(|left_out| left_out > 0), "{result}");
        let plain: Vec<char> = ('A'..='Z').collect();
        for (index, a) in plain.iter().enumerate() {
            let b = plain[(index + 1) % plain.len()];
            assert!(kern_of(&session, &format!("{a}{b}")).is_some(), "{a}{b}");
        }

        // Pairs that were left out take the places of deleted ones.
        set_by_hand(&mut session, "AB", None);
        set_by_hand(&mut session, "BA", None);
        let next = run(&mut session, json!({}));
        assert_eq!((&next["pairs"], next["leftOut"].as_u64()), (&json!(MAX_PAIRS), result["leftOut"].as_u64().map(|left_out| left_out - 2)));
        assert_eq!((kern_of(&session, "AB"), kern_of(&session, "BA")), (None, None));
    }

    #[test]
    fn a_canceled_run_changes_nothing() {
        let mut session = session(&[('A', TRIANGLE), ('V', WEDGE)]);
        let token = cancel::CancelToken::new();
        token.cancel();
        let result = cancel::scope(&token, None, || session.execute(COMMAND, &json!({"family": "Proof"})));
        assert!(matches!(result, Err(EngineError::Cancelled)), "{result:?}");
        assert_eq!(saved(&session), Value::Null);
    }

    /// The last report comes after the last look at the token between two groups of glyph sides.
    #[test]
    fn a_run_canceled_at_its_last_report_changes_nothing() {
        let glyphs: &[(char, &[(f64, f64)])] = &[('A', TRIANGLE), ('V', WEDGE)];
        // Runs the command and cancels it at the report number `stop`. → its result, how many reports came, what it saved.
        let run_until = |stop: usize| {
            let mut session = session(glyphs);
            let token = cancel::CancelToken::new();
            let reports = Rc::new(Cell::new(0));
            let sink: cancel::ProgressSink = {
                let (token, reports) = (token.clone(), reports.clone());
                Rc::new(move |_, _, _| {
                    reports.set(reports.get() + 1);
                    if reports.get() == stop {
                        token.cancel();
                    }
                })
            };
            let result = cancel::scope(&token, Some(sink), || session.execute(COMMAND, &json!({"family": "Proof"})));
            (result, reports.get(), saved(&session))
        };
        let (result, reports, _) = run_until(usize::MAX);
        assert!(result.is_ok() && reports > 0, "{result:?}");
        let (result, canceled_at, saved) = run_until(reports);
        assert_eq!(canceled_at, reports);
        assert!(matches!(result, Err(EngineError::Cancelled)), "{result:?}");
        assert_eq!(saved, Value::Null);
    }

    /// The report for the last group of right sides comes after that group's own look at the token.
    #[test]
    fn a_run_canceled_among_the_pairs_of_a_group_stops_there() {
        let session = session(&[('A', TRIANGLE), ('V', WEDGE)]);
        let settings: Settings = serde_json::from_value(json!({"family": "Proof"})).unwrap();
        let font = Font::collect(&session.active().unwrap().doc, &settings).unwrap();
        let pairs = || kern(&font, 50, 50, &BTreeMap::new(), MAX_PAIRS);
        assert!(pairs().unwrap().0.iter().any(|&(a, b, _)| (a, b) == ('V', 'A')), "the last group has a pair");
        let token = cancel::CancelToken::new();
        let sink: cancel::ProgressSink = {
            let token = token.clone();
            Rc::new(move |done, total, _| {
                if done + 1 == total {
                    token.cancel();
                }
            })
        };
        let result = cancel::scope(&token, Some(sink), pairs);
        assert!(token.is_cancelled(), "the last group was reported");
        assert!(matches!(result, Err(EngineError::Cancelled)), "{result:?}");
    }

    #[test]
    fn pairs_of_a_glyph_without_an_artboard_are_dropped_unless_set_by_hand() {
        let session = session(&[('A', TRIANGLE), ('V', WEDGE)]);
        let doc = &session.active().unwrap().doc;
        let run = |pairs, replace| {
            let settings = json!({"family": "Proof", "pairs": pairs, "autoKerning": "AW -8, WA -8"});
            auto_space_and_kern(doc, &settings, None, replace).map(|made| made.settings)
        };
        let made = run("AW -8", false).unwrap();
        let text = |key: &str| made[key].as_str().unwrap().to_owned();
        assert!(text("pairs").contains("AV -") && !text("pairs").contains('W'), "{}", text("pairs"));
        assert!(text("autoKerning").contains("WA -32768") && !text("autoKerning").contains("AW"), "a deleted pair stays in the record");
        assert!(run("AW -8, WA -3", false).is_err(), "WA was set by hand");
        assert!(run("AW -8, WA -3", true).is_ok());
    }

    #[test]
    fn deleted_pairs_stay_away_after_a_run_without_any_pair() {
        let record = |pairs, automatic| Kept::read(pairs, automatic).unwrap().removed;
        assert_eq!(record("", "VA -32768"), [('V', 'A')]);
        assert!(record("", "AV -9, VA -32768").is_empty());
        assert!(record("", "AV -32767, VA -32768").is_empty());
    }

    #[test]
    fn a_cleared_list_of_pairs_set_by_hand_starts_over() {
        let mut session = session(&[('A', TRIANGLE), ('V', WEDGE)]);
        session.execute("document.setFontSettings", &json!({"family": "Proof", "pairs": "AV -7, VA -9"})).unwrap();
        assert_eq!(run(&mut session, json!({}))["byHand"], 2);
        assert_eq!((kern_of(&session, "AV"), kern_of(&session, "VA")), (Some(-7), Some(-9)));

        let mut settings = saved(&session);
        settings["pairs"] = "".into();
        session.execute("document.setFontSettings", &settings).unwrap();
        assert_eq!(run(&mut session, json!({}))["byHand"], 0);
        for pair in ["AV", "VA"] {
            assert!(kern_of(&session, pair).is_some_and(|delta| delta <= -80), "{pair}: {:?}", kern_of(&session, pair));
        }

        // One deleted pair is not a cleared list.
        set_by_hand(&mut session, "AV", None);
        run(&mut session, json!({}));
        assert_eq!(kern_of(&session, "AV"), None);
        assert!(kern_of(&session, "VA").is_some());
    }

    /// A drawing with A, V and the artboard `glyph:last`, which holds `last`. With `is_named`, A and V are named glyphs too.
    fn with_named_last(is_named: bool, last: &BezPath) -> Session {
        let glyphs = session(&[('A', TRIANGLE), ('V', WEDGE), ('B', &[])]);
        let mut doc = (*glyphs.active().unwrap().doc).clone();
        if is_named {
            doc.artboards[0].name = "glyph:A.alt".into();
            doc.artboards[1].name = "glyph:V.alt".into();
        }
        doc.artboards[2].name = "glyph:last".into();
        let layer = doc.layers[0].id;
        let node = Node::path(doc.alloc_id(), PathData::from_bezpath(last), Appearance::default_art());
        doc.insert(Some(layer), 0, node).unwrap();
        let mut session = Session::new();
        session.add_document(doc, None);
        session
    }

    #[test]
    fn named_artwork_that_is_not_ready_for_export_does_not_stop_the_run() {
        // The artboard of the last glyph spans 1400 to 2000, and its middle is at (1700, 500).
        let mut open = BezPath::new();
        open.move_to((1500., 100.));
        open.line_to((1900., 100.));
        open.line_to((1700., 800.));
        // Far taller than an outline can be, with its middle on the artboard.
        let tall = Rect::new(1600., -17_000., 1800., 18_000.).to_path(0.1);
        for (last, is_named) in [(&open, false), (&open, true), (&tall, false), (&tall, true)] {
            let mut session = with_named_last(is_named, last);
            run(&mut session, json!({"family": "Proof", "margin": 60}));
            assert_eq!(saved(&session)["margin"], 60);
            assert_eq!(kern_of(&session, "AV").is_some(), !is_named);
        }
    }

    #[test]
    fn a_named_glyph_too_wide_for_any_margin_stops_the_run() {
        // The first one is also too tall.
        for wide in [Rect::new(-7_300., -17_000., 10_700., 18_000.), Rect::new(-18_300., 100., 21_700., 800.)] {
            for is_named in [false, true] {
                let mut session = with_named_last(is_named, &wide.to_path(0.1));
                let error = session.execute(COMMAND, &json!({"family": "Proof", "margin": 0})).unwrap_err().to_string();
                assert!(error.contains("16,000-unit advance.\nlast"), "{error}");
                assert_eq!(saved(&session), Value::Null);
            }
        }
    }

    #[test]
    fn settings_that_cannot_be_read_are_an_error() {
        let mut doc = Document::new(600., 1000.);
        doc.unknown.insert(KEY.into(), json!([]));
        let mut session = Session::new();
        session.add_document(doc, None);
        assert!(matches!(session.execute(COMMAND, &json!({"family": "Proof"})), Err(EngineError::BadParams { .. })));
    }

    #[test]
    fn invalid_options_are_rejected() {
        let mut session = session(&[('A', TRIANGLE), ('V', WEDGE)]);
        for p in [
            json!({}),
            json!({"family": 1}),
            json!({"family": "Proof", "margin": 501}),
            json!({"family": "Proof", "margin": -1}),
            json!({"family": "Proof", "replace": "yes"}),
            json!({"family": "Proof", "gap": 50}),
        ] {
            assert!(matches!(session.execute(COMMAND, &p), Err(EngineError::BadParams { .. })), "{p}");
        }
        assert_eq!(saved(&session), Value::Null);
    }
}
