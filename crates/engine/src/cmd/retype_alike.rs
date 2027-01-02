//! The script of letters that a font draws alike in Latin, Greek and Cyrillic.
//!
//! A Cyrillic с and a Latin c have one outline in most fonts, so a shape does not tell which of them it is. The letters
//! beside it do: a word with a letter that only one of the scripts has is set in that script. These rules are VectorCraft's
//! own.

use std::collections::HashMap;
use std::ops::Range;

use kurbo::{BezPath, PathEl, Point};
use unicode_script::{Script, UnicodeScript as _};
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
    SCRIPTS.iter().position(|s| *s == script).filter(|_| c.is_alphabetic())
}

/// Is `c` a letter of a language that most text of its script is in? Only these take the place of another letter: a font
/// can draw rare letters, such as the Cyrillic we (U+051D), like letters that every Latin text has.
fn is_usual(c: char) -> bool {
    matches!(
        u32::from(c),
        // Latin: English and the languages of Europe. Greek: modern. Cyrillic: Russian, Ukrainian, Belarusian, Bulgarian
        // and the je of Serbian.
        0x41..=0x5A | 0x61..=0x7A | 0xC0..=0x24F | 0x386..=0x3CE | 0x401 | 0x406..=0x408 | 0x410..=0x44F | 0x451 | 0x456..=0x458
    )
}

/// The letters of a font that are drawn alike.
struct Alike {
    forms: Vec<Forms>,
    /// By glyph, its place in `forms`.
    of: HashMap<u32, usize>,
}

impl Alike {
    fn new(face: &FontFace) -> Self {
        let db = FontDb::global();
        let mut alike = Alike { forms: vec![], of: HashMap::new() };
        let mut drawn: HashMap<Vec<u64>, usize> = HashMap::new();
        for &(c, gid) in face.mapped_chars().iter().filter(|(c, _)| is_usual(*c)) {
            let Some(script) = script_of(c) else { continue };
            let at = *alike.of.entry(gid).or_insert_with(|| {
                *drawn.entry(outline_bits(&db.outline_uncached(face, gid))).or_insert_with(|| {
                    alike.forms.push([None; 3]);
                    alike.forms.len() - 1
                })
            });
            if let Some(form) = alike.forms.get_mut(at).and_then(|forms| forms.get_mut(script)) {
                form.get_or_insert((c, gid));
            }
        }
        alike
    }

    /// The letters drawn like letter `c`, glyph `gid`, itself among them, and the place in [`SCRIPTS`] of its script.
    /// None when `c` is no letter of these scripts.
    fn forms(&self, c: char, gid: u32) -> Option<(usize, Forms)> {
        let script = script_of(c)?;
        let mut forms = self.of.get(&gid).and_then(|at| self.forms.get(*at)).copied().unwrap_or_default();
        *forms.get_mut(script)? = Some((c, gid));
        Some((script, forms))
    }
}

/// The elements of `outline` as numbers: the same for outlines that are drawn alike.
fn outline_bits(outline: &BezPath) -> Vec<u64> {
    let mut bits = vec![];
    for el in outline.elements() {
        let (kind, points): (u64, [Option<Point>; 3]) = match *el {
            PathEl::MoveTo(p) => (0, [Some(p), None, None]),
            PathEl::LineTo(p) => (1, [Some(p), None, None]),
            PathEl::QuadTo(a, p) => (2, [Some(a), Some(p), None]),
            PathEl::CurveTo(a, b, p) => (3, [Some(a), Some(b), Some(p)]),
            PathEl::ClosePath => (4, [None; 3]),
        };
        bits.push(kind);
        // Adding 0 makes one number of 0 and -0.
        bits.extend(points.iter().flatten().flat_map(|p| [(p.x + 0.0).to_bits(), (p.y + 0.0).to_bits()]));
    }
    bits
}

/// The script that the letters with `forms` show: that of the letters that no other script has, when these are all of one
/// script and there are as many as [`SHOWN_BY`] asks for.
fn shown(forms: &[Option<(usize, Forms)>]) -> Option<usize> {
    let mut count = [0usize; 3];
    for (script, forms) in forms.iter().flatten() {
        if forms.iter().flatten().count() == 1
            && let Some(n) = count.get_mut(*script)
        {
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

/// Line `l` with the letters of each word in the script that the word shows, or else the whole line ([`shown`]), when that
/// changes a letter. A letter that is not drawn alike in that script stays.
fn respelled(l: &Line, alike: &Alike) -> Option<Line> {
    let forms: Vec<Option<(usize, Forms)>> = l.matches.iter().map(|m| alike.forms(m.ch, m.gid)).collect();
    let of_line = shown(&forms);
    let mut line = l.clone();
    let mut changed = false;
    for word in words(&l.text) {
        let (Some(forms), Some(matches)) = (forms.get(word.clone()), line.matches.get_mut(word)) else { return None };
        let Some(script) = shown(forms).or(of_line) else { continue };
        for (m, forms) in matches.iter_mut().zip(forms) {
            if let Some((own, forms)) = forms
                && *own != script
                && let Some((ch, gid)) = forms.get(script).copied().flatten()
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
    // Lines of Latin letters alone stay as they are, and no font is read for them.
    if !lines.iter().flat_map(|l| &l.matches).any(|m| script_of(m.ch).is_some_and(|script| script > 0)) {
        return;
    }
    let mut faces: HashMap<u32, Alike> = HashMap::new();
    for l in lines {
        let alike = faces.entry(l.face.id()).or_insert_with(|| Alike::new(&l.face));
        if let Some(line) = respelled(l, alike).filter(|line| draws_as_far(line, l, system_layout)) {
            *l = line;
        }
    }
}

#[cfg(test)]
#[path = "retype_alike_tests.rs"]
mod tests;
