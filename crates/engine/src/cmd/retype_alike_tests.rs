use vectorcraft_text::FontDb;

use super::{Alike, Letter, scripts_of_word, shown, words};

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
fn each_side_of_a_slash_can_show_a_script_of_its_own() {
    // As above, L and R are letters of one script each, and a is drawn alike in Latin and Cyrillic.
    let letter = |own: usize, scripts: [bool; 3]| Some(Letter { own: Some(own), forms: scripts.map(|has| has.then_some(('x', 7))) });
    let rows = [
        ("Ra/La", "RR-LL"),
        // A combining acute and an apostrophe are inside the word.
        ("R\u{301}aa/L", "RRRR-L"),
        ("R'a/L", "RRR-L"),
        // The part after the sign shows none, so the whole word decides, and then the line, which is Cyrillic.
        ("La-a", "LLLL"),
        ("a/a", "RRR"),
        ("RL/a", "RRRR"),
    ];
    for (word, expected) in rows {
        let chars: Vec<char> = word.chars().collect();
        let letters: Vec<_> = chars
            .iter()
            .map(|c| match c {
                'L' => letter(LATIN, [true, false, false]),
                'R' => letter(CYRILLIC, [false, false, true]),
                'a' => letter(LATIN, [true, false, true]),
                _ => None,
            })
            .collect();
        // The line shows a script in the rows where no glyph is left without one.
        let of_line = if expected.contains('-') { None } else { Some(CYRILLIC) };
        let scripts = scripts_of_word(&chars, &letters, of_line);
        let shown: String = scripts.iter().map(|script| script.map_or('-', |s| if s == LATIN { 'L' } else { 'R' })).collect();
        assert_eq!(shown, expected, "{word:?}");
    }
}

#[test]
fn a_paired_closing_quote_ends_the_script_span() {
    let face = FontDb::global().face("Source Sans 3", "Regular").unwrap();
    let alike = Alike::new(&face);
    let scripts = |text: &str| {
        let chars: Vec<_> = text.chars().collect();
        let letters: Vec<_> = chars.iter().map(|&c| alike.letter(c, face.glyph_for(c))).collect();
        scripts_of_word(&chars, &letters, shown(&letters))
    };
    let quoted = scripts("‘Жoc’Wolf");
    assert_eq!(quoted[2..4], [Some(CYRILLIC); 2]);
    assert_eq!(quoted[5..], [Some(LATIN); 4]);
    assert_eq!(scripts("Ж’oc")[2..], [Some(CYRILLIC); 2]);
}

#[test]
fn alphabetic_combining_marks_stay_in_the_span_without_showing_a_script() {
    let face = FontDb::global().face("Source Sans 3", "Regular").unwrap();
    let alike = Alike::new(&face);
    for text in ["Coca\u{301}\u{2DE0}/Wolf", "Coca\u{301}\u{2DE0}W/Ж"] {
        let chars: Vec<_> = text.chars().collect();
        let letters: Vec<_> = chars.iter().map(|&c| alike.letter(c, face.glyph_for(c))).collect();
        let scripts = scripts_of_word(&chars, &letters, shown(&letters));
        assert_eq!(scripts[..6], [Some(LATIN); 6], "{text}");
    }
}

#[test]
fn words_are_counted_in_glyphs() {
    assert_eq!(words("ab  \u{436}, c"), [0..2, 2..4, 4..5]);
    assert_eq!(words("ab"), std::slice::from_ref(&(0..2)));
    assert!(words("").is_empty() && words("  ").is_empty());
}
