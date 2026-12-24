//! Changing the look of characters by the paragraph they are in ([`crate::edit::restyle_paragraphs`],
//! [`crate::edit::ParagraphEdit`]).

use serde_json::json;
use vectorcraft_doc::text::TypeStyles;
use vectorcraft_doc::{CharStyle, GlyphChoice, ParaStyle, TextRun, TextStyleDef};

use super::point;
use crate::edit::{ParagraphEdit, replace_plain, replace_plain_each, replace_text, restyle_paragraphs};

fn sized(size: f64) -> CharStyle {
    CharStyle { size, ..CharStyle::default() }
}

/// A run is split only where its characters end up in different styles, a paragraph's break goes with
/// it, and characters whose paragraphs have equal keys are asked for once.
#[test]
fn runs_split_where_their_paragraphs_give_different_styles() {
    let choice = GlyphChoice { ch: 'a', gid: 4, font: "Test-Regular".into(), version: "1".into() };
    let first = CharStyle { glyph_alternate: Some(choice.clone()), ..sized(10.0) };
    let mut runs = vec![TextRun::new("aa\nbb\ncc\ndd", first), TextRun::new("dd\né", sized(20.0))];
    let mut asked = vec![];
    // Paragraphs 1 and 2 have one key; the others are left out.
    let changed = restyle_paragraphs(
        &mut runs,
        0,
        usize::MAX,
        |i| (1..=2).contains(&i),
        |at, inside, st| {
            asked.push((at, *inside));
            inside.then(|| CharStyle { tracking: 7.0, ..st.clone() })
        },
    );
    assert!(changed);
    assert_eq!(asked, [(0, false), (3, true), (9, false), (11, false)]);
    let looks: Vec<_> = runs.iter().map(|r| (r.text.as_str(), r.style.size, r.style.tracking)).collect();
    assert_eq!(looks, [("aa\n", 10.0, 0.0), ("bb\ncc\n", 10.0, 7.0), ("dd", 10.0, 0.0), ("dd\né", 20.0, 0.0)]);
    let choices: Vec<_> = runs.iter().map(|r| r.style.glyph_alternate.clone()).collect();
    assert_eq!(choices, [Some(choice), None, None, None], "a glyph choice stays with the run's first character");
}

/// Only the characters of the byte range change, an end inside a character counts from its start, and
/// a style equal to the one there changes nothing.
#[test]
fn only_the_range_is_restyled() {
    let mut runs = vec![TextRun::new("aé\nb", sized(10.0))];
    let before = runs.clone();
    assert!(!restyle_paragraphs(&mut runs, 0, 4, |i| i, |_, _, st| Some(st.clone())));
    assert_eq!(runs, before);
    // Byte 2 is inside é.
    assert!(restyle_paragraphs(&mut runs, 2, 4, |i| i, |_, _, _| Some(sized(12.0))));
    let looks: Vec<_> = runs.iter().map(|r| (r.text.as_str(), r.style.size)).collect();
    assert_eq!(looks, [("a", 10.0), ("é\n", 12.0), ("b", 10.0)]);
    // Text of no characters has a style to change too.
    let mut empty = vec![TextRun::new("", sized(10.0))];
    assert!(restyle_paragraphs(&mut empty, 0, 0, |i| i, |_, _, _| Some(sized(12.0))));
    assert_eq!(empty, [TextRun::new("", sized(12.0))]);
}

/// Characters that an edit moves to a paragraph in another style take that style's character
/// attributes, and keep what they set themselves.
#[test]
fn an_edit_gives_characters_the_style_of_the_paragraph_they_are_in() {
    let body = TextStyleDef { char_attrs: json!({"size": 24.0}).as_object().cloned().unwrap(), ..TextStyleDef::new("Body", Default::default()) };
    let styles = TypeStyles::new(&[], &[body], CharStyle::default());
    let plain = styles.base(None).size;
    let mut t = point("one\ntwo", CharStyle::default());
    t.runs = vec![TextRun::new("one\n", styles.base(None)), TextRun::new("t", sized(40.0)), TextRun::new("wo", styles.base(Some("Body")))];
    t.set_paragraph_styles(vec![ParaStyle::default(), ParaStyle { style_name: Some("Body".into()), ..Default::default() }]);
    assert_eq!(replace_plain(&mut t, 3, 4, " ", &styles), 4);
    let looks: Vec<_> = t.runs.iter().map(|r| (r.text.as_str(), r.style.size)).collect();
    assert_eq!(looks, [("one ", plain), ("t", 40.0), ("wo", plain)]);
}

/// Several edits are at the bytes they have in the text before the first one: an insertion of another
/// length moves the later ones, a byte inside a character counts from its start, and a range that an
/// earlier one overlaps takes only what is left.
#[test]
fn several_edits_keep_their_places_in_the_text() {
    let styles = TypeStyles::new(&[], &[], CharStyle::default());
    let replaced = |edits: &[(usize, usize, &str)]| {
        let mut t = point("aé\nb\nc", CharStyle::default());
        replace_plain_each(&mut t, edits, &styles);
        (t.plain_text(), t.paragraph_count())
    };
    assert_eq!(replaced(&[(0, 1, "long"), (3, 4, ""), (5, 6, " ")]), ("longéb c".into(), 1));
    assert_eq!(replaced(&[(0, 2, ""), (4, 5, "xy")]), ("é\nxy\nc".into(), 3));
    assert_eq!(replaced(&[(0, 4, "-"), (3, 5, ""), (3, 4, "")]), ("-\nc".into(), 2));
}

/// Text that several deletions leave empty keeps the look of its first character for the type typed
/// next, as one deletion of all of it does; made one after the other, they leave the last one's.
#[test]
fn deletions_that_empty_the_text_leave_the_look_of_its_first_character() {
    let styles = TypeStyles::new(&[], &[], CharStyle::default());
    let mut t = point("abcd", CharStyle::default());
    t.runs = vec![TextRun::new("ab", sized(10.0)), TextRun::new("cd", sized(20.0))];
    replace_plain_each(&mut t, &[(0, 2, ""), (2, 4, "")], &styles);
    assert_eq!(t.runs, [TextRun::new("", sized(10.0))]);
}

/// Text left empty in another paragraph style keeps the look of that style for the type typed next,
/// but not when the edit gave it runs with a look of their own.
#[test]
fn an_edit_that_empties_the_text_leaves_it_the_style_of_its_paragraph() {
    let body = TextStyleDef { char_attrs: json!({"size": 24.0}).as_object().cloned().unwrap(), ..TextStyleDef::new("Body", Default::default()) };
    let styles = TypeStyles::new(&[], &[body], CharStyle::default());
    for (plain, size) in [(true, 24.0), (false, styles.base(None).size)] {
        let mut t = point("one", styles.base(None));
        let edit = ParagraphEdit::of(&t, 0, 3);
        let caret = replace_text(&mut t, 0, 3, "", None);
        t.set_paragraph_styles(vec![ParaStyle { style_name: Some("Body".into()), ..Default::default() }]);
        edit.follow(&mut t, caret, plain, &styles);
        assert_eq!(t.plain_text(), "");
        assert_eq!(t.runs.iter().map(|r| r.style.size).collect::<Vec<_>>(), [size], "plain: {plain}");
    }
}
