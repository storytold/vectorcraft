//! The order in which the characters of a show operator are typed. A show operator draws its glyphs from
//! left to right, and type holds its characters in reading order: Hebrew and Arabic letters are turned
//! round, as in PDF import, and the layout draws them where the file does.

use std::collections::BTreeMap;
use std::ops::Range;

use craft_geom::Vec2;
use vectorcraft_doc::{ParaDirection, TextObject};
use vectorcraft_text::{mirrored_char, retype::is_nonspacing_mark};

/// The characters of a string's codes in the order they are typed ([`Self::of`]).
pub(super) struct Typed<'a> {
    /// The characters in the order the codes are shown in.
    shown: &'a str,
    /// The codes: each a value and how many of the characters it stands for.
    pub codes: &'a [(u32, usize)],
    /// The characters as they are typed.
    pub text: String,
    /// Which of the shown characters each typed one is, when the text has right-to-left ones.
    order: Option<Vec<usize>>,
    /// Where the layout draws each of the shown characters, counted from the left, then.
    drawn_at: Vec<usize>,
    /// The paragraph direction the text shows in as the file draws it, then.
    direction: Option<ParaDirection>,
    /// Is the text laid out with its codes in the order the file shows them in? Some text of both
    /// directions isn't, as a Latin letter, a Hebrew one and a number: its codes are then set one by one.
    pub in_place: bool,
    /// Is a bracket typed as the one that mirrors the one drawn?
    pub mirrors: bool,
    /// The form of each registered, copyright and trademark sign whose glyph's name tells one, by code.
    /// `None` when it is the one that the current font gives the code.
    pub forms: Option<&'a BTreeMap<u32, char>>,
}

impl<'a> Typed<'a> {
    /// `shown`, the characters of codes `codes` in
    /// the order the codes are shown in, along a line, or down a column when `vertical`. The characters of
    /// one code keep their order: they are a ligature's, as it is typed. So do a letter and the marks that
    /// the codes after it show over it.
    pub fn of(shown: &'a str, codes: &'a [(u32, usize)], vertical: bool) -> Self {
        // Text with a paragraph break stays as it is, as each paragraph has an order of its own.
        let turned = if vertical || shown.contains(breaks_paragraph) { None } else { vectorcraft_text::logical_order(shown) };
        let Some((order, rtl)) = turned.filter(|(order, _)| order.len() == shown.chars().count()) else {
            let text = shown.to_string();
            return Self { shown, codes, text, order: None, drawn_at: vec![], direction: None, in_place: true, mirrors: false, forms: None };
        };
        let mut chars: Vec<char> = shown.chars().collect();
        let right_to_left = vectorcraft_text::set_right_to_left(shown, None);
        let mut mirrors = false;
        let mut start = 0;
        for &(_, n) in codes.iter().filter(|(_, n)| *n > 0) {
            if let (1, Some(true), Some(c)) = (n, right_to_left.get(start), chars.get_mut(start))
                && let Some(bracket) = mirrored_char(*c)
            {
                *c = bracket;
                mirrors = true;
            }
            start += n;
        }
        let mut code_of = Vec::with_capacity(chars.len());
        for (_, n) in code_groups(shown, codes) {
            // The interpreter's memory limit keeps character indices within u32.
            let Ok(start) = u32::try_from(code_of.len()) else { break };
            code_of.extend(std::iter::repeat_n(start, n));
        }
        let typed: Vec<usize> = groups_in_order(order, &code_of).flatten().collect();
        let text: String = typed.iter().filter_map(|&i| chars.get(i)).collect();
        let direction = Some(if rtl { ParaDirection::RightToLeft } else { ParaDirection::LeftToRight });
        // The code of each character as the layout draws them, against the code the file shows there.
        let drawn = vectorcraft_text::drawn_order(&text, direction);
        let code_drawn = |j: &usize| typed.get(*j).and_then(|i| code_of.get(*i));
        let in_place = drawn.iter().map(code_drawn).eq(code_of.iter().map(Some));
        let mut drawn_at = vec![0; typed.len()];
        for (place, j) in drawn.iter().enumerate() {
            if let Some(at) = typed.get(*j).and_then(|i| drawn_at.get_mut(*i)) {
                *at = place;
            }
        }
        Self { shown, codes, text, order: Some(typed), drawn_at, direction, in_place, mirrors, forms: None }
    }

    /// The same text with `forms` as the forms of its signs ([`Self::forms`]).
    pub fn with_forms(self, forms: &'a BTreeMap<u32, char>) -> Self {
        Self { forms: Some(forms), ..self }
    }

    /// Return the characters in the order the codes are shown.
    pub fn shown(&self) -> &'a str {
        self.shown
    }

    /// Flag the first character of each code in typing order.
    pub fn code_starts(&self) -> impl Iterator<Item = bool> + '_ {
        let starts = self.codes.iter().flat_map(|&(_, n)| (0..n).map(|i| i == 0));
        let shown: Vec<bool> = starts.collect();
        (0..shown.len()).map(move |i| {
            let at = self.order.as_ref().and_then(|order| order.get(i)).copied().unwrap_or(i);
            shown.get(at) == Some(&true)
        })
    }

    /// The value of the code of each character, in typing order.
    pub fn code_values(&self) -> impl Iterator<Item = Option<u32>> + '_ {
        let shown: Vec<u32> = self.codes.iter().flat_map(|&(code, n)| std::iter::repeat_n(code, n)).collect();
        (0..shown.len()).map(move |i| {
            let at = self.order.as_ref().and_then(|order| order.get(i)).copied().unwrap_or(i);
            shown.get(at).copied()
        })
    }

    /// Give the paragraph of `t`, which holds this text, the direction it shows in.
    pub fn direct(&self, t: &mut TextObject) {
        t.para.direction = self.direction;
    }

    /// Does the text have right-to-left characters?
    pub fn is_turned(&self) -> bool {
        self.order.is_some()
    }

    /// Is this a right-to-left paragraph, which the layout sets with the spaces at its left end before
    /// its start?
    pub fn is_right_to_left(&self) -> bool {
        self.direction == Some(ParaDirection::RightToLeft)
    }

    /// Which of the shown characters `own` of one code the layout draws at the code's right end: the last, or
    /// the first of right-to-left ones. In a code of both directions it can be one between them.
    pub fn right_end(&self, own: Range<usize>) -> usize {
        let last = own.end.saturating_sub(1);
        // Of equal places, as in text with nothing right to left, the last is taken.
        own.max_by_key(|&i| self.drawn_at.get(i)).unwrap_or(last)
    }

    /// `values`, one for each typed character, in the order the characters are shown in.
    pub fn as_shown(&self, values: Vec<f64>) -> Vec<f64> {
        let Some(order) = &self.order else { return values };
        let mut shown = vec![0.0; values.len()];
        for (&i, value) in order.iter().zip(values) {
            if let Some(slot) = shown.get_mut(i) {
                *slot = value;
            }
        }
        shown
    }

    /// `values`, one for each shown character, in the order the characters are typed in.
    pub fn as_typed(&self, values: Vec<f64>) -> Vec<f64> {
        match &self.order {
            Some(order) => order.iter().map(|&i| values.get(i).copied().unwrap_or(0.0)).collect(),
            None => values,
        }
    }

    /// How far the codes, which move the point as `moves` say, move it over the spaces at the left end of a
    /// right-to-left paragraph.
    pub fn before_start(&self, moves: impl Iterator<Item = Vec2>) -> Vec2 {
        let blanks = self.shown.chars().take_while(|c| is_blank(*c)).count();
        if !self.is_right_to_left() || blanks == 0 {
            return Vec2::ZERO;
        }
        let mut chars = 0;
        let mut over = Vec2::ZERO;
        for (&(_, n), moved) in self.codes.iter().zip(moves) {
            chars += n;
            if chars > blanks {
                break;
            }
            // Codes without a character before the first one move the whole type.
            if chars > 0 {
                over += moved;
            }
        }
        over
    }
}

/// Does `c` end a paragraph for the order of right-to-left text (bidirectional class B)?
fn breaks_paragraph(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{1C}'..='\u{1E}' | '\u{85}' | '\u{2029}')
}

/// Visit each group at the first occurrence of any of its characters.
fn groups_in_order(order: Vec<usize>, groups: &[u32]) -> impl Iterator<Item = Range<usize>> + '_ {
    let mut placed = vec![false; groups.len()];
    order.into_iter().filter_map(move |i| {
        let start = *groups.get(i)? as usize;
        let seen = placed.get_mut(start)?;
        if std::mem::replace(seen, true) {
            return None;
        }
        let len = groups.get(start..)?.iter().take_while(|&&index| index as usize == start).count();
        Some(start..start + len)
    })
}

/// Each code's character count and whether it starts with a mark.
pub(super) fn mark_codes<'a>(shown: &'a str, codes: &'a [(u32, usize)]) -> impl Iterator<Item = (usize, bool)> + 'a {
    let mut chars = shown.chars();
    codes.iter().map(move |&(_, n)| {
        let mark = n > 0 && chars.clone().next().is_some_and(is_nonspacing_mark);
        chars.by_ref().take(n).for_each(drop);
        (n, mark)
    })
}

/// Keep marks and any intervening empty codes with the preceding characters.
pub(super) fn code_groups<'a>(shown: &'a str, codes: &'a [(u32, usize)]) -> impl Iterator<Item = (Range<usize>, usize)> + 'a {
    let mut codes = mark_codes(shown, codes).enumerate().peekable();
    let mut empty = 0..0;
    std::iter::from_fn(move || {
        if let Some(i) = empty.next() {
            return Some((i..i + 1, 0));
        }
        let (i, (mut chars, _)) = codes.next()?;
        let mut end = i + 1;
        if chars > 0 {
            let mut next = end;
            while let Some((j, (n, _))) = codes.next_if(|(_, (n, mark))| *n == 0 || *mark) {
                chars += n;
                next = j + 1;
                if n > 0 {
                    end = next;
                }
            }
            empty = end..next;
        }
        Some((i..end, chars))
    })
}

/// Is `c` a space that the layout leaves out of a line's width at its end?
fn is_blank(c: char) -> bool {
    matches!(c, ' ' | '\u{3000}' | '\u{2002}'..='\u{200B}')
}

#[cfg(test)]
mod tests {
    use super::{Typed, groups_in_order};
    use craft_geom::Vec2;

    /// Check logical order, direction, and mirrored characters.
    #[test]
    fn right_to_left_letters_are_typed_from_the_right() {
        let cases = [
            ("םולש", "שלום", true),
            // A number, and Latin letters, read from the left.
            ("123 םולש", "שלום 123", true),
            ("Hello םולש", "Hello שלום", false),
            // The brackets drawn around the word.
            ("א(בג)", "(גב)א", true),
            ("א≪ב", "ב≫א", true),
            // Alef with its patah, then bet.
            ("\u{5D0}\u{5B7}\u{5D1}", "\u{5D1}\u{5D0}\u{5B7}", true),
            ("a(b)", "a(b)", false),
        ];
        for (shown, text, rtl) in cases {
            let codes: Vec<(u32, usize)> = shown.chars().map(|_| (0, 1)).collect();
            let typed = Typed::of(shown, &codes, false);
            assert_eq!((typed.text.as_str(), typed.is_right_to_left()), (text, rtl), "{shown}");
            assert!(typed.in_place, "{shown}");
            assert_eq!(typed.mirrors, rtl && shown.contains(['(', '≪']), "{shown}");
        }
        // The number after a Hebrew letter is drawn before it, next to the Latin one.
        assert!(!Typed::of("Aא1", &[(0, 1), (0, 1), (0, 1)], false).in_place);
        assert_eq!(Typed::of("אב", &[(0, 1), (0, 1)], true).text, "אב", "a column is typed from its top");
        let paragraphs = "\u{5D1}\u{5D0}\u{2029}\u{5D3}\u{5D2}";
        let typed = Typed::of(paragraphs, &[(0, 1); 5], false);
        assert_eq!((typed.text.as_str(), typed.is_turned()), (paragraphs, false), "several paragraphs");
    }

    /// A ligature's characters stay in the order they are typed in, and values follow their characters.
    #[test]
    fn a_codes_characters_keep_their_order() {
        // Lam and alef in one code, then beh.
        let typed = Typed::of("\u{644}\u{627}\u{628}", &[(7, 2), (9, 1)], false);
        assert_eq!(typed.text, "\u{628}\u{644}\u{627}");
        assert_eq!(typed.code_values().collect::<Vec<_>>(), [Some(9), Some(7), Some(7)]);
        assert_eq!(typed.as_typed(vec![1.0, 2.0, 3.0]), [3.0, 1.0, 2.0]);
        assert_eq!(typed.as_shown(vec![3.0, 1.0, 2.0]), [1.0, 2.0, 3.0]);
        // The lam is drawn at the ligature's right end, and the last letter of a Latin one is.
        assert_eq!(typed.right_end(0..2), 0);
        assert_eq!(Typed::of("fi", &[(0, 2)], false).right_end(0..2), 1);
    }

    /// A code of both directions ends at the right with the character that is drawn there: the letter of
    /// `Aא1`, drawn after the number, and the number of `1א`, which is drawn as `א1`.
    #[test]
    fn a_code_of_both_directions_ends_with_the_character_drawn_last() {
        for (shown, right) in [("Aא1", 1), ("1א", 0), ("אA", 0)] {
            let n = shown.chars().count();
            assert_eq!(Typed::of(shown, &[(0, n)], false).right_end(0..n), right, "{shown}");
        }
    }

    /// Visit a group only once even when many marks precede its base.
    #[test]
    fn each_group_is_visited_once_even_when_its_marks_come_first() {
        let marks = 4096;
        let groups = vec![0; marks + 1];
        let order = (0..groups.len()).rev().collect();
        let mut visited = groups_in_order(order, &groups);
        assert_eq!(visited.next(), Some(0..marks + 1));
        assert_eq!(visited.next(), None);
    }

    /// Keep the moves of leading visual spaces before the text origin.
    #[test]
    fn spaces_at_the_left_end_are_before_a_right_to_left_start() {
        // The second code has no character, and its move is the one's before it.
        let codes = [(0, 1), (0, 0), (0, 1), (0, 1)];
        let moves = || (1..5).map(|x| Vec2::new(f64::from(x), 0.0));
        for (shown, over) in [(" בא", 3.0), ("  א", 6.0), ("בא ", 0.0), (" ab", 0.0)] {
            assert_eq!(Typed::of(shown, &codes, false).before_start(moves()), Vec2::new(over, 0.0), "{shown}");
        }
    }
}
