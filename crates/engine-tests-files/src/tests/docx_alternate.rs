//! The text, symbols and drawings that a placed Word document holds in several forms
//! (`mc:AlternateContent`): one form of each is placed, once.

use vectorcraft_doc::{Justify, TextObject};

use super::docx_pictures::{ART, BOXES, RED, TRANSITIONAL, boxed, inline, main_part, package, paragraph, place, run, session, words};
use super::docx_shape_fills::{filled, picture_fill};
use super::docx_symbols::{LEFT_OUT, item, listed, lists, runs, sym};
use super::links::png;

/// Alternate content of `forms`.
fn alternate(forms: &[String]) -> String {
    format!("<mc:AlternateContent>{}</mc:AlternateContent>", forms.concat())
}

/// A Choice that requires `prefixes`: `w16se` (extended symbols) and `wps` (shapes) are read, and `new`
/// isn't.
fn choice(prefixes: &str, inside: &str) -> String {
    format!(
        r#"<mc:Choice xmlns:w16se="http://schemas.microsoft.com/office/word/2015/wordml/symex" xmlns:new="urn:new" Requires="{prefixes}">{inside}</mc:Choice>"#
    )
}

fn fallback(inside: &str) -> String {
    format!("<mc:Fallback>{inside}</mc:Fallback>")
}

fn text(t: &str) -> String {
    format!("<w:t>{t}</w:t>")
}

/// The extended symbol `char` of `font`.
fn sym_ex(font: &str, char: &str) -> String {
    format!(r#"<w16se:symEx w16se:font="{font}" w16se:char="{char}"/>"#)
}

/// A run of hidden text holding `inside`.
fn hidden(inside: &str) -> String {
    run(&format!("<w:rPr><w:vanish/></w:rPr>{inside}"))
}

/// The type placed from a document of `body` with a red picture, `rId1`, and the parts `parts`, and the
/// warnings.
fn placed(body: &str, parts: &[(&str, &[u8])]) -> (TextObject, Vec<String>) {
    let red = png(20, 10, RED);
    let media = [&[("word/media/image1.png", red.as_slice())], parts].concat();
    place(&mut session(), &package(&main_part(body), &[("rId1", "media/image1.png")], &media))
}

/// An emoji is held as an extended symbol or as text, and so are the fonts of its run: it is the
/// extended symbol, or the text in the Fallback's font for one of a namespace that isn't read.
#[test]
fn an_emoji_in_two_forms_is_placed_once_in_its_font() {
    let fonts = r#"<w:rFonts w:ascii="Emoji Text"/>"#;
    for (prefix, font) in [("w16se", "Emoji Symbols"), ("new", "Emoji Text")] {
        let properties = format!("<w:rPr><w:b/>{}</w:rPr>", alternate(&[choice(prefix, ""), fallback(fonts)]));
        let forms = alternate(&[choice(prefix, &sym_ex("Emoji Symbols", "1F600")), fallback(&text("\u{1F600}"))]);
        let (t, warnings) = placed(&paragraph(&[words("a"), run(&[properties, forms].concat()), words("b")].concat()), &[]);
        assert_eq!(t.plain_text(), "a\u{1F600}b");
        assert_eq!(runs(&t).get(1), Some(&("\u{1F600}", font)));
        assert_eq!(t.runs.get(1).map(|r| r.style.font_style.as_str()), Some("Bold"), "the run's formatting");
        assert!(warnings.is_empty(), "{warnings:?}");
    }
}

/// A form whose symbol can't be read gives no warning about the font table when the next form is placed.
#[test]
fn a_form_that_is_not_taken_gives_no_font_table_warning() {
    let table: &[(&str, &[u8])] = &[("word/fontTable.xml", b"<w:fonts")];
    let forms = alternate(&[choice("w16se", &sym_ex("Marks", "85")), fallback(&text("a"))]);
    let (t, warnings) = placed(&paragraph(&run(&forms)), table);
    assert_eq!((t.plain_text().as_str(), warnings), ("a", vec![]));
}

/// The character style and the fonts of a run can be in a form of its properties. Fonts that name none
/// for Latin text leave the run's.
#[test]
fn run_properties_have_forms() {
    let styles =
        format!(r#"<w:styles xmlns:w="{}"><w:style w:type="character" w:styleId="S"><w:rPr><w:b/></w:rPr></w:style></w:styles>"#, TRANSITIONAL[0]);
    let formatted = |rpr: &str| run(&format!("<w:rPr>{rpr}</w:rPr><w:t>a</w:t>"));
    let style = alternate(&[choice("new", "<w:i/>"), fallback(r#"<w:rStyle w:val="S"/>"#)]);
    let hint = alternate(&[choice("w16se", r#"<w:rFonts w:hint="eastAsia"/>"#), fallback("")]);
    let body = paragraph(&[formatted(&style), formatted(&format!(r#"<w:rFonts w:ascii="Georgia"/>{hint}"#))].concat());
    let (t, warnings) = placed(&body, &[("word/styles.xml", styles.as_bytes())]);
    let styles: Vec<_> = t.runs.iter().map(|r| r.style.font_style.as_str()).collect();
    assert_eq!(styles, ["Bold", "Regular"]);
    assert_eq!(runs(&t).get(1), Some(&("a", "Georgia")));
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// All the properties of a run or of a paragraph can be in a form.
#[test]
fn the_properties_of_a_run_and_of_a_paragraph_have_forms() {
    let bold = run(&[alternate(&[choice("w16se", "<w:rPr><w:b/></w:rPr>"), fallback("<w:rPr><w:i/></w:rPr>")]), text("a")].concat());
    let gone = run(&[alternate(&[choice("new", ""), fallback("<w:rPr><w:vanish/></w:rPr>")]), text("b")].concat());
    let centered = alternate(&[choice("new", ""), fallback(r#"<w:pPr><w:jc w:val="center"/></w:pPr>"#)]);
    let right = format!("<w:pPr>{}</w:pPr>", alternate(&[choice("w16se", r#"<w:jc w:val="right"/>"#), fallback("")]));
    let body = [paragraph(&[centered, bold, gone].concat()), paragraph(&[right, words("c")].concat())].concat();
    let (t, warnings) = placed(&body, &[]);
    assert_eq!(t.plain_text(), "a\nc");
    assert_eq!(t.runs.first().map(|r| r.style.font_style.as_str()), Some("Bold"));
    assert_eq!(t.paragraph_styles().iter().map(|p| p.justify).collect::<Vec<_>>(), [Justify::Center, Justify::Right]);
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// An extended symbol is read outside alternate content too. Its code follows the rules of other
/// symbols, with up to eight digits.
#[test]
fn extended_symbols_are_read_as_symbols_with_longer_codes() {
    let ns = r#"<w:r xmlns:w16se="http://schemas.microsoft.com/office/word/2015/wordml/symex">"#;
    let symbols = [("Arial", "0001F600"), ("Wingdings", "000000A7"), ("Wingdings", "F0FE"), ("Arial", "3B1")].map(|(font, char)| sym_ex(font, char));
    let (t, warnings) = placed(&paragraph(&format!("{ns}{}</w:r>", symbols.concat())), &[]);
    assert_eq!(runs(&t), [("\u{1F600}", "Arial"), ("\u{F0A7}\u{F0FE}", "Wingdings"), ("\u{3B1}", "Arial")]);
    assert!(warnings.is_empty(), "{warnings:?}");
    for (font, char) in [("", "1F600"), ("Arial", ""), ("Arial", "110000"), ("Arial", "D83D"), ("Arial", "00001F600"), ("Arial", "0A")] {
        let bad = sym_ex(font, char);
        let (t, warnings) = placed(&paragraph(&format!("{ns}<w:t>a</w:t>{bad}{bad}</w:r>")), &[]);
        assert_eq!((t.plain_text().as_str(), warnings), ("a", vec![LEFT_OUT.to_string()]), "{font:?} {char:?}");
    }
}

/// The form taken is the first Choice whose namespaces are all read, else the Fallback, with
/// everything in it. An empty form leaves nothing.
#[test]
fn the_first_form_whose_namespaces_are_read_is_taken() {
    let [a, b, c] = ["A", "B", "C"].map(text);
    let nested = alternate(&[choice("new", &a), fallback(&b)]);
    let cases = [
        ("a Choice", alternate(&[choice("w16se", &a), fallback(&b)]), "A"),
        ("the first of two", alternate(&[choice("w16se", &a), choice("wps", &b)]), "A"),
        ("the second Choice", alternate(&[choice("new", &a), choice("w16se new", &a), choice("wps w16se", &b), fallback(&c)]), "B"),
        ("the Fallback", alternate(&[choice("new", &a), fallback(&b)]), "B"),
        ("a prefix that nothing declares", alternate(&[choice("other", &a), fallback(&b)]), "B"),
        ("no Fallback", alternate(&[choice("new", &a)]), ""),
        ("an empty Choice", alternate(&[choice("w16se", ""), fallback(&b)]), ""),
        ("no form", alternate(&[]), ""),
        ("a tab and a break", alternate(&[choice("w16se", &format!("{a}<w:tab/>{b}<w:br/>{c}")), fallback(&a)]), "A\tB\nC"),
        ("symbols", alternate(&[choice("new", &a), fallback(&[sym("Wingdings", "F0A7"), c.clone()].concat())]), "\u{F0A7}C"),
        ("one in a Choice", alternate(&[choice("w16se", &format!("{a}{nested}{c}")), fallback(&a)]), "ABC"),
        ("one in a Fallback", alternate(&[choice("new", &a), fallback(&nested)]), "B"),
        ("an empty one in a Choice", alternate(&[choice("w16se", &alternate(&[choice("new", &a)])), fallback(&b)]), ""),
    ];
    for (case, forms, taken) in cases {
        let body = paragraph(&run(&format!("<w:t>(</w:t>{forms}<w:t>)</w:t>")));
        let (t, warnings) = placed(&body, &[]);
        assert_eq!((t.plain_text(), warnings), (format!("({taken})"), vec![]), "{case}");
        // Hidden text has no forms placed either.
        let (t, warnings) = placed(&paragraph(&[words("("), hidden(&forms), words(")")].concat()), &[]);
        assert_eq!((t.plain_text().as_str(), warnings), ("()", vec![]), "{case}");
    }
}

/// A symbol that can't be read is left out only when no other form of it is read.
#[test]
fn another_form_of_a_symbol_that_cannot_be_read_is_taken() {
    let bad = sym_ex("", "1F600");
    let told = vec![LEFT_OUT.to_string()];
    let cases = [
        (alternate(&[choice("w16se", &bad), fallback(&text("B"))]), "aB", vec![]),
        (alternate(&[choice("w16se", &bad), fallback("")]), "a", told.clone()),
        (alternate(&[choice("w16se", &bad), fallback(&sym("", "F0A7"))]), "a", told.clone()),
        // A form with something that is read is taken.
        (alternate(&[choice("w16se", &[text("A"), bad.clone()].concat()), fallback(&text("B"))]), "aA", told),
    ];
    for (forms, placed_text, told) in cases {
        let (t, warnings) = placed(&paragraph(&run(&[text("a"), forms].concat())), &[]);
        assert_eq!((t.plain_text().as_str(), warnings), (placed_text, told));
    }
}

/// The run properties in a form are those of what it holds: the ones of a form whose symbol can't be read
/// don't format the text of the next form, whose own do.
#[test]
fn a_form_has_its_own_run_properties() {
    let bold = "<w:rPr><w:b/></w:rPr>";
    let italic = "<w:rPr><w:i/></w:rPr>";
    let bad = sym_ex("", "1F600");
    for (first, second, placed_text, style) in [
        (bold, "", "aB", "Regular"),
        ("", italic, "aB", "Italic"),
        (bold, italic, "aB", "Italic"),
        ("<w:rPr><w:vanish/></w:rPr>", "", "a", "Regular"),
        ("", "<w:rPr><w:vanish/></w:rPr>", "a", "Regular"),
    ] {
        let forms = alternate(&[choice("w16se", &format!("{first}{bad}")), fallback(&format!("{second}{}", text("B")))]);
        let (t, warnings) = placed(&paragraph(&[words("a"), run(&forms)].concat()), &[]);
        assert_eq!((t.plain_text().as_str(), warnings), (placed_text, vec![]), "{first:?}, {second:?}");
        assert_eq!(t.runs.last().map(|r| r.style.font_style.as_str()), Some(style), "{first:?}, {second:?}");
    }
    // A drawing that can't be read leaves its place to a form of a picture that is hidden, or not.
    let missing = inline("rIdMissing", (60, 30));
    let vanish = "<w:rPr><w:vanish/></w:rPr>";
    let picture = inline("rId1", (60, 30));
    for (rpr, placed_text) in [("", format!("a{ART}")), (bold, format!("a{ART}")), (vanish, "a".to_string())] {
        let forms = alternate(&[choice("wps", &missing), fallback(&format!("{rpr}{picture}"))]);
        for (case, forms) in [("a form", forms.clone()), ("a form in a form", alternate(&[choice("wps", &forms)]))] {
            let (t, warnings) = placed(&paragraph(&[words("a"), run(&forms)].concat()), &[]);
            assert_eq!((t.plain_text(), warnings), (placed_text.clone(), vec![]), "{case}, {rpr:?}");
        }
    }
    // The run's own properties stay those of a form without any.
    let forms = alternate(&[choice("w16se", &bad), fallback(&text("B"))]);
    let (t, _) = placed(&paragraph(&run(&[bold, &forms].concat())), &[]);
    assert_eq!(t.plain_text(), "B");
    assert_eq!(t.runs.first().map(|r| r.style.font_style.as_str()), Some("Bold"));
}

/// Text and drawings are placed from the same form. A form of drawings that can't be read leaves its
/// place to the next one, and one of a namespace that isn't read is taken when its drawings can be.
#[test]
fn text_and_drawings_are_placed_from_one_form() {
    let picture = inline("rId1", (60, 30));
    let damaged = inline("rIdMissing", (60, 30));
    let vml = r#"<w:pict><v:shape style="width:30pt;height:15pt"><v:imagedata r:id="rId1"/></v:shape></w:pict>"#;
    let [a, b] = ["A", "B"].map(text);
    // Elements that a run places nothing for.
    let unread = r#"<w:commentReference w:id="1"/><w:delText>C</w:delText><w:instrText>D</w:instrText><new:mark/>"#;
    let ruby = format!(r#"<w:ruby><w:rubyBase>{}</w:rubyBase></w:ruby><new:mark style="visibility:hidden"/>"#, run(&picture));
    let left_out = "1 picture in the Word document was left out: missing from the document or damaged".to_string();
    let tiled = filled((30, 15), &picture_fill("<a:tile/>"));
    let tiles = "1 picture in the Word document was left out: repeated as tiles to fill a shape".to_string();
    let cases = [
        (alternate(&[choice("wps", &[&a[..], &picture].concat()), fallback(&[&b[..], vml].concat())]), format!("A{ART}"), vec![]),
        (alternate(&[choice("new", &[&a[..], &picture].concat()), fallback(&[vml, &b[..]].concat())]), format!("{ART}B"), vec![]),
        (alternate(&[choice("new", &picture), fallback(&b)]), ART.to_string(), vec![]),
        (alternate(&[choice("wps", &damaged), fallback(&b)]), "B".to_string(), vec![]),
        (alternate(&[choice("new", &damaged), fallback(vml)]), ART.to_string(), vec![]),
        // Neither is a picture that fills a shape as tiles placed.
        (alternate(&[choice("wps", &tiled), fallback(&b)]), "B".to_string(), vec![]),
        (alternate(&[choice("wps", &tiled), fallback("")]), String::new(), vec![tiles]),
        (alternate(&[choice("wps", &damaged), fallback("")]), String::new(), vec![left_out.clone()]),
        (alternate(&[choice("wps", &[&a[..], &damaged].concat()), fallback(vml)]), "A".to_string(), vec![left_out.clone()]),
        // What places nothing doesn't keep a form of a damaged picture, nor leave out one of a picture.
        (
            alternate(&[choice("new", &[r#"<w:lastRenderedPageBreak/><w:t/><w:br w:type="page"/>"#, &picture].concat()), fallback("")]),
            ART.to_string(),
            vec![],
        ),
        (alternate(&[choice("wps", &["<w:lastRenderedPageBreak/><w:t/>", &damaged].concat()), fallback(vml)]), ART.to_string(), vec![]),
        (alternate(&[choice("new", &[unread, &picture].concat())]), ART.to_string(), vec![]),
        (alternate(&[choice("new", &[unread, &damaged].concat()), fallback("")]), String::new(), vec![left_out.clone()]),
        (alternate(&[choice("new", unread), fallback(&b)]), "B".to_string(), vec![]),
        // A picture inside an element that isn't read isn't the form's, nor does that element hide it.
        (alternate(&[choice("new", &[&ruby[..], &damaged].concat()), fallback(&b)]), "B".to_string(), vec![]),
        (alternate(&[choice("new", &alternate(&[choice("new", &[&ruby[..], &damaged].concat())])), fallback(&b)]), "B".to_string(), vec![]),
        // The mark of a note counts as text does.
        (alternate(&[choice("new", &["<w:footnoteRef/>", &picture].concat()), fallback(&b)]), "B".to_string(), vec![]),
        // The forms in a form of drawings are read by their namespaces: an empty one that is read places
        // nothing, and the next form of the outer one is tried.
        (alternate(&[choice("new", &alternate(&[choice("wps", ""), fallback(&picture)])), fallback(&b)]), "B".to_string(), vec![]),
        (alternate(&[choice("new", &alternate(&[choice("new", ""), fallback(&picture)])), fallback(&b)]), ART.to_string(), vec![]),
        // A Choice whose `Requires` is no list of prefixes isn't taken for its drawings.
        (alternate(&[choice("", &picture), fallback(&b)]), "B".to_string(), vec![]),
        // Text in a form of a form counts when that form is the one that would be taken.
        (
            alternate(&[choice("new", &alternate(&[choice("wps", &[&a[..], &picture].concat())])), fallback(&[vml, &b[..]].concat())]),
            format!("{ART}B"),
            vec![],
        ),
        (alternate(&[choice("new", &alternate(&[choice("wps", &a), fallback(&picture)])), fallback(&b)]), "B".to_string(), vec![]),
        (alternate(&[choice("new", &alternate(&[choice("wps", &picture), fallback(&a)])), fallback(&b)]), ART.to_string(), vec![]),
        (alternate(&[choice("new", &alternate(&[choice("new", &a), fallback(&picture)])), fallback(&b)]), ART.to_string(), vec![]),
        // It isn't placed when the picture before it can't be read, at any depth.
        (alternate(&[choice("new", &alternate(&[choice("wps", &damaged), fallback(&a)])), fallback(&b)]), "B".to_string(), vec![]),
        (
            alternate(&[choice("new", &alternate(&[choice("wps", &alternate(&[choice("wps", &damaged), fallback(&a)]))])), fallback(&b)]),
            "B".to_string(),
            vec![],
        ),
        (alternate(&[choice("new", &alternate(&[choice("wps", &damaged), fallback(&a)])), fallback("")]), String::new(), vec![left_out]),
        // Nor is the picture of a form after it.
        (
            alternate(&[choice("new", &alternate(&[choice("wps", &damaged), choice("w16se", &a), fallback(&picture)])), fallback(&b)]),
            "B".to_string(),
            vec![],
        ),
        // The text after such a form is.
        (alternate(&[choice("new", &damaged), fallback(&alternate(&[choice("wps", &damaged), fallback(&a)]))]), "A".to_string(), vec![]),
    ];
    for (i, (forms, expected, told)) in cases.into_iter().enumerate() {
        let (t, warnings) = placed(&paragraph(&run(&["<w:t>.</w:t>", &forms].concat())), &[]);
        assert_eq!((t.plain_text(), warnings), (format!(".{expected}"), told), "case {i}");
        // The drawings of hidden text are neither placed nor reported.
        let (t, warnings) = placed(&paragraph(&[words("."), hidden(&forms)].concat()), &[]);
        assert_eq!((t.plain_text().as_str(), warnings), (".", vec![]), "case {i}, hidden");
    }
    let text_box = boxed(&paragraph(&words("Box")));
    let form = [&a[..], &text_box].concat();
    let (t, warnings) = placed(&paragraph(&run(&alternate(&[choice("wps", &form), fallback(&form)]))), &[]);
    assert_eq!((t.plain_text().as_str(), warnings), ("A\nBox", vec![BOXES.to_string()]));
    for (prefix, form) in [("new", &text_box), ("wps", &form)] {
        let forms = alternate(&[choice(prefix, form), fallback(form)]);
        let (t, warnings) = placed(&paragraph(&[words("."), hidden(&forms)].concat()), &[]);
        assert_eq!((t.plain_text().as_str(), warnings), (".", vec![]), "{prefix}");
    }
}

/// A drawing whose only picture fills a shape takes its text box from the next form, in alternate
/// content of its own or not. A form that something else can be placed of is not one of that drawing.
#[test]
fn a_filled_shape_takes_its_text_box_from_a_form_in_a_form() {
    let fill = filled((30, 15), &picture_fill("<a:stretch/>"));
    let text_box = boxed(&paragraph(&words("Box")));
    let nested = |inside: &str| alternate(&[choice("new", ""), fallback(inside)]);
    for later in [text_box.clone(), nested(&text_box), nested(&nested(&text_box))] {
        let (t, warnings) = placed(&paragraph(&run(&alternate(&[choice("wps", &fill), fallback(&later)]))), &[]);
        assert_eq!((t.plain_text(), warnings), (format!("{ART}\nBox"), vec![BOXES.to_string()]), "{later}");
    }
    // An empty form after the fill doesn't end the search for a text box.
    let empty = alternate(&[choice("wps", &fill), choice("w16se", ""), fallback(&text_box)]);
    let (t, warnings) = placed(&paragraph(&run(&empty)), &[]);
    assert_eq!((t.plain_text(), warnings), (format!("{ART}\nBox"), vec![BOXES.to_string()]));
    let later = nested(&[text("A"), text_box.clone()].concat());
    let (t, warnings) = placed(&paragraph(&run(&alternate(&[choice("wps", &fill), fallback(&later)]))), &[]);
    assert_eq!((t.plain_text(), warnings), (ART.to_string(), vec![]));
    // Text next to the fill, in a form that isn't taken, doesn't make it a form of something else.
    let first = [fill, alternate(&[choice("wps", ""), fallback(&text("A"))])].concat();
    let (t, warnings) = placed(&paragraph(&run(&alternate(&[choice("wps", &first), fallback(&text_box)]))), &[]);
    assert_eq!((t.plain_text(), warnings), (format!("{ART}\nBox"), vec![BOXES.to_string()]));
}

/// Forms of runs, paragraphs, table rows and cells are read as those in a run are, in text boxes and
/// notes too.
#[test]
fn runs_paragraphs_rows_and_cells_have_forms() {
    let one = |a: &str, b: &str| alternate(&[choice("w16se", a), fallback(b)]);
    let other = |a: &str, b: &str| alternate(&[choice("new", a), fallback(b)]);
    let p = |t: &str| paragraph(&words(t));
    let cell = |t: &str| format!("<w:tc>{}</w:tc>", p(t));
    let row = |cells: &str| format!("<w:tr>{cells}</w:tr>");
    let body = [
        paragraph(&[words("Runs "), one(&words("a"), &words("b")), other(&words("c"), &[words("d"), words("e")].concat())].concat()),
        one(&[p("First"), p("Second")].concat(), &p("No")),
        other(&p("No"), &p("Third")),
        format!("<w:tbl>{}{}</w:tbl>", one(&row(&cell("Row")), &row(&cell("No"))), row(&[cell("x"), other(&cell("No"), &cell("y"))].concat())),
        paragraph(&[run(&boxed(&one(&p("Box"), &p("No")))), words("End"), run(r#"<w:footnoteReference w:id="1"/>"#)].concat()),
    ]
    .concat();
    let note = format!(r#"<w:footnote w:id="1">{}</w:footnote>"#, other(&p("No"), &p("Note")));
    let notes = main_part("").replace("w:document", "w:footnotes").replace("<w:body></w:body>", &note);
    let (t, warnings) = placed(&body, &[("word/footnotes.xml", notes.as_bytes())]);
    assert_eq!(t.plain_text(), "Runs ade\nFirst\nSecond\nThird\nRow\nx\ty\nEnd1\nBox\nNote");
    assert_eq!(warnings, [BOXES, "the Word document's footnotes were placed after its text, numbered from 1"]);
}

/// A reference to a note and the start of a field count once, and a reference in a form that isn't taken
/// doesn't count.
#[test]
fn notes_and_fields_in_a_form_count_once() {
    let reference = |id: u32| format!(r#"<w:footnoteReference w:id="{id}"/>"#);
    let field = |kind: &str| format!(r#"<w:fldChar w:fldCharType="{kind}"/>"#);
    let begin = field("begin");
    let body = paragraph(
        &[
            words("A"),
            run(&alternate(&[choice("w16se", &reference(2)), fallback(&reference(1))])),
            run(&alternate(&[choice("w16se", &begin), fallback(&begin)])),
            words("instructions"),
            run(&field("separate")),
            words(" result"),
            run(&field("end")),
            run(&reference(3)),
        ]
        .concat(),
    );
    let note = |id: u32| {
        format!(r#"<w:footnote w:id="{id}">{}</w:footnote>"#, paragraph(&[run("<w:footnoteRef/>"), words(&format!(" Note {id}"))].concat()))
    };
    let notes = format!(r#"<w:footnotes xmlns:w="{}">{}</w:footnotes>"#, TRANSITIONAL[0], (1..=3).map(note).collect::<String>());
    let (t, warnings) = placed(&body, &[("word/footnotes.xml", notes.as_bytes())]);
    assert_eq!(t.plain_text(), "A1 result2\n1 Note 2\n2 Note 3");
    assert_eq!(warnings, ["the Word document's footnotes were placed after its text, numbered from 1"]);
}

/// A list paragraph that starts with alternate content has its marker before the form taken: the
/// list's before an emoji, and text before a character of a symbol font.
#[test]
fn a_list_marker_goes_before_the_form_taken() {
    let forms = |font: &str, char: &str, t: &str| run(&alternate(&[choice("w16se", &sym_ex(font, char)), fallback(&text(t))]));
    let (t, warnings) = listed(&[item(1, &forms("Emoji Symbols", "1F600", "No")), item(1, &forms("Wingdings", "F0FE", "No"))].concat());
    assert_eq!(t.plain_text(), "\u{1F600}\n2.\t\u{F0FE}");
    assert_eq!(lists(&t), [Some((true, None)), None]);
    assert!(warnings.is_empty(), "{warnings:?}");
}
