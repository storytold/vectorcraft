use vectorcraft_text::FontDb;

use super::{Alike, Letter, shown, words};

const LATIN: usize = 0;
const GREEK: usize = 1;
const CYRILLIC: usize = 2;

#[test]
fn letters_drawn_alike_are_found_in_each_script() {
    let face = FontDb::global().face("Source Sans 3", "Regular").unwrap();
    let alike = Alike::new(&face);
    let letter = |c: char| alike.letter(c, face.glyph_for(c)).map(|l| (l.own, l.forms.map(|form| form.map(|(c, _)| c)), l.shows()));
    let of_three = [Some('T'), Some('\u{3A4}'), Some('\u{422}')];
    // Source Sans draws T alike in the three scripts, and its Greek omicron a little narrower than the o.
    assert_eq!(letter('T'), Some((Some(LATIN), of_three, None)));
    assert_eq!(letter('\u{422}'), Some((Some(CYRILLIC), of_three, None)));
    assert_eq!(letter('o'), Some((Some(LATIN), [Some('o'), None, Some('\u{43E}')], None)));
    assert_eq!(letter('\u{3BF}'), Some((Some(GREEK), [None, Some('\u{3BF}'), None], Some(GREEK))));
    assert_eq!(letter('\u{436}'), Some((Some(CYRILLIC), [None, None, Some('\u{436}')], Some(CYRILLIC))));
    // A small capital B is drawn like the Cyrillic ve, and the micro sign like the Greek mu.
    assert_eq!(letter('\u{299}'), Some((Some(LATIN), [None, None, Some('\u{432}')], Some(CYRILLIC))));
    assert_eq!(letter('\u{B5}'), Some((None, [None, Some('\u{3BC}'), None], None)));
    // A rare letter that no usual one is drawn like.
    assert_eq!(letter('\u{259}'), Some((Some(LATIN), [None; 3], Some(LATIN))));
    for c in ['7', '-'] {
        assert_eq!(letter(c), None, "{c} is a letter of none of the scripts");
    }
    let gids = alike.letter('T', face.glyph_for('T')).unwrap().forms.map(|form| form.unwrap().1);
    assert_eq!(gids, ['T', '\u{3A4}', '\u{422}'].map(|c| face.glyph_for(c)));
}

#[test]
fn a_script_is_shown_by_the_letters_that_no_other_script_has() {
    // L, G and R are letters of one script each, and a is drawn alike in Latin and Cyrillic. The 1 is no letter.
    let letter = |own: usize, scripts: [bool; 3]| Some(Letter { own: Some(own), forms: scripts.map(|has| has.then_some(('x', 7))) });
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
    for (text, script) in rows {
        let letters: Vec<_> = text
            .chars()
            .map(|c| match c {
                'L' => letter(LATIN, [true, false, false]),
                'G' => letter(GREEK, [false, true, false]),
                'R' => letter(CYRILLIC, [false, false, true]),
                'a' => letter(LATIN, [true, false, true]),
                _ => None,
            })
            .collect();
        assert_eq!(shown(&letters), script, "{text:?}");
    }
}

#[test]
fn words_are_counted_in_glyphs() {
    assert_eq!(words("ab  \u{436}, c"), [0..2, 2..4, 4..5]);
    assert_eq!(words("ab"), [0..2]);
    assert!(words("").is_empty() && words("  ").is_empty());
}
