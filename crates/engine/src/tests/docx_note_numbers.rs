//! The numbers of the footnotes and endnotes of a placed Word document: the number formats, starting
//! numbers and restarts of its settings and of its sections.

use super::docx_notes::{note, notes_part, reference};
use super::docx_pictures::{BOXES, STRICT, TRANSITIONAL, boxed, main_part, package, paragraph, place, run, session, words};

/// The properties `inside` of the notes of `kind` (`footnote` or `endnote`).
fn numbered(kind: &str, inside: &str) -> String {
    format!("<w:{kind}Pr>{inside}</w:{kind}Pr>")
}

/// The footnote properties with the number format `format`, the starting number `start` and the
/// restarts `restart`; none for an empty one.
fn footnotes(format: &str, start: &str, restart: &str) -> String {
    let one = |name: &str, value: &str| if value.is_empty() { String::new() } else { format!(r#"<w:{name} w:val="{value}"/>"#) };
    numbered("footnote", &[one("numFmt", format), one("numStart", start), one("numRestart", restart)].concat())
}

/// The last paragraph of a section with the properties `inside`, holding `runs`.
fn section(inside: &str, runs: &str) -> String {
    format!("<w:p><w:pPr><w:sectPr>{inside}</w:sectPr></w:pPr>{runs}</w:p>")
}

/// The properties `inside` of the last section.
fn last(inside: &str) -> String {
    format!("<w:sectPr>{inside}</w:sectPr>")
}

/// `text` and then a reference to the footnote `id`.
fn refers(text: &str, id: i64) -> String {
    [words(text), reference("footnote", id)].concat()
}

/// The text and the warnings of the document of `body`, whose settings part is `settings`, when it has
/// one, and whose five footnotes and five endnotes are `N1` to `N5` and `E1` to `E5`.
fn placed_with(body: &str, settings: Option<&str>) -> (String, Vec<String>) {
    let list = |kind: &str, letter: &str| (1..=5).map(|id| note(kind, id, &format!("{letter}{id}"))).collect::<String>();
    let (foot, end) = (notes_part("footnotes", &list("footnote", "N")), notes_part("endnotes", &list("endnote", "E")));
    let mut parts = vec![("word/footnotes.xml", foot.as_bytes()), ("word/endnotes.xml", end.as_bytes())];
    parts.extend(settings.map(|settings| ("word/settings.xml", settings.as_bytes())));
    let (t, warnings) = place(&mut session(), &package(&main_part(body), &[], &parts));
    (t.plain_text(), warnings)
}

/// A settings part that holds `inside`.
fn settings_part(inside: &str) -> String {
    format!(
        r#"<w:settings xmlns:w="{}" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006">{inside}</w:settings>"#,
        TRANSITIONAL[0]
    )
}

/// [`placed_with`], with the settings `settings`.
fn placed(body: &str, settings: &str) -> (String, Vec<String>) {
    placed_with(body, Some(&settings_part(settings)))
}

/// The warning that the notes `notes` were placed, numbered from `first` when that isn't empty.
fn moved(notes: &str, first: &str) -> String {
    let numbered = if first.is_empty() { String::new() } else { format!(", numbered from {first}") };
    format!("the Word document's {notes} were placed after its text{numbered}")
}

const PAGED: &str = "the Word document's footnotes that restart their numbers on each page were numbered through each section instead";

/// Each number format VectorCraft has is kept, at the reference and in the note. Another one is
/// replaced, with a warning, by the one the file has in its place or else by the numbers of a document
/// without a format.
#[test]
fn notes_have_the_number_format_of_the_document() {
    let kept = [
        ("decimal", ["4", "5"]),
        ("upperRoman", ["IV", "V"]),
        ("lowerRoman", ["iv", "v"]),
        ("upperLetter", ["D", "E"]),
        ("lowerLetter", ["d", "e"]),
        ("decimalZero", ["04", "05"]),
        ("bullet", ["4", "5"]),
        ("bahtText", ["4", "5"]),
        ("dollarText", ["4", "5"]),
        ("decimalHalfWidth", ["4", "5"]),
    ];
    for (kind, notes, letter, default) in [("footnote", "footnotes", "N", ["4", "5"]), ("endnote", "endnotes", "E", ["iv", "v"])] {
        let body = paragraph(&[words("a"), reference(kind, 1), words("b"), reference(kind, 2)].concat());
        let place = |format: &str| placed(&body, &numbered(kind, &format!(r#"{format}<w:numStart w:val="4"/>"#)));
        let text = |[first, second]: [&str; 2]| format!("a{first}b{second}\n{first} {letter}1\n{second} {letter}2");
        for (format, numbers) in kept {
            let expected = (text(numbers), vec![moved(notes, numbers[0])]);
            assert_eq!(place(&format!(r#"<w:numFmt w:val="{format}"/>"#)), expected, "{kind} {format}");
        }
        assert_eq!(place(""), (text(default), vec![moved(notes, default[0])]), "{kind} without a format");
        // Three digits are a custom format, with another one for readers that don't have it.
        let custom = r#"<mc:AlternateContent><mc:Choice Requires="w14"><w:numFmt w:val="custom" w:format="001, 002, 003, ..."/></mc:Choice><mc:Fallback><w:numFmt w:val="decimal"/></mc:Fallback></mc:AlternateContent>"#;
        assert_eq!(place(custom), (text(["004", "005"]), vec![moved(notes, "004")]), "{kind}");
        // A custom format VectorCraft doesn't have is written in that other one, with a warning.
        let four = custom.replace("001, 002, 003, ...", "0001, 0002, 0003, ...").replace("decimal", "upperLetter");
        let warning = format!("the Word document's {notes} in a number format VectorCraft doesn't have were numbered A, B, C");
        assert_eq!(place(&four), (text(["D", "E"]), vec![moved(notes, "D"), warning]), "{kind}");
        let first_three = if kind == "footnote" { "1, 2, 3" } else { "i, ii, iii" };
        let replaced = format!("the Word document's {notes} in a number format VectorCraft doesn't have were numbered {first_three}");
        for format in ["chicago", "none", "custom"] {
            let expected = (text(default), vec![moved(notes, default[0]), replaced.clone()]);
            assert_eq!(place(&format!(r#"<w:numFmt w:val="{format}"/>"#)), expected, "{kind} {format}");
        }
        // The format in its place is that of the fallback, not that of another choice.
        let choice = r#"</mc:Choice><mc:Choice Requires="w15"><w:numFmt w:val="upperRoman"/></mc:Choice>"#;
        let two = four.replace("upperLetter", "lowerLetter").replace("</mc:Choice>", choice);
        let warning = format!("the Word document's {notes} in a number format VectorCraft doesn't have were numbered a, b, c");
        let expected = (text(["d", "e"]), vec![moved(notes, "d"), warning]);
        assert_eq!(place(&two), expected, "{kind} with two choices");
        // The fallback of another property isn't one for the format.
        let position =
            r#"<mc:AlternateContent><mc:Choice Requires="w14"/><mc:Fallback><w:pos w:val="pageBottom"/></mc:Fallback></mc:AlternateContent>"#;
        assert_eq!(place(&[position, &two].concat()), expected, "{kind} after another block");
        // Of blocks in one another, the inner one gives its fallback first.
        let around = |inner: &str| {
            format!(
                r#"<mc:AlternateContent><mc:Choice Requires="w14">{inner}</mc:Choice><mc:Fallback><w:numFmt w:val="upperRoman"/></mc:Fallback></mc:AlternateContent>"#
            )
        };
        assert_eq!(place(&around(&two)), expected, "{kind} in another block");
        let within = four.replace(r#"<w:numFmt w:val="upperLetter"/>"#, &two);
        assert_eq!(place(&within), expected, "{kind} with a block in the fallback");
        // One VectorCraft doesn't have either leaves it to the outer one.
        let warning = format!("the Word document's {notes} in a number format VectorCraft doesn't have were numbered I, II, III");
        let expected = (text(["IV", "V"]), vec![moved(notes, "IV"), warning]);
        assert_eq!(place(&around(&four.replace("upperLetter", "chicago"))), expected, "{kind} with the outer fallback");
    }
}

/// The warning about formats VectorCraft doesn't have names each kind of number that sections have in
/// place of them once.
#[test]
fn the_warning_names_the_numbers_of_every_section() {
    let letters = r#"<mc:AlternateContent><mc:Choice Requires="w14"><w:numFmt w:val="custom"/></mc:Choice><mc:Fallback><w:numFmt w:val="upperLetter"/></mc:Fallback></mc:AlternateContent>"#;
    let letters = numbered("footnote", letters);
    let digits = section(&footnotes("chicago", "", ""), &refers("Two", 2));
    let body = [section(&letters, &refers("One", 1)), digits, paragraph(&refers("Three", 3)), last(&letters)].concat();
    let (text, warnings) = placed(&body, "");
    assert_eq!(text, "OneA\nTwo2\nThreeC\nA N1\n2 N2\nC N3");
    let replaced = "the Word document's footnotes in a number format VectorCraft doesn't have were numbered A, B, C or 1, 2, 3";
    assert_eq!(warnings, [moved("footnotes", ""), replaced.to_string()]);
}

/// A section's properties take the place of the document's one by one, for the text up to the
/// paragraph that holds them. The starting number is that of the first note after a restart.
#[test]
fn sections_have_their_own_formats_and_restarts() {
    let body = [
        paragraph(&refers("One", 1)),
        section(&footnotes("lowerLetter", "", ""), &refers("Two", 2)),
        section("", &refers("Three", 3)),
        paragraph(&refers("Four", 4)),
        last(&footnotes("", "9", "continuous")),
    ]
    .concat();
    let (text, warnings) = placed(&body, &footnotes("upperRoman", "4", "eachSect"));
    assert_eq!(text, "Oned\nTwoe\nThreeIV\nFourV\nd N1\ne N2\nIV N3\nV N4");
    assert_eq!(warnings, [moved("footnotes", "")], "the numbers don't run on");
    // Without restarts, the numbers go on through the sections in the format of each one.
    let body = [section(&footnotes("lowerLetter", "3", ""), &refers("One", 1)), paragraph(&refers("Two", 2)), last(&footnotes("", "7", ""))].concat();
    assert_eq!(placed(&body, ""), ("Onec\nTwo4\nc N1\n4 N2".to_string(), vec![moved("footnotes", "")]));
    let body = [section(&footnotes("", "3", ""), &refers("One", 1)), paragraph(&refers("Two", 2)), last("")].concat();
    assert_eq!(placed(&body, ""), ("One3\nTwo4\n3 N1\n4 N2".to_string(), vec![moved("footnotes", "3")]));
    // The first note has the starting number of its own section, whatever a section without notes has.
    let body = [section(&footnotes("", "5", ""), &words("One")), paragraph(&refers("Two", 1)), last(&footnotes("", "3", ""))].concat();
    assert_eq!(placed(&body, ""), ("One\nTwo3\n3 N1".to_string(), vec![moved("footnotes", "3")]));
}

/// The footnotes and the endnotes have formats, starting numbers and restarts apart.
#[test]
fn footnotes_and_endnotes_are_numbered_apart() {
    let both = |text: &str, id: i64| [refers(text, id), reference("endnote", id)].concat();
    let ends = numbered("endnote", r#"<w:numFmt w:val="upperLetter"/><w:numStart w:val="2"/><w:numRestart w:val="eachSect"/>"#);
    let body = [section("", &both("One", 1)), section(&ends, &both("Two", 2)), paragraph(&both("Three", 3)), last(&ends)].concat();
    let (text, warnings) = placed(&body, "");
    assert_eq!(text, "One1i\nTwo2B\nThree3B\n1 N1\n2 N2\n3 N3\ni E1\nB E2\nB E3");
    assert_eq!(warnings, [moved("footnotes", "1"), moved("endnotes", "")]);
}

/// The type of a section, which says where it starts.
fn starts(at: &str) -> String {
    format!(r#"<w:type w:val="{at}"/>"#)
}

/// Numbers that restart on each page restart at each section that starts on a new page, with a warning
/// once an earlier note could be on the same page.
#[test]
fn restarts_on_each_page_are_at_sections_that_start_a_page() {
    let paged = footnotes("", "", "eachPage");
    let one = paragraph(&refers("One", 1));
    assert_eq!(placed(&one, &paged), ("One1\n1 N1".to_string(), vec![moved("footnotes", "1")]));
    let two = [one, paragraph(&refers("Two", 2))].concat();
    let expected = vec![moved("footnotes", "1"), PAGED.to_string()];
    assert_eq!(placed(&two, &paged), ("One1\nTwo2\n1 N1\n2 N2".to_string(), expected));
    let sections = |kind: &str| [section("", &refers("One", 1)), paragraph(&refers("Two", 2)), last(kind)].concat();
    // No earlier note is on the page of a section that starts a new one.
    for kind in [String::new(), starts("nextPage"), starts("evenPage"), starts("oddPage")] {
        let expected = ("One1\nTwo1\n1 N1\n1 N2".to_string(), vec![moved("footnotes", "")]);
        assert_eq!(placed(&sections(&kind), &paged), expected, "{kind}");
    }
    // Other sections can start on the same page: their notes go on with the numbers.
    for kind in ["continuous", "nextColumn"].map(starts) {
        let expected = ("One1\nTwo2\n1 N1\n2 N2".to_string(), vec![moved("footnotes", "1"), PAGED.to_string()]);
        assert_eq!(placed(&sections(&kind), &paged), expected, "{kind}");
        let (text, _) = placed(&sections(&kind), &footnotes("", "", "eachSect"));
        assert_eq!(text, "One1\nTwo1\n1 N1\n1 N2", "restarts at each section are at every one: {kind}");
    }
}

/// The page of a note can hold a note of an earlier section when no section after that one starts on a
/// new page, whether or not the numbers restart in between.
#[test]
fn a_page_can_hold_notes_of_more_than_one_section() {
    let paged = footnotes("", "", "eachPage");
    let expected = |warnings: &[&str]| {
        let moved = moved("footnotes", "");
        let warnings = [moved.as_str()].iter().chain(warnings).map(|w| w.to_string()).collect::<Vec<_>>();
        ("One1\nTwo\nThree1\n1 N1\n1 N2".to_string(), warnings)
    };
    // Three sections, the second of the type `at` with the restarts `restart` and the text `two`.
    let body = |at: &str, restart: &str, two: &str| {
        let middle = [footnotes("", "", restart), starts(at)].concat();
        let end = [paragraph(&refers("Three", 2)), last(&starts("continuous"))].concat();
        [section("", &refers("One", 1)), section(&middle, two), end].concat()
    };
    assert_eq!(placed(&body("continuous", "eachSect", &words("Two")), &paged), expected(&[PAGED]));
    // The section without notes starts a page, so no earlier note is on the page of the last one.
    for restart in ["eachSect", "eachPage", "continuous"] {
        assert_eq!(placed(&body("nextPage", restart, &words("Two")), &paged), expected(&[]), "{restart}");
    }
    // One with a note that goes on with the numbers can share its page with the last note.
    let (text, warnings) = placed(&body("nextPage", "continuous", &refers("Two", 3)), &paged);
    assert_eq!(text, "One1\nTwo2\nThree3\n1 N1\n2 N3\n3 N2");
    assert_eq!(warnings, [moved("footnotes", "1"), PAGED.to_string()]);
}

/// Another reference to a note repeats its mark in any section. A reference with a mark of its own and
/// one in hidden or deleted text are not counted.
#[test]
fn only_the_first_reference_to_a_note_that_shows_a_number_is_counted() {
    let custom = run(r#"<w:footnoteReference w:customMarkFollows="1" w:id="3"/><w:t>*</w:t>"#);
    let hidden = run(r#"<w:rPr><w:vanish/></w:rPr><w:footnoteReference w:id="4"/>"#);
    let deleted = format!("<w:del>{}</w:del>", reference("footnote", 5));
    let body = [
        section("", &[words("One"), hidden, deleted, reference("footnote", 1)].concat()),
        paragraph(&[words("Two"), reference("footnote", 1), custom, reference("footnote", 2)].concat()),
        last(&footnotes("upperRoman", "", "eachSect")),
    ]
    .concat();
    let (text, _) = placed(&body, &footnotes("", "3", ""));
    // The note of the custom mark has no number to show.
    assert_eq!(text, "One3\nTwo3*III\n3 N1\n N3\nIII N2");
}

/// A note referred to in a text box is counted after the notes of the main text, in the last section.
#[test]
fn a_note_of_a_text_box_belongs_to_the_last_section() {
    let anchored = [refers("One", 1), run(&boxed(&paragraph(&refers("Box", 2))))].concat();
    let ends = footnotes("upperRoman", "", "eachSect");
    let body = [section(&footnotes("lowerLetter", "", ""), &anchored), paragraph(&refers("Two", 3)), last(&ends)].concat();
    let (text, warnings) = placed(&body, "");
    assert_eq!(text, "Onea\nTwoI\nBoxII\na N1\nI N3\nII N2");
    assert_eq!(warnings, [BOXES.to_string(), moved("footnotes", "")]);
    // The text box is on the page of an earlier section, where the numbers restart on each page.
    let body = [section("", &anchored), paragraph(&words("Two")), last("")].concat();
    let (text, warnings) = placed(&body, &footnotes("", "", "eachPage"));
    assert_eq!(text, "One1\nTwo\nBox1\n1 N1\n1 N2");
    assert_eq!(warnings, [BOXES.to_string(), moved("footnotes", ""), PAGED.to_string()]);
}

/// Section properties in a table, a text box or a note end no section, and neither do those of a
/// paragraph whose mark was deleted.
#[test]
fn section_properties_outside_the_main_text_end_no_section() {
    let other = footnotes("upperRoman", "7", "eachSect");
    let inside = section(&other, &refers("In", 1));
    let table = format!("<w:tbl><w:tr><w:tc>{inside}</w:tc></w:tr></w:tbl>");
    let deleted = inside.replace("<w:sectPr>", "<w:rPr><w:del/></w:rPr><w:sectPr>");
    let tail = [paragraph(&refers("Out", 2)), last(&footnotes("lowerLetter", "", ""))].concat();
    assert_eq!(placed(&[table, tail.clone()].concat(), "").0, "Ina\nOutb\na N1\nb N2");
    assert_eq!(placed(&[deleted, tail.clone()].concat(), "").0, "InaOutb\na N1\nb N2");
    let boxed = paragraph(&run(&boxed(&inside)));
    assert_eq!(placed(&[boxed, tail].concat(), "").0, "\nOuta\nInb\na N2\nb N1");
}

/// A starting number of 0 is 1. One past the largest, and any other value that the standard doesn't
/// list, count as left out.
#[test]
fn values_that_are_not_listed_count_as_left_out() {
    let body = |own: &str| [paragraph(&refers("One", 1)), last(own)].concat();
    let document = footnotes("upperLetter", "3", "");
    let first = |own: &str| placed(&body(own), &document);
    let expected = |number: &str| (format!("One{number}\n{number} N1"), vec![moved("footnotes", number)]);
    assert_eq!(first(&footnotes("", "0", "")), expected("A"));
    assert_eq!(first(&footnotes("", "65535", "")), expected("65535"));
    for start in ["65536", "-1", "x"] {
        assert_eq!(first(&footnotes("", start, "sometimes")), expected("C"), "{start}");
    }
    assert_eq!(first(&numbered("footnote", "<w:numFmt/><w:numStart/>")), expected("C"));
    for format in ["x", "", "UpperRoman"] {
        assert_eq!(first(&numbered("footnote", &format!(r#"<w:numFmt w:val="{format}"/>"#))), expected("C"), "{format}");
    }
    // A listed format VectorCraft doesn't have takes the place of the document's.
    let (text, mut warnings) = expected("3");
    warnings.push("the Word document's footnotes in a number format VectorCraft doesn't have were numbered 1, 2, 3".to_string());
    for format in ["hex", "thaiCounting"] {
        assert_eq!(first(&footnotes(format, "", "")), (text.clone(), warnings.clone()), "{format}");
    }
    let body = paragraph(&refers("One", 1));
    assert_eq!(placed(&body, &footnotes("x", "3", "")), expected("3"), "the document's own format");
    // The listed format in the same block counts, without a warning.
    let block = r#"<mc:AlternateContent><mc:Choice Requires="w14"><w:numFmt w:val="x"/></mc:Choice><mc:Fallback><w:numFmt w:val="lowerLetter"/></mc:Fallback></mc:AlternateContent><w:numStart w:val="3"/>"#;
    assert_eq!(placed(&body, &numbered("footnote", block)), expected("c"), "with a fallback");
}

/// One settings part gives the notes their numbers and even pages their header, which comes after the
/// notes.
#[test]
fn the_settings_number_the_notes_and_give_even_pages_their_header() {
    let main = main_part(&[paragraph(&refers("One", 1)), last(r#"<w:headerReference w:type="even" r:id="h"/>"#)].concat());
    let rels = r#"<Relationships><Relationship Id="h" Type="header" Target="h.xml"/></Relationships>"#;
    let foot = notes_part("footnotes", &note("footnote", 1, "Note"));
    let header = notes_part("hdr", &paragraph(&words("Head")));
    let place = |even: &str| {
        let settings = settings_part(&[even, &footnotes("upperRoman", "", "")].concat());
        let files = [
            ("word/document.xml", main.as_str()),
            ("word/_rels/document.xml.rels", rels),
            ("word/footnotes.xml", &foot),
            ("word/h.xml", &header),
            ("word/settings.xml", &settings),
        ];
        let (t, warnings) = place(&mut session(), &crate::cmd::fileio::zip::store(&files).unwrap());
        (t.plain_text(), warnings)
    };
    let (text, warnings) = place("<w:evenAndOddHeaders/>");
    assert_eq!(text, "OneI\nI Note\nHead");
    assert_eq!(warnings, [moved("footnotes", "I"), "the Word document's headers and footers were placed after its text, each one once".to_string()]);
    assert_eq!(place("").0, "OneI\nI Note");
}

/// The settings are read from the part that the main part's relationships name, in either form of the
/// namespaces, for a document with notes only. When the part is there and can't be read, the numbers
/// are those of a document without settings, with a warning.
#[test]
fn settings_that_cannot_be_read_leave_the_default_numbers() {
    let settings = settings_part(&footnotes("upperRoman", "", ""));
    let foot = notes_part("footnotes", &note("footnote", 1, "Note"));
    let place = |body: &str, target: &str, part: Option<&str>| {
        let main = main_part(body);
        let rels = format!(r#"<Relationships><Relationship Id="rId1" Type="{}/settings" Target="{target}"/></Relationships>"#, STRICT[2]);
        let mut files = vec![("word/document.xml", main.as_str()), ("word/_rels/document.xml.rels", rels.as_str())];
        files.push(("word/footnotes.xml", foot.as_str()));
        files.extend(part.map(|part| ("word/more/set.xml", part)));
        let (t, warnings) = place(&mut session(), &crate::cmd::fileio::zip::store(&files).unwrap());
        (t.plain_text(), warnings)
    };
    let body = paragraph(&refers("Text", 1));
    let roman = ("TextI\nI Note".to_string(), vec![moved("footnotes", "I")]);
    let plain = ("Text1\n1 Note".to_string(), vec![moved("footnotes", "1")]);
    assert_eq!(place(&body, "more/set.xml", Some(&settings)), roman);
    assert_eq!(place(&body, "more/set.xml", Some(&settings.replace(TRANSITIONAL[0], STRICT[0]))), roman);
    assert_eq!(place(&body, "more/set.xml", None), plain, "the package has no such part");
    assert_eq!(placed_with(&body, None).0, "Text1\n1 N1");
    let unread = |target: &str, part: Option<&str>| {
        let (text, warnings) = place(&body, target, part);
        assert_eq!(text, plain.0);
        let [after, warning] = &warnings[..] else { panic!("two warnings: {warnings:?}") };
        assert_eq!(*after, plain.1[0]);
        let start = "the Word document's settings for the numbers of its footnotes can't be read, so its own numbers may be others: ";
        warning.strip_prefix(start).unwrap_or_else(|| panic!("{warning}")).to_string()
    };
    assert_eq!(unread("document.xml", None), "`word/document.xml` doesn't hold the document's settings");
    let cut = unread("more/set.xml", Some("<w:settings>"));
    assert!(cut.contains("not well-formed"), "{cut}");
    assert_eq!(place(&paragraph(&words("Text")), "more/set.xml", Some("<w:settings>")), ("Text".to_string(), vec![]));
}
