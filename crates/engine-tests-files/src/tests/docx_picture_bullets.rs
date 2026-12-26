//! The picture bullets of the lists of a placed Word document: inline graphics at the start of their
//! paragraphs.

use super::docx_notes::notes_part;
use super::docx_pictures::{ART, BLUE, RED, alternate, assert_size, drawn, images, inline, main_part, place, run, session, shown, symbol, words};
use super::links::png;
use crate::*;

const LINKED: &str = "linked to a file outside the document";
const DAMAGED: &str = "missing from the document or damaged";

/// The warning about picture bullets placed as characters, the first of which is `why`.
fn as_characters(why: &str) -> String {
    format!("picture bullets in the Word document were placed as characters: the first of them is {why}")
}

/// The picture bullet `id`, 9 by 9 points, of the relationship `rel` of the numbering part.
fn bullet(id: u32, rel: &str) -> String {
    format!(
        r#"<w:numPicBullet w:numPicBulletId="{id}"><w:pict><v:shape style="width:9pt;height:9pt"><v:imagedata r:id="{rel}"/></v:shape></w:pict></w:numPicBullet>"#
    )
}

/// The list level `index` with the text `text`, the picture bullet `id` and `more`: a bullet in the font
/// Symbol, unless `more` starts with another format.
fn level(index: u32, text: &str, id: u32, more: &str) -> String {
    format!(
        r#"<w:lvl w:ilvl="{index}">{more}<w:numFmt w:val="bullet"/><w:lvlText w:val="{text}"/><w:lvlPicBulletId w:val="{id}"/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr><w:rPr><w:rFonts w:ascii="Symbol"/></w:rPr></w:lvl>"#
    )
}

/// A paragraph at the level `index` of the list.
fn item(index: u32, runs: &str) -> String {
    format!(r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="{index}"/><w:numId w:val="1"/></w:numPr></w:pPr>{runs}</w:p>"#)
}

/// A document of `body` with a list of `levels` and the picture bullets `bullets`. `rId1` is a red
/// picture, 20 by 10 pixels, in the text, and a blue one, 10 by 10 pixels, in the numbering part, where
/// `rIdBad` is a damaged picture and `rIdOut` one outside the package.
fn document(body: &str, bullets: &str, levels: &str) -> Vec<u8> {
    let one = |id: &str, target: &str| format!(r#"<Relationship Id="{id}" Type="image" Target="{target}"/>"#);
    let out = r#"<Relationship Id="rIdOut" Type="image" Target="https://example.com/dot.png" TargetMode="External"/>"#;
    let rels = |inside: &str| format!("<Relationships>{inside}</Relationships>");
    let numbering = notes_part(
        "numbering",
        &format!(r#"{bullets}<w:abstractNum w:abstractNumId="1">{levels}</w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>"#),
    );
    let (main, main_rels) = (main_part(body), rels(&one("rId1", "media/image1.png")));
    let numbering_rels = rels(&[one("rId1", "media/dot.png"), one("rIdBad", "media/bad.png"), out.to_string()].concat());
    let files: [(&str, &[u8]); 7] = [
        ("word/document.xml", main.as_bytes()),
        ("word/_rels/document.xml.rels", main_rels.as_bytes()),
        ("word/numbering.xml", numbering.as_bytes()),
        ("word/_rels/numbering.xml.rels", numbering_rels.as_bytes()),
        ("word/media/image1.png", &png(20, 10, RED)),
        ("word/media/dot.png", &png(10, 10, BLUE)),
        ("word/media/bad.png", b"\x89PNG\r\n\x1a\nnot a header"),
    ];
    cmd::fileio::zip::store(&files).unwrap()
}

/// A picture bullet is an inline graphic at the start of its paragraph, at the size the numbering part
/// gives it, with the level's tab after it. Its picture is that of the numbering part's relationship,
/// not of the main part's of the same id, and two levels that share a bullet show one symbol.
#[test]
fn a_picture_bullet_is_an_inline_graphic_before_the_text() {
    let mut s = session();
    let body = [item(0, &words("One")), item(1, &[words("Two"), run(&inline("rId1", (40, 20)))].concat())].concat();
    let levels = [level(0, "\u{F0B7}", 3, ""), level(1, "\u{F0B7}", 3, "")].concat();
    let (t, warnings) = place(&mut s, &document(&body, &bullet(3, "rId1"), &levels));
    assert_eq!(t.plain_text(), format!("{ART}\tOne\n{ART}\tTwo{ART}"));
    assert_eq!(warnings, Vec::<String>::new());
    assert_eq!(shown(&t), ["Picture", "Picture", "Picture 2"]);
    let sizes = |name: &str| images(&symbol(&s, name)).iter().map(|im| (im.width, im.height)).collect::<Vec<_>>();
    assert_eq!((sizes("Picture"), sizes("Picture 2")), (vec![(10, 10)], vec![(20, 10)]));
    let art = drawn(&t);
    assert_eq!(art.len(), 3);
    for ((bounds, _), size) in art.iter().zip([(9.0, 9.0), (9.0, 9.0), (40.0, 20.0)]) {
        assert_size(*bounds, size);
    }
    for p in t.paragraph_styles() {
        assert!(p.list.is_none(), "no list draws a second marker");
    }
}

/// A bullet in alternate content is the first of its forms with a picture that can be placed.
#[test]
fn a_picture_bullet_can_have_several_forms() {
    let forms = |choice: &str, fallback: &str| {
        let bullets = format!(
            r#"<mc:AlternateContent><mc:Choice Requires="v">{choice}</mc:Choice><mc:Fallback>{fallback}</mc:Fallback></mc:AlternateContent>"#
        );
        let (t, warnings) = place(&mut session(), &document(&item(0, &words("One")), &bullets, &level(0, "\u{F0B7}", 0, "")));
        (t.plain_text(), drawn(&t).iter().map(|(bounds, _)| bounds.width().round()).collect::<Vec<_>>(), warnings)
    };
    let drawing = |rel: &str| format!(r#"<w:numPicBullet w:numPicBulletId="0">{}</w:numPicBullet>"#, inline(rel, (6, 6)));
    let placed = |width: f64| (format!("{ART}\tOne"), vec![width], vec![]);
    assert_eq!(forms(&bullet(0, "rId1"), &drawing("rId1")), placed(9.0));
    assert_eq!(forms(&bullet(0, "rIdBad"), &drawing("rId1")), placed(6.0));
    // The one in the fallback has another number.
    assert_eq!(forms(&bullet(1, "rId1"), &bullet(0, "rId1")), placed(9.0));
    assert_eq!(forms(&bullet(0, "rIdOut"), &drawing("rIdBad")), ("One".to_string(), vec![], vec![as_characters(LINKED)]));
    // The text in a form isn't placed, so the picture is that of the next one, also when the bullet
    // itself holds the two forms.
    let label = format!("<w:pict><v:shape><v:textbox><w:txbxContent><w:p>{}</w:p></w:txbxContent></v:textbox></v:shape></w:pict>", words("Label"));
    let of = |inside: &str| format!(r#"<w:numPicBullet w:numPicBulletId="0">{inside}</w:numPicBullet>"#);
    assert_eq!(forms(&of(&label), &drawing("rId1")), placed(6.0));
    assert_eq!(forms(&of(&alternate(&label, &inline("rId1", (6, 6)))), ""), placed(6.0));
    assert_eq!(forms(&of(&[label.clone(), inline("rIdBad", (9, 9))].concat()), &drawing("rId1")), placed(6.0));
    assert_eq!(forms(&of(&label), &drawing("rIdOut")), ("One".to_string(), vec![], vec![as_characters(LINKED)]));
}

/// A picture bullet taller than its marker's type is scaled down to the type's size, in proportion. A
/// picture in the text keeps its own size.
#[test]
fn a_picture_bullet_is_no_taller_than_its_type() {
    let large = bullet(0, "rId1").replace("width:9pt;height:9pt", "width:216pt;height:108pt");
    let dot = level(0, "\u{F0B7}", 0, "").replace("<w:rPr>", r#"<w:rPr><w:sz w:val="40"/>"#);
    let body = item(0, &[words("One"), run(&inline("rId1", (60, 30)))].concat());
    let (t, warnings) = place(&mut session(), &document(&body, &large, &dot));
    assert_eq!((t.plain_text(), warnings), (format!("{ART}\tOne{ART}"), vec![]));
    let art = drawn(&t);
    assert_eq!(art.len(), 2);
    for ((bounds, _), size) in art.iter().zip([(40.0, 20.0), (60.0, 30.0)]) {
        assert_size(*bounds, size);
    }
}

/// Each character of a level's text is replaced by the picture, those of a number too, and what goes
/// after the marker stays.
#[test]
fn a_picture_bullet_replaces_each_character_of_the_marker() {
    let levels = [
        level(0, "AA", 0, r#"<w:suff w:val="space"/>"#),
        level(1, "%2)", 0, r#"<w:start w:val="7"/><w:numFmt w:val="decimal"/>"#),
        level(2, "", 0, r#"<w:suff w:val="nothing"/>"#),
    ]
    .concat();
    let body: String = (0..3).map(|i| item(i, &words("Text"))).collect();
    let (t, warnings) = place(&mut session(), &document(&body, &bullet(0, "rId1"), &levels));
    assert_eq!(t.plain_text(), format!("{ART}{ART} Text\n{ART}{ART}\tText\nText"));
    assert_eq!(warnings, Vec::<String>::new());
}

/// When a bullet's picture can't be placed, its paragraphs have the characters it replaces, as a list
/// where a list draws them, with one warning that says why the first one can't.
#[test]
fn a_picture_bullet_that_cannot_be_placed_is_the_levels_character() {
    let body = [item(0, &words("One")), item(0, &words("Two"))].concat();
    let hidden = bullet(0, "rId1").replace("height:9pt", "height:9pt;visibility:hidden");
    let cases = [
        (bullet(0, "rIdBad"), DAMAGED),
        (bullet(0, "rIdNone"), DAMAGED),
        // No bullet has the number that the level names.
        (bullet(1, "rId1"), DAMAGED),
        (r#"<w:numPicBullet w:numPicBulletId="0"/>"#.to_string(), DAMAGED),
        (hidden, DAMAGED),
        (bullet(0, "rIdOut"), LINKED),
        // Of two bullets with one number, the first is read.
        ([bullet(0, "rIdOut"), bullet(0, "rId1")].concat(), LINKED),
    ];
    for (bullets, why) in cases {
        let (t, warnings) = place(&mut session(), &document(&body, &bullets, &level(0, "\u{F0B7}", 0, "")));
        assert_eq!(t.plain_text(), "One\nTwo", "{bullets}");
        assert_eq!(warnings, [as_characters(why)], "{bullets}");
        let lists: Vec<bool> = t.paragraph_styles().iter().map(|p| p.list.is_some()).collect();
        assert_eq!(lists, [true, true], "{bullets}");
    }
    // Characters that no list draws are text.
    let (t, warnings) = place(&mut session(), &document(&body, &bullet(0, "rIdBad"), &level(0, "=&gt;", 0, "")));
    assert_eq!(t.plain_text(), "=>\tOne\n=>\tTwo");
    assert_eq!(warnings, [as_characters(DAMAGED)]);
}

/// The characters placed instead of a picture bullet have the warning of any other marker's: an arrow of
/// a symbol font placed as a dot, and a number in a format that lists don't have. There is none when the
/// picture is placed, nor for an empty paragraph, which has no marker.
#[test]
fn the_characters_placed_for_a_picture_bullet_tell_what_they_changed() {
    let dots = "the Word document's list bullets from a symbol font that no list bullet is like were placed as dots";
    let digits = "the Word document's list numbers in a format VectorCraft doesn't have were written in Arabic digits";
    let arrow = level(0, "\u{F0AE}", 0, "");
    let number = level(0, "%1.", 0, r#"<w:start w:val="1"/><w:numFmt w:val="hebrew1"/>"#);
    let one = item(0, &words("One"));
    let warned = |body: &str, rel: &str, levels: &str| place(&mut session(), &document(body, &bullet(0, rel), levels)).1;
    for (levels, changed) in [(&arrow, dots), (&number, digits)] {
        assert_eq!(warned(&one, "rIdBad", levels), [changed.to_string(), as_characters(DAMAGED)]);
        assert_eq!(warned(&one, "rId1", levels), Vec::<String>::new());
        let empty = [item(0, ""), format!("<w:p>{}</w:p>", words("One"))].concat();
        assert_eq!(warned(&empty, "rIdBad", levels), Vec::<String>::new());
    }
}

/// The picture of a bullet is the first of its drawing that can be placed. The ones before it that can't
/// be have no warning, and the ones after it aren't placed.
#[test]
fn a_picture_bullet_is_the_first_picture_that_can_be_placed() {
    let shape =
        |rel: &str, side: u32, more: &str| format!(r#"<v:shape style="width:{side}pt;height:{side}pt{more}"><v:imagedata r:id="{rel}"/></v:shape>"#);
    let befores = [
        shape("rIdBad", 9, ""),
        shape("rIdNone", 9, ""),
        shape("rIdOut", 9, ""),
        shape("rId1", 9, ";visibility:hidden"),
        [shape("rIdBad", 9, ""), shape("rIdOut", 9, "")].concat(),
    ];
    for before in befores {
        let shapes = [before.clone(), shape("rId1", 6, ""), shape("rId1", 8, "")].concat();
        let bullets = format!(r#"<w:numPicBullet w:numPicBulletId="0"><w:pict>{shapes}</w:pict></w:numPicBullet>"#);
        let (t, warnings) = place(&mut session(), &document(&item(0, &words("One")), &bullets, &level(0, "\u{F0B7}", 0, "")));
        assert_eq!((t.plain_text(), warnings), (format!("{ART}\tOne"), vec![]), "{before}");
        let art = drawn(&t);
        assert_eq!(art.len(), 1, "{before}");
        assert_size(art[0].0, (6.0, 6.0));
    }
}

/// The shapes of a bullet are filled as the shape types of the numbering part say, and the shapes in the
/// text after it as those of the main part do, when both have a type of one id.
#[test]
fn the_shape_types_of_a_picture_bullet_are_those_of_its_part() {
    let kind = |filled: &str| format!(r#"<v:shapetype id="box" filled="{filled}"><v:path/></v:shapetype>"#);
    let shape = |side: u32| format!(r##"<v:shape type="#box" style="width:{side}pt;height:{side}pt"><v:fill r:id="rId1" type="frame"/></v:shape>"##);
    let image = r#"<v:shape style="width:6pt;height:6pt"><v:imagedata r:id="rId1"/></v:shape>"#;
    // Whether the shapes of each part's type are filled, and the sides of the pictures placed.
    for (numbering, main, sides) in [("f", "t", vec![6.0, 12.0]), ("t", "f", vec![9.0]), ("t", "t", vec![9.0, 12.0]), ("f", "f", vec![6.0])] {
        let bullets = format!(r#"<w:numPicBullet w:numPicBulletId="0"><w:pict>{}{}{image}</w:pict></w:numPicBullet>"#, kind(numbering), shape(9));
        let text = [words("One"), run(&format!("<w:pict>{}{}</w:pict>", kind(main), shape(12)))].concat();
        let (t, warnings) = place(&mut session(), &document(&item(0, &text), &bullets, &level(0, "\u{F0B7}", 0, "")));
        assert_eq!(warnings, Vec::<String>::new(), "{numbering} {main}");
        let art = drawn(&t);
        assert_eq!(art.len(), sides.len(), "{numbering} {main}");
        for ((size, ..), side) in art.iter().zip(sides) {
            assert_size(*size, (side, side));
        }
    }
}

/// A picture bullet follows the rules of the markers placed as text: an empty paragraph has none
/// outside a table, a cell's has a space after it, and a hidden one isn't placed. The picture of one
/// that no paragraph shows isn't read, so a damaged one has no warning.
#[test]
fn a_picture_bullet_is_placed_where_a_marker_is() {
    let dot = level(0, "\u{F0B7}", 0, "");
    let placed = |body: &str, rel: &str, levels: &str| {
        let (t, warnings) = place(&mut session(), &document(body, &bullet(0, rel), levels));
        (t.plain_text(), warnings)
    };
    let one = item(0, &words("One"));
    assert_eq!(placed(&[item(0, ""), one.clone()].concat(), "rId1", &dot), (format!("\n{ART}\tOne"), vec![]));
    let table = format!("<w:tbl><w:tr><w:tc>{one}</w:tc><w:tc>{}</w:tc></w:tr></w:tbl>", item(0, ""));
    assert_eq!(placed(&table, "rId1", &dot), (format!("{ART} One\t{ART}"), vec![]));
    let hidden = dot.replace("<w:rPr>", "<w:rPr><w:vanish/>");
    assert_eq!(placed(&one, "rIdBad", &hidden), ("One".to_string(), vec![]));
    let empty = [item(0, ""), format!("<w:p>{}</w:p>", words("One"))].concat();
    assert_eq!(placed(&empty, "rIdBad", &dot), ("\nOne".to_string(), vec![]));
}

/// A picture bullet that its level puts at the right of its place starts at the same place as another
/// one.
#[test]
fn a_right_aligned_picture_bullet_starts_where_the_line_does() {
    let art = |more: &str| {
        let docx = document(&item(0, &words("One")), &bullet(0, "rId1"), &level(0, "\u{F0B7}", 0, more));
        let (t, warnings) = place(&mut session(), &docx);
        assert_eq!((t.plain_text(), warnings), (format!("{ART}\tOne"), vec![]));
        drawn(&t)
    };
    let (left, right) = (art(""), art(r#"<w:lvlJc w:val="right"/>"#));
    assert_eq!(left.len(), 1);
    assert_eq!(right, left);
}
