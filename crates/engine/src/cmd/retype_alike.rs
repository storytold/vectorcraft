//! The script of letters that a font draws alike in Latin, Greek and Cyrillic.
//!
//! A Cyrillic с and a Latin c have one outline in most fonts, so a shape does not tell which of them it is. The letters
//! beside it do: a word with a letter that only one of the scripts has is set in that script. These rules are VectorCraft's
//! own.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::ops::Range;
use std::sync::Arc;

use kurbo::{PathEl, Point};
use unicode_script::{Script, UnicodeScript as _};
use vectorcraft_text::retype::is_combining_mark;
use vectorcraft_text::{FontDb, FontFace};

use super::{Line, draws_as_far};

/// The scripts whose letters are told apart.
const SCRIPTS: [Script; 3] = [Script::Latin, Script::Greek, Script::Cyrillic];

/// How many letters that no other script has show that a word or a line is in each of [`SCRIPTS`]. One Greek letter
/// alone can be a sign of a formula, as in ΔT.
const SHOWN_BY: [usize; 3] = [1, 2, 1];

/// The letter of each of [`SCRIPTS`] that is drawn as one outline, with its glyph.
type Forms = [Option<(char, u32)>; 3];

/// The place in [`SCRIPTS`] of the script of letter `c`.
fn script_of(c: char) -> Option<usize> {
    let script = c.script();
    SCRIPTS.iter().position(|s| *s == script).filter(|_| c.is_alphabetic() && !is_combining_mark(c))
}

/// Is `c` a letter of a language that most text of its script is in? Only these take the place of another letter: a font
/// can draw rare letters, such as the Cyrillic we (U+051D), like letters that every Latin text has.
fn is_usual(c: char) -> bool {
    matches!(
        u32::from(c),
        // Latin: English and the languages of Europe, with the comma letters of Romanian. Greek: modern. Cyrillic:
        // Russian, Ukrainian, Belarusian, Bulgarian and the je of Serbian.
        0x41..=0x5A | 0x61..=0x7A | 0xC0..=0x17F | 0x218..=0x21B | 0x386..=0x3CE | 0x401 | 0x406..=0x408 | 0x410..=0x44F | 0x451 | 0x456..=0x458
    )
}

/// The micro sign, which fonts draw like the Greek mu and Unicode counts to no script.
const MICRO: char = '\u{B5}';

/// A letter of a line.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Letter {
    /// The place in [`SCRIPTS`] of its script. The micro sign has none.
    own: Option<usize>,
    /// The [usual](is_usual) letters drawn like it, itself among them when it is one.
    forms: Forms,
}

impl Letter {
    /// The place in [`SCRIPTS`] of the script that the letter shows: that of the only usual letter drawn like it, or its
    /// own when there is none. So a shape that Inter draws both as a small capital B (U+0299) and as the Cyrillic ve
    /// shows Cyrillic.
    fn shows(&self) -> Option<usize> {
        let own = self.own?;
        let mut usual = self.forms.iter().enumerate().filter(|(_, form)| form.is_some()).map(|(script, _)| script);
        match (usual.next(), usual.next()) {
            (None, _) => Some(own),
            (only, None) => only,
            _ => None,
        }
    }
}

/// The usual letters of a font, those of one outline together.
struct Alike {
    face: Arc<FontFace>,
    /// By the [key](outline_key) of their outline.
    of: HashMap<(usize, u64), Forms>,
}

impl Alike {
    fn new(face: &Arc<FontFace>) -> Self {
        let mut alike = Alike { face: face.clone(), of: HashMap::new() };
        for &(c, gid) in face.mapped_chars().iter().filter(|(c, _)| is_usual(*c)) {
            let Some(script) = script_of(c) else { continue };
            if let Some(form) = alike.of.entry(outline_key(face, gid)).or_default().get_mut(script) {
                form.get_or_insert((c, gid));
            }
        }
        alike
    }

    /// Letter `c`, glyph `gid` of the font. None when it is no letter of these scripts.
    fn letter(&self, c: char, gid: u32) -> Option<Letter> {
        let own = script_of(c);
        if own.is_none() && c != MICRO {
            return None;
        }
        Some(Letter { own, forms: self.of.get(&outline_key(&self.face, gid)).copied().unwrap_or_default() })
    }
}

/// How many elements the outline of glyph `gid` of `face` has, and a hash of them: the same for glyphs that are drawn
/// alike.
fn outline_key(face: &FontFace, gid: u32) -> (usize, u64) {
    let outline = FontDb::global().outline_uncached(face, gid);
    let mut hash = DefaultHasher::new();
    for el in outline.elements() {
        let (kind, points): (u64, [Option<Point>; 3]) = match *el {
            PathEl::MoveTo(p) => (0, [Some(p), None, None]),
            PathEl::LineTo(p) => (1, [Some(p), None, None]),
            PathEl::QuadTo(a, p) => (2, [Some(a), Some(p), None]),
            PathEl::CurveTo(a, b, p) => (3, [Some(a), Some(b), Some(p)]),
            PathEl::ClosePath => (4, [None; 3]),
        };
        kind.hash(&mut hash);
        for p in points.iter().flatten() {
            // Adding 0 makes one number of 0 and -0.
            [(p.x + 0.0).to_bits(), (p.y + 0.0).to_bits()].hash(&mut hash);
        }
    }
    (outline.elements().len(), hash.finish())
}

/// The script that `letters` show: that of those that show one ([`Letter::shows`]), when these are all of one script and
/// there are as many as [`SHOWN_BY`] asks for.
fn shown(letters: &[Option<Letter>]) -> Option<usize> {
    let mut count = [0usize; 3];
    for script in letters.iter().flatten().filter_map(Letter::shows) {
        if let Some(n) = count.get_mut(script) {
            *n += 1;
        }
    }
    let mut present = count.iter().zip(SHOWN_BY).enumerate().filter(|(_, (n, _))| **n > 0);
    let (script, (n, least)) = present.next()?;
    (present.next().is_none() && *n >= least).then_some(script)
}

/// The glyphs of each word of `text`, a line whose every character but the spaces is one glyph.
fn words(text: &str) -> Vec<Range<usize>> {
    let mut at = 0;
    let ranges = text.split(' ').map(|word| {
        let start = at;
        at += word.chars().count();
        start..at
    });
    ranges.filter(|word| !word.is_empty()).collect()
}

/// The script of each of the glyphs of a word, whose characters are `chars` and whose letters are `letters`: the one that
/// the letters between two signs or digits show ([`shown`]), as on each side of a slash, or else those between two signs
/// that are no apostrophes, or else the whole word, or else `of_line`, that of its line. Combining marks are no signs.
fn scripts_of_word(chars: &[char], letters: &[Option<Letter>], of_line: Option<usize>) -> Vec<Option<usize>> {
    let of_word = shown(letters).or(of_line);
    // What the letters of each part show, where the characters that `joins` takes do not end a part.
    let of_parts = |joins: fn(char) -> bool| -> Vec<Option<usize>> {
        let glyphs: Vec<(bool, Option<Letter>)> = chars.iter().zip(letters).map(|(c, letter)| (joins(*c) || letter.is_some(), *letter)).collect();
        let script_of_part = |part: &[(bool, Option<Letter>)]| shown(&part.iter().map(|(_, letter)| *letter).collect::<Vec<_>>());
        glyphs.chunk_by(|a, b| a.0 == b.0).flat_map(|part| std::iter::repeat_n(script_of_part(part), part.len())).collect()
    };
    let between_signs = of_parts(is_combining_mark);
    let across_apostrophes = of_parts(|c| is_combining_mark(c) || matches!(c, '\'' | '\u{2019}' | '\u{2BC}'));
    between_signs.into_iter().zip(across_apostrophes).map(|(part, longer)| part.or(longer).or(of_word)).collect()
}

/// Line `l` with each letter in the script of its place in the line ([`scripts_of_word`]), when that changes a letter. A
/// letter that is not drawn alike in that script stays.
fn respelled(l: &Line, alike: &Alike) -> Option<Line> {
    let letters: Vec<Option<Letter>> = l.matches.iter().map(|m| alike.letter(m.ch, m.gid)).collect();
    let of_line = shown(&letters);
    let mut line = l.clone();
    let mut changed = false;
    for word in words(&l.text) {
        let (Some(letters), Some(matches)) = (letters.get(word.clone()), line.matches.get_mut(word)) else { return None };
        let chars: Vec<char> = matches.iter().map(|m| m.ch).collect();
        let scripts = scripts_of_word(&chars, letters, of_line);
        for ((m, letter), script) in matches.iter_mut().zip(letters).zip(scripts) {
            if let (Some(letter), Some(script)) = (letter, script)
                && letter.own != Some(script)
                && let Some((ch, gid)) = letter.forms.get(script).copied().flatten()
            {
                (m.ch, m.gid) = (ch, gid);
                changed = true;
            }
        }
    }
    if !changed {
        return None;
    }
    let mut chars = line.matches.iter().map(|m| m.ch);
    line.text = l.text.chars().map(|c| if c == ' ' { c } else { chars.next().unwrap_or(c) }).collect();
    line.refit();
    Some(line)
}

/// Sets the letters of `lines` that their font draws alike in several scripts in the script of the letters beside them, on
/// each line that type draws as much of then.
pub(super) fn respell(lines: &mut [Line], system_layout: bool) {
    // A line of usual Latin letters alone stays as it is, and no font is read for it.
    let may_change = |c: char| script_of(c).is_some_and(|script| script > 0 || !is_usual(c));
    let mut faces: HashMap<u32, Alike> = HashMap::new();
    for l in lines.iter_mut().filter(|l| l.matches.iter().any(|m| may_change(m.ch))) {
        let alike = faces.entry(l.face.id()).or_insert_with(|| Alike::new(&l.face));
        if let Some(line) = respelled(l, alike).filter(|line| draws_as_far(line, l, system_layout)) {
            *l = line;
        }
    }
}

#[cfg(test)]
#[path = "retype_alike_tests.rs"]
mod tests;
