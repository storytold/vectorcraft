use vectorcraft_text::FontDb;

use super::{Alike, shown, words};

const LATIN: usize = 0;
const GREEK: usize = 1;
const CYRILLIC: usize = 2;

#[test]
fn letters_drawn_alike_are_found_in_each_script() {
    let face = FontDb::global().face("Source Sans 3", "Regular").unwrap();
    let alike = Alike::new(&face);
    let forms = |c: char| alike.forms(c, face.glyph_for(c)).map(|(script, forms)| (script, forms.map(|form| form.map(|(c, _)| c))));
    // Source Sans draws T alike in the three scripts, and its Greek omicron a little narrower than the o.
    assert_eq!(forms('T'), Some((LATIN, [Some('T'), Some('\u{3A4}'), Some('\u{422}')])));
    assert_eq!(forms('\u{422}'), Some((CYRILLIC, [Some('T'), Some('\u{3A4}'), Some('\u{422}')])));
    assert_eq!(forms('o'), Some((LATIN, [Some('o'), None, Some('\u{43E}')])));
    assert_eq!(forms('\u{3BF}'), Some((GREEK, [None, Some('\u{3BF}'), None])));
    assert_eq!(forms('\u{436}'), Some((CYRILLIC, [None, None, Some('\u{436}')])));
    for c in ['7', '-', '\u{B5}'] {
        assert_eq!(forms(c), None, "{c} is a letter of none of the scripts");
    }
    let gids = alike.forms('T', face.glyph_for('T')).unwrap().1.map(|form| form.unwrap().1);
    assert_eq!(gids, ['T', '\u{3A4}', '\u{422}'].map(|c| face.glyph_for(c)));
}

#[test]
fn a_script_is_shown_by_the_letters_that_no_other_script_has() {
    // L, G and R are letters of one script each, and a is drawn alike in Latin and Cyrillic. The 1 is no letter.
    let form = |script: usize, scripts: [bool; 3]| Some((script, scripts.map(|has| has.then_some(('x', 7)))));
    let rows: [(&str, Option<usize>); _] = [
        ("", None),
        ("1", None),
        ("aa", None),
        ("aR", Some(CYRILLIC)),
        ("R1a", Some(CYRILLIC)),
        ("La", Some(LATIN)),
        ("Ga", None),
        ("GaG", Some(GREEK)),
        ("LR", None),
        ("GGR", None),
    ];
    for (letters, script) in rows {
        let forms: Vec<_> = letters
            .chars()
            .map(|c| match c {
                'L' => form(LATIN, [true, false, false]),
                'G' => form(GREEK, [false, true, false]),
                'R' => form(CYRILLIC, [false, false, true]),
                'a' => form(LATIN, [true, false, true]),
                _ => None,
            })
            .collect();
        assert_eq!(shown(&forms), script, "{letters:?}");
    }
}

#[test]
fn words_are_counted_in_glyphs() {
    assert_eq!(words("ab  \u{436}, c"), [0..2, 2..4, 4..5]);
    assert_eq!(words("ab"), [0..2]);
    assert!(words("").is_empty() && words("  ").is_empty());
}
