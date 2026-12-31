//! The alternate glyphs of one character as it stands in its text: the glyph the shaper makes for
//! it in its word (a medial letter's medial form, not its isolated one), the alternates the font
//! gives that glyph, and for each the OpenType feature value that draws it on that character alone
//! (`salt=2`, `ss03`). Applying that feature to the character's range swaps the glyph in place
//! while the text stays real Unicode and the word is shaped as one piece, so the letters still
//! join. Adobe's Glyphs panel does the same for its Show › Alternates for Current Selection:
//! <https://helpx.adobe.com/illustrator/desktop/design-with-text/special-characters-glyphs/replace-characters-with-alternate-glyphs.html>

use std::ops::Range;

use kurbo::Point;
use unicode_segmentation::UnicodeSegmentation;
use vectorcraft_doc::{CharStyle, TextObject};

use crate::{FontDb, FontFace, GlyphAlternate, MAX_STYLE_FEATURES, OtFeatures, Substitution, SubstitutionKind, edit, layout};

/// The most characters on each side of the selected one that are shaped with it: the word it is in.
const MAX_WORD: usize = 256;

/// The most alternates the font lists for the default glyph that are tried: the text is set once for
/// each.
const MAX_CANDIDATES: usize = 512;

/// The most characters on each side of the selected one that a ligature or contextual substitution
/// is looked for in: the text is set once for each trial.
const MAX_NEAR: usize = 32;

/// The most trials that find ligature and contextual substitutions, on top of [`MAX_CANDIDATES`]:
/// the text is set once for each.
const MAX_TRIALS: usize = 256;

/// The most characters after the selected one that are tried one by one for a ligature with it.
const MAX_JOINED: usize = 3;

/// Does feature `tag` (as a style lists it, with its prefix and value) choose a glyph among a
/// glyph's alternates: `aalt`, `salt`, `swsh` or a stylistic set `ss01` to `ss20`?
pub fn is_alternate_feature(tag: &str) -> bool {
    let name = OtFeatures::tag_name(tag);
    matches!(name, "aalt" | "salt" | "swsh") || (name.len() == 4 && name.starts_with("ss") && OtFeatures::known_tag(name))
}

/// The tags to change a character's features by, as `featureChanges` takes them, so that it has
/// `tag` as its only feature that chooses an alternate: each such feature of `features` turned
/// off, and then `tag` (`salt=2`) when it is given. Empty when the character already has exactly
/// that.
pub fn alternate_changes(features: &[String], tag: Option<&str>) -> Vec<String> {
    let mut changes: Vec<String> = vec![];
    for t in features.iter().filter(|t| is_alternate_feature(t) && !t.starts_with('-')) {
        let off = format!("-{}", OtFeatures::tag_name(t));
        if tag.is_none_or(|n| OtFeatures::tag_name(n) != OtFeatures::tag_name(t)) && !changes.contains(&off) {
            changes.push(off);
        }
    }
    if let Some(tag) = tag {
        let now = OtFeatures::from_tags(features.iter().map(String::as_str));
        let wanted = OtFeatures::from_tags([tag]);
        let name = OtFeatures::tag_name(tag);
        if now.feature_value(name) != wanted.feature_value(name) {
            changes.push(tag.to_string());
        }
    }
    changes
}

/// The entries of a style's `features` that shaping uses: of the first [`MAX_STYLE_FEATURES`], which
/// are the ones it reads, those with a tag it knows, and only the last of each feature. A list that a
/// change would take past that many entries is cut to these first, so that the change is read.
pub fn shaped_features(features: &[String]) -> Vec<String> {
    let read = features.get(..MAX_STYLE_FEATURES).unwrap_or(features);
    let name = |t: &String| OtFeatures::tag_name(t).to_string();
    let shaped = |t: &String| OtFeatures::known_tag(t) || name(t) == "clig";
    let last = |i: usize, t: &String| !read.iter().skip(i + 1).any(|l| name(l) == name(t));
    read.iter().enumerate().filter(|(i, t)| shaped(t) && last(*i, t)).map(|(_, t)| t.clone()).collect()
}

/// The most values of one feature tried against the text for a contextual lookup that takes an
/// alternate's number.
const MAX_CONTEXT_VALUES: u16 = 16;

/// How many values in a row that draw the default glyph end the search of [`MAX_CONTEXT_VALUES`]: a
/// set can hold the default glyph before others.
const MAX_IDLE_VALUES: u16 = 3;

/// The feature change that draws a glyph which depends on the characters around it: a ligature, a
/// contextual form, or the character's own glyph in place of either.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeatureChange {
    /// The bytes of the text the change is made on: the character's own with the marks on it, or
    /// those of every character of a ligature.
    pub bytes: Range<usize>,
    /// The features to change there, as `featureChanges` takes them (`["-salt", "ss03"]`): the
    /// alternate features that keep the glyph from being drawn off, then the ones that draw it. A
    /// glyph choice there goes too.
    pub changes: Vec<String>,
}

/// One glyph [`alternates_in_context`] lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextAlternate {
    pub gid: u32,
    /// The feature that lists the glyph among the default glyph's alternates (`aalt` first), or the
    /// one that is turned on or off to draw it ([`Self::change`]).
    pub feature: [u8; 4],
    /// The feature tag that draws the glyph on the character in its word (`salt=2`, `-liga`,
    /// `-liga -dlig` when both make the ligature it takes apart, or `-liga salt` for an alternate of
    /// a letter that a ligature joins with its mark), when one does.
    pub apply: Option<String>,
    /// How [`Self::apply`] draws the glyph when it is found only by setting the text with it: a
    /// ligature or contextual substitution, or an alternate of a letter with marks on it. `None` for
    /// a glyph the font lists for the default glyph of a character without marks.
    pub change: Option<FeatureChange>,
}

/// What [`alternates_in_context`] finds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextAlternates {
    /// The face that supplied the glyph ([`crate::PositionedGlyph::font_id`]).
    pub font_id: u32,
    /// The glyph the shaper makes for the character with none of its own alternate features: its
    /// form in its position.
    pub default: u32,
    /// The glyph it is drawn with now.
    pub current: u32,
    /// The change that draws [`Self::default`] again when an alternate feature draws another glyph:
    /// the features that hide it off on every character that glyph stands for, or on the character
    /// alone where only that draws it. It turns no feature off when taking the character's glyph
    /// choice away draws that glyph with its alternate features on.
    pub reset: Option<FeatureChange>,
    /// The alternates of [`Self::default`] in the font's order (`aalt`, `salt`, `ss01`… as
    /// [`crate::FontFace::alternates`]), without it unless `aalt` lists it, then the glyphs that
    /// ligature and contextual substitutions draw there ([`ContextAlternate::change`]).
    pub alternates: Vec<ContextAlternate>,
}

/// The glyph of a layout that draws a character.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Drawn {
    font: u32,
    gid: u32,
    /// The bytes of the characters the glyph stands for: the first one's, and how many.
    byte: usize,
    len: usize,
    /// How many glyphs draw the character, the ones of its marks included.
    glyphs: usize,
}

/// The glyph of the layout `text` that draws the character at `byte`. Of several glyphs there, the
/// first that the font does not class as a mark: a right-to-left letter's marks come before it.
fn glyph_at(db: &FontDb, text: &TextObject, byte: usize) -> Option<Drawn> {
    let mut glyphs = layout(db, text).glyphs;
    glyphs.retain(|g| g.byte <= byte && byte < g.byte.saturating_add(g.len));
    let mark = |font, gid| {
        let Some(face) = db.face_by_id(font) else { return false };
        crate::harakat::mark_classes(&face).is_some_and(|classes| classes.get(skrifa::GlyphId::new(gid)) == 3)
    };
    let base = if glyphs.len() > 1 { glyphs.iter().find(|g| !mark(g.font_id, g.gid)) } else { None };
    let glyph = base.or(glyphs.first())?;
    Some(Drawn { font: glyph.font_id, gid: glyph.gid, byte: glyph.byte, len: glyph.len, glyphs: glyphs.len() })
}

/// The word of `plain` around the bytes `at`, up to [`MAX_WORD`] characters on each side.
fn word_around(plain: &str, at: Range<usize>) -> Range<usize> {
    let breaks = |c: char| c.is_whitespace() || matches!(c, '\u{2028}' | '\u{2029}');
    let (before, after) = (plain.get(..at.start).unwrap_or_default(), plain.get(at.end..).unwrap_or_default());
    let start = before.char_indices().rev().take(MAX_WORD).take_while(|(_, c)| !breaks(*c)).last().map_or(at.start, |(i, _)| i);
    let stop = after.char_indices().take(MAX_WORD).take_while(|(_, c)| !breaks(*c)).last().map_or(at.end, |(i, c)| at.end + i + c.len_utf8());
    start..stop
}

/// The bytes `part` of `text`, whose plain text is `plain`, as point type of its own, in the
/// paragraph style of the character at `byte`: its composer decides whether a complex script is
/// shaped.
fn alone(text: &TextObject, plain: &str, part: Range<usize>, byte: usize) -> TextObject {
    let mut probe = TextObject::point(Point::ZERO, "", CharStyle::default());
    probe.runs = edit::slice_runs(&text.runs, part.start, part.end);
    probe.vertical = text.vertical;
    probe.para = text.para_at(plain.get(..byte).unwrap_or_default().matches('\n').count()).clone();
    probe
}

/// Returns the face, glyph ID, and byte range of the single glyph drawing the character at
/// `byte` of `text`. For overflowing text, lays out the character's whole paragraph as separate
/// point type. Returns `None` for an invalid character offset or when the character has zero or
/// multiple glyphs.
pub fn glyph_drawn_at(db: &FontDb, text: &TextObject, byte: usize) -> Option<(u32, u32, Range<usize>)> {
    let plain = text.plain_text();
    let after = plain.get(byte..).filter(|s| !s.is_empty())?;
    let (drawn, from) = match glyph_at(db, text, byte) {
        Some(drawn) => (drawn, 0),
        None => {
            let from = plain[..byte].rfind('\n').map_or(0, |i| i + 1);
            let end = after.find('\n').map_or(plain.len(), |i| byte + i);
            (glyph_at(db, &alone(text, &plain, from..end, byte), byte - from)?, from)
        }
    };
    let start = from + drawn.byte;
    (drawn.glyphs == 1).then(|| (drawn.font, drawn.gid, start..start + drawn.len))
}

/// The tags that draw the alternates `subs` lists: each value of each feature that a style can hold
/// and that chooses an alternate, once, at most `most` of them. A single substitution gives its
/// glyph at any value, so only the plain tag is listed for it.
fn candidate_tags(subs: &[Substitution], most: usize) -> Vec<String> {
    let mut tags: Vec<String> = vec![];
    for sub in subs {
        let name = String::from_utf8_lossy(&sub.feature).to_string();
        let values = match sub.kind {
            SubstitutionKind::Single => sub.glyphs.len().min(1),
            SubstitutionKind::Alternate => sub.glyphs.len(),
        };
        for value in (0..values).filter_map(|index| sub.value_at(index)) {
            let tag = if value == 1 { name.clone() } else { format!("{name}={value}") };
            if tags.len() < most && is_alternate_feature(&tag) && OtFeatures::known_tag(&tag) && !tags.contains(&tag) {
                tags.push(tag);
            }
        }
    }
    tags
}

/// The place in `tried`, the tags each with the glyph it draws, of the one that draws glyph `gid`:
/// `salt` before the stylistic sets, `swsh` and `aalt`.
fn drawing_tag(tried: &[(String, u32)], gid: u32) -> Option<usize> {
    let rank = |tag: &str| match OtFeatures::tag_name(tag) {
        "salt" => 0,
        "swsh" => 2,
        "aalt" => 3,
        _ => 1,
    };
    tried.iter().enumerate().filter(|(_, (_, g))| *g == gid).min_by_key(|(_, (tag, _))| rank(tag)).map(|(i, _)| i)
}

/// What a trial does with the alternate features (`salt`, `ss01`…) its characters have.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Others {
    Keep,
    Off,
}

/// The change that sets the features `tags` on `bytes` of `text`, with the other alternate features
/// there left on or turned off (`others`), and the glyph that then draws the character at `at`.
fn drawn_with(db: &FontDb, text: &TextObject, bytes: Range<usize>, tags: &[&str], others: Others, at: usize) -> Option<(Drawn, FeatureChange)> {
    let mut changes = vec![];
    if others == Others::Off {
        let on: Vec<String> = edit::slice_runs(&text.runs, bytes.start, bytes.end)
            .into_iter()
            .flat_map(|r| r.style.features)
            .filter(|t| !tags.iter().any(|tag| OtFeatures::tag_name(tag) == OtFeatures::tag_name(t)))
            .collect();
        changes = alternate_changes(&on, None);
    }
    changes.extend(tags.iter().map(|t| t.to_string()));
    let mut trial = text.clone();
    edit::style_range(&mut trial.runs, bytes.start, bytes.end, |st| {
        st.glyph_alternate = None;
        let keep = |t: &String| match others {
            Others::Keep => !tags.iter().any(|tag| OtFeatures::tag_name(tag) == OtFeatures::tag_name(t)),
            Others::Off => !is_alternate_feature(t),
        };
        if st.features.iter().filter(|t| keep(t)).count() + changes.len() > MAX_STYLE_FEATURES {
            st.features = shaped_features(&st.features);
        }
        st.features.retain(keep);
        st.features.extend(changes.iter().cloned());
    });
    Some((glyph_at(db, &trial, at)?, FeatureChange { bytes, changes }))
}

/// The glyphs that the ligature and contextual lookups of `face` draw for the character at bytes
/// `start..end` of `text` when a feature is turned on or off, found by setting the text with each
/// ([`crate::FontFace::text_features`]). `default` is the glyph the character has with none of its
/// own alternate features. For `liga`, `dlig` and `calt`: the longest ligature the feature makes of
/// the character and the ones after it, then the glyph the character takes with the feature on, or
/// with it off (the character's own glyph in place of a ligature or a contextual form). The
/// characters keep their alternate features there; when they have any, the same is tried without
/// them. A ligature that neither `-liga` nor `-dlig` takes apart is tried with both. For `aalt`,
/// `salt`, the stylistic sets and `swsh`: the form each value of the feature gives the character in
/// place of its other alternate features, then the longest ligature, with the characters' other
/// alternate features and else without them. The text is set once for the glyph the character has
/// now and then for at most [`MAX_TRIALS`] trials.
fn found_in_text(db: &FontDb, face: &FontFace, text: &TextObject, (start, end): (usize, usize), default: Drawn) -> Vec<ContextAlternate> {
    let plain = text.plain_text();
    // Where a mark's glyph comes before the letter's (a vowel sign drawn first), the letter's own
    // glyph is not the one `default` gives.
    if plain[start..end].chars().skip(1).any(|c| face.glyph_for(c) == default.gid) {
        return vec![];
    }
    // The glyph with the alternate features the character has.
    let Some((resting, _)) = drawn_with(db, text, start..end, &[], Others::Keep, start) else { return vec![] };
    let mut left = MAX_TRIALS;
    let mut trial = |bytes: Range<usize>, tags: &[&str], others: Others| {
        left = left.checked_sub(1)?;
        drawn_with(db, text, bytes, tags, others, start).filter(|(d, _)| others == Others::Off || d.gid != resting.gid)
    };
    let mut out: Vec<ContextAlternate> = vec![];
    let mut add = |tag: &str, drawn: Drawn, change: FeatureChange, feature: [u8; 4]| {
        let new = drawn.font == default.font && drawn.gid != default.gid && drawn.gid != 0;
        // The glyph stands for exactly the characters the change is made on.
        let own = drawn.byte == start && drawn.len == change.bytes.len();
        if new && own && !out.iter().any(|a| a.gid == drawn.gid) {
            out.push(ContextAlternate { gid: drawn.gid, feature, apply: Some(tag.to_string()), change: Some(change) });
        }
    };
    let single = default.len == end - start;
    // A ligature of the character and its marks.
    let joined = single && default.glyphs < plain[start..end].chars().count();
    // Where a ligature that starts at the character is looked for ([`ligature`]).
    let mut stops: Vec<usize> = vec![];
    if default.byte == start && end < plain.len() {
        stops.extend(plain[end..].grapheme_indices(true).take(MAX_JOINED).map(|(i, g)| end + i + g.len()));
        stops.push(plain.len());
        stops.dedup();
        stops.reverse();
    }
    let styled = text.runs.iter().flat_map(|r| &r.style.features).any(|t| is_alternate_feature(t) && !t.starts_with('-'));
    let ways: &[Others] = if styled { &[Others::Keep, Others::Off] } else { &[Others::Keep] };
    let (switches, sets): (Vec<[u8; 4]>, Vec<[u8; 4]>) =
        face.text_features().iter().partition(|f| std::str::from_utf8(*f).is_ok_and(|name| !is_alternate_feature(name)));
    for &others in ways {
        let mut apart = single && !joined;
        for &feature in &switches {
            let Ok(name) = std::str::from_utf8(&feature) else { continue };
            if let Some((drawn, change)) = ligature(&mut trial, (start, end), &stops, name, others) {
                add(name, drawn, change, feature);
            }
            for tag in [name.to_string(), format!("-{name}")] {
                if let Some((drawn, change)) = trial(start..end, &[&tag], others) {
                    apart |= drawn.len == end - start && (!joined || drawn.glyphs > default.glyphs);
                    add(&tag, drawn, change, feature);
                }
            }
        }
        if !apart && let Some((drawn, change)) = trial(start..end, &["-liga", "-dlig"], others) {
            add("-liga -dlig", drawn, change, *b"liga");
        }
    }
    for &feature in &sets {
        let Ok(name) = std::str::from_utf8(&feature) else { continue };
        if single {
            let mut idle = 0;
            let mut first = default.gid;
            for value in 1..=MAX_CONTEXT_VALUES {
                let tag = if value == 1 { name.to_string() } else { format!("{name}={value}") };
                let Some((drawn, change)) = trial(start..end, &[&tag], Others::Off) else { break };
                // A value past the font's alternates draws the default glyph.
                idle = if drawn.gid == default.gid { idle + 1 } else { 0 };
                // A substitution by one glyph draws it at any value.
                if idle == MAX_IDLE_VALUES || (value == 2 && idle == 0 && drawn.gid == first) {
                    break;
                }
                if value == 1 {
                    first = drawn.gid;
                }
                add(&tag, drawn, change, feature);
            }
        }
        if let Some((drawn, change)) = ways.iter().find_map(|&others| ligature(&mut trial, (start, end), &stops, name, others)) {
            add(name, drawn, change, feature);
        }
    }
    out
}

/// The longest ligature that feature `name` makes of the character at bytes `start..end` and the
/// ones after it, found with `trial`. The feature from `start` to each byte of `stops` in turn shows
/// how many characters the ligature takes: the end of the text first, then nearer ones, where the
/// characters after it cannot join each other first. It counts when it is also drawn with the
/// feature on just its characters.
fn ligature(
    trial: &mut impl FnMut(Range<usize>, &[&str], Others) -> Option<(Drawn, FeatureChange)>,
    (start, end): (usize, usize),
    stops: &[usize],
    name: &str,
    others: Others,
) -> Option<(Drawn, FeatureChange)> {
    for &stop in stops {
        let Some(found) = trial(start..stop, &[name], others).filter(|(d, _)| d.byte == start && d.len > end - start) else { continue };
        let own = start..start + found.0.len;
        if own.end == stop {
            return Some(found);
        }
        if let Some(own) = trial(own, &[name], others).filter(|(d, _)| *d == found.0) {
            return Some(own);
        }
    }
    None
}

/// The alternate glyphs of the character at `byte` of `text` as it stands in its word, from the
/// glyph the shaper makes for it there, and the feature value that draws each on that character
/// alone. The character's own alternate features (`salt`, `ss01`…) are left out when the default
/// glyph is found; each alternate's feature is tried on the character in its word, and the one
/// that draws that glyph there is its `apply` (`salt` before the stylistic sets, `swsh` and
/// `aalt`; a glyph no feature of the font draws in this position has none). After them come the
/// glyphs that ligature and contextual substitutions draw there with a feature turned on or off
/// ([`ContextAlternate::change`]): a ligature is offered on its first character, and the glyph
/// without it on each of its characters. A letter with marks on it has the letter's alternates that a
/// feature draws, each changed with its marks; where a `liga` or `dlig` ligature joins it with a
/// mark, that ligature is turned off for the ones it keeps from being drawn. `None` when `byte` is
/// not a character of the text or the layout holds no glyph for it. Only the word is shaped (up to
/// 256 characters each side, and up to 32 to find ligatures and contextual forms), so the cost does
/// not grow with the text. It is set at most 512 times for the values of the alternates the font
/// lists and 256 times to find ligatures and contextual forms. The glyph drawn now, the default glyph
/// and [`ContextAlternates::reset`] take up to seven more, one for each alternate feature on the
/// character, and up to three to take a ligature of the character and its marks apart.
pub fn alternates_in_context(db: &FontDb, text: &TextObject, byte: usize) -> Option<ContextAlternates> {
    let plain = text.plain_text();
    let ch = plain.get(byte..)?.chars().next()?;
    let end = byte + ch.len_utf8();
    let Range { start, end: stop } = word_around(&plain, byte..end);
    let probe = alone(text, &plain, start..stop, byte);
    let (a, b) = (byte - start, end - start);
    let now = glyph_at(db, &probe, a)?;
    // The part of the word near the character, which is taken with the marks on it.
    let word = &plain[start..stop];
    let from = word[..a].char_indices().rev().take(MAX_NEAR).last().map_or(a, |(i, _)| i);
    let to = word[b..].char_indices().take(MAX_NEAR).last().map_or(b, |(i, c)| b + i + c.len_utf8());
    let marked = word[from..to].grapheme_indices(true).find(|(i, _)| from + i == a).map_or(b, |(_, g)| a + g.len());
    let own = |probe: &TextObject, tag: Option<&str>| {
        let mut p = probe.clone();
        edit::style_range(&mut p.runs, a, b, |st| {
            st.glyph_alternate = None;
            st.features.retain(|t| !is_alternate_feature(t));
            st.features.extend(tag.map(str::to_string));
        });
        glyph_at(db, &p, a)
    };
    let drawn = own(&probe, None)?;
    let (default_font, default) = (drawn.font, drawn.gid);
    let face = db.face_by_id(default_font)?;
    // A glyph that more than the character makes (a ligature) has no alternates of its own here.
    let alone = drawn.len == ch.len_utf8();
    let subs = if alone { face.substitutions(default) } else { vec![] };
    let mut alternates: Vec<ContextAlternate> = vec![];
    // Trials that leave no glyph count too: a font's substitution can take the glyph away.
    let draws = |tag: String| own(&probe, Some(&tag)).filter(|d| d.font == default_font).map(|d| (tag, d.gid));
    let tried: Vec<(String, u32)> = candidate_tags(&subs, MAX_CANDIDATES).into_iter().filter_map(draws).collect();
    for GlyphAlternate { gid, feature } in crate::fontdb::listed(&subs, default) {
        let apply = drawing_tag(&tried, gid).and_then(|i| tried.get(i)).map(|(tag, _)| tag.clone());
        alternates.push(ContextAlternate { gid, feature, apply, change: None });
    }
    // From bytes counted from `by` to bytes of the text.
    let moved = |c: FeatureChange, by: usize| FeatureChange { bytes: c.bytes.start + by..c.bytes.end + by, ..c };
    // The glyph of the character with only marks on it, which take each change with the character. A
    // vowel sign can be drawn first: one the font does not class as a mark is not taken for one.
    let classes = crate::harakat::mark_classes(&face);
    let mark = |gid: u32| classes.as_ref().is_some_and(|classes| classes.get(skrifa::GlyphId::new(gid)) == 3);
    let marks_only = !mark(default) && word[b..marked].chars().all(|c| mark(face.glyph_for(c)));
    if !alone && marks_only && drawn.byte == a && drawn.len == marked - a {
        // A glyph that takes in the next character too is not the character's.
        let whole = |d: &Drawn| d.font == default_font && d.byte == a && d.len == marked - a;
        let with = |tags: &[&str]| drawn_with(db, &probe, a..marked, tags, Others::Off, a).filter(|(d, _)| whole(d));
        // The glyphs whose alternates are the character's, each with the features to turn off for it:
        // the default glyph, and the character's own where a ligature with a mark hides it.
        let mut forms: Vec<(&[&str], u32)> = vec![(&[], default)];
        if drawn.glyphs < word[a..marked].chars().count() {
            let (mut most, mut apart) = (drawn.glyphs, None);
            let ligatures: [&[&str]; 3] = [&["-liga"], &["-dlig"], &["-liga", "-dlig"]];
            for offs in ligatures {
                if let Some((d, _)) = with(offs)
                    && d.glyphs > most
                    && d.gid != default
                    && !mark(d.gid)
                {
                    (most, apart) = (d.glyphs, Some((offs, d.gid)));
                }
            }
            forms.extend(apart);
        }
        let mut left = MAX_CANDIDATES;
        for (offs, form) in forms {
            let subs = face.substitutions(form);
            let listed = crate::fontdb::listed(&subs, form);
            let wanted = |gid: u32| gid != default && gid != form && listed.iter().any(|l| l.gid == gid);
            // A feature can draw its glyph before a ligature forms: it is tried alone first.
            let ways: Vec<&[&str]> = if offs.is_empty() { vec![offs] } else { vec![&[], offs] };
            let mut tried: Vec<(String, u32)> = vec![];
            let mut changes: Vec<(String, FeatureChange)> = vec![];
            for tag in candidate_tags(&subs, left / ways.len()) {
                left = left.saturating_sub(ways.len());
                let drawn = ways.iter().find_map(|offs| {
                    let tags: Vec<&str> = offs.iter().copied().chain([tag.as_str()]).collect();
                    with(&tags).filter(|(d, _)| wanted(d.gid)).map(|(d, change)| (d.gid, tags.join(" "), change))
                });
                if let Some((gid, tags, change)) = drawn {
                    tried.push((tag, gid));
                    changes.push((tags, change));
                }
            }
            for &GlyphAlternate { gid, feature } in &listed {
                // A glyph no feature draws is left out: as a glyph choice it would come apart from the
                // marks.
                let Some((tags, change)) = drawing_tag(&tried, gid).and_then(|i| changes.get(i)) else { continue };
                if !alternates.iter().any(|x| x.gid == gid) {
                    let change = Some(moved(change.clone(), start));
                    alternates.push(ContextAlternate { gid, feature, apply: Some(tags.clone()), change });
                }
            }
        }
    }
    let mut near = probe.clone();
    near.runs = edit::slice_runs(&probe.runs, from, to);
    let (at, near_end) = (a - from, marked - from);
    let in_near = drawn_with(db, &near, at..near_end, &[], Others::Off, at).map(|(d, _)| d).filter(|d| (d.font, d.gid) == (default_font, default));
    for mut found in in_near.map(|d| found_in_text(db, &face, &near, (at, near_end), d)).unwrap_or_default() {
        found.change = found.change.map(|c| moved(c, start + from));
        match alternates.iter_mut().find(|x| x.gid == found.gid) {
            // Listed already: a glyph no feature drew takes the feature found here, unless that
            // draws other characters with it too.
            Some(listed) => {
                if listed.apply.is_none() && found.change.as_ref().is_some_and(|c| c.bytes == (byte..start + marked)) {
                    *listed = found;
                }
            }
            None => alternates.push(found),
        }
    }
    // On all the characters the glyph drawn now stands for, those of the selected character's features
    // that keep the default glyph from being drawn when turning them off is enough (none of them when
    // a glyph choice alone does), else all the features there, else on the character.
    let all = now.byte..now.byte + now.len;
    let resets = |bytes: Range<usize>, offs: &[String], others: Others| {
        let tags: Vec<&str> = offs.iter().map(String::as_str).collect();
        let (glyph, change) = drawn_with(db, &probe, bytes, &tags, others, a)?;
        (glyph.gid == default).then_some(change)
    };
    let turns_off = |change: &FeatureChange| !change.changes.is_empty();
    let reset = if now.gid == default {
        None
    } else {
        let features: Vec<String> = edit::slice_runs(&probe.runs, a, b).into_iter().flat_map(|r| r.style.features).collect();
        let mut offs = alternate_changes(&features, None);
        let mut least = resets(all.clone(), &offs, Others::Keep).filter(turns_off);
        for off in offs.clone() {
            if least.is_none() {
                break;
            }
            let fewer: Vec<String> = offs.iter().filter(|o| **o != off).cloned().collect();
            if let Some(change) = resets(all.clone(), &fewer, Others::Keep) {
                (least, offs) = (Some(change), fewer);
            }
        }
        let every = |bytes| resets(bytes, &[], Others::Off).filter(turns_off);
        least.or_else(|| every(all)).or_else(|| every(a..b))
    };
    let reset = reset.map(|change| moved(change, start));
    Some(ContextAlternates { font_id: default_font, default, current: now.gid, reset, alternates })
}
