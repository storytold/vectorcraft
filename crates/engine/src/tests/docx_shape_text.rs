//! The text of the shapes in a placed Word document's locked canvases: text after its text, as that of
//! its other text boxes is.

use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::text::Kashida;
use vectorcraft_doc::{CharPosition, CharStyle, Justify, ParaDirection, ParaStyle, TextObject};

use super::docx_pictures::{BOXES, TRANSITIONAL, alternate, boxed, frame, main_part, package, paragraph, place, run, session, words};

/// The text `body` of a shape of a locked canvas.
fn text_shape(body: &str) -> String {
    format!("<a:txSp><a:txBody><a:bodyPr/>{body}</a:txBody><a:useSpRect/></a:txSp>")
}

/// A shape of a locked canvas with the text `body`.
fn shape(body: &str) -> String {
    format!(r#"<a:sp><a:nvSpPr><a:cNvPr id="2" name="Box"/></a:nvSpPr><a:spPr/>{}</a:sp>"#, text_shape(body))
}

/// A run that holds a locked canvas of `shapes`.
fn canvas(shapes: &str) -> String {
    let canvas = format!(r#"<lc:lockedCanvas xmlns:lc="{}lockedCanvas"><a:grpSpPr/>{shapes}</lc:lockedCanvas>"#, TRANSITIONAL[1]);
    run(&frame("inline", &canvas, (60, 30)))
}

/// A DrawingML paragraph of the word `text`.
fn line(text: &str) -> String {
    format!("<a:p><a:r><a:t>{text}</a:t></a:r></a:p>")
}

/// A document of the paragraph content `body`, whose styles give 22 pt type, centered, and whose theme
/// has the fonts Arial and Georgia.
fn document(body: &str) -> Vec<u8> {
    let theme = format!(
        r#"<a:theme xmlns:a="{}main"><a:themeElements><a:fontScheme><a:majorFont><a:latin typeface="Arial"/></a:majorFont><a:minorFont><a:latin typeface="Georgia"/></a:minorFont></a:fontScheme></a:themeElements></a:theme>"#,
        TRANSITIONAL[1]
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{}"><w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="44"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:jc w:val="center"/></w:pPr></w:pPrDefault></w:docDefaults></w:styles>"#,
        TRANSITIONAL[0]
    );
    let parts: [(&str, &[u8]); 2] = [("word/theme/theme1.xml", theme.as_bytes()), ("word/styles.xml", styles.as_bytes())];
    package(&main_part(&paragraph(body)), &[], &parts)
}

/// The type that the text `body` of one shape places after the document's.
fn placed(body: &str) -> TextObject {
    let (t, warnings) = place(&mut session(), &document(&[words("Text"), canvas(&shape(body))].concat()));
    assert_eq!(warnings, [BOXES]);
    t
}

/// The attributes of the run `text` of `t`.
#[track_caller]
fn style_of(t: &TextObject, text: &str) -> CharStyle {
    t.runs.iter().find(|r| r.text == text).unwrap_or_else(|| panic!("no run {text:?} in {:?}", t.plain_text())).style.clone()
}

/// A shape's paragraphs, line breaks and fields are paragraphs after the text of the document, in their
/// own formatting and not in that of the document's styles. The text and the shape's are one undo step.
#[test]
fn the_text_of_a_shape_in_a_locked_canvas_is_placed() {
    let mut s = session();
    let body = [
        r#"<a:p><a:r><a:rPr lang="en-US" sz="2400" b="1"/><a:t>Title</a:t></a:r><a:r><a:t> of</a:t></a:r><a:fld id="{0}" type="slidenum"><a:rPr/><a:pPr/><a:t> 3</a:t></a:fld></a:p>"#,
        r#"<a:p><a:r><a:t>two</a:t></a:r><a:br><a:rPr/></a:br><a:r><a:t>lines</a:t></a:r><a:endParaRPr sz="900"/></a:p>"#,
        // A blank paragraph at its end is left out.
        "<a:p/>",
    ];
    let steps = s.doc().unwrap().history.undo.len();
    let (t, warnings) = place(&mut s, &document(&[words("Te"), canvas(&shape(&body.concat())), words("xt")].concat()));
    assert_eq!(t.plain_text(), "Text\nTitle of 3\ntwo\nlines");
    assert_eq!(warnings, [BOXES]);
    let title = style_of(&t, "Title");
    assert_eq!((title.size, title.font_style.as_str()), (24.0, "Bold"));
    let rest = style_of(&t, " of 3\ntwo\nlines");
    assert_eq!((rest.size, rest.font_style.as_str()), (18.0, "Regular"));
    let aligned: Vec<_> = t.paragraph_styles().iter().map(|p| p.justify).collect();
    assert_eq!(aligned, [Justify::Center, Justify::Left, Justify::Left, Justify::Left]);
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "one undo step");
}

/// Each run property that type has a counterpart for sets that alone. A value out of range or of
/// another kind sets nothing.
#[test]
fn run_properties_of_a_shape_are_read_in_drawingml_units() {
    let styled =
        |attrs: &str, inside: &str| style_of(&placed(&format!("<a:p><a:r><a:rPr {attrs}>{inside}</a:rPr><a:t>word</a:t></a:r></a:p>")), "word");
    let plain = styled("", "");
    let family = |name: &str| CharStyle { font_family: name.into(), ..plain.clone() };
    let face = |name: &str| CharStyle { font_style: name.into(), ..plain.clone() };
    let color = |value: &str| format!(r#"<a:solidFill><a:srgbClr val="{value}"/></a:solidFill>"#);
    let latin = |name: &str| format!(r#"<a:latin typeface="{name}"/>"#);
    let red = CharStyle { fill: Paint::solid(Color::rgb8(255, 0, 16)), ..plain.clone() };
    let cases = [
        (r#"sz="1050""#, String::new(), CharStyle { size: 10.5, ..plain.clone() }),
        (r#"b="1""#, String::new(), face("Bold")),
        (r#"i="true""#, String::new(), face("Italic")),
        (r#"b="1" i="1""#, String::new(), face("Bold Italic")),
        (r#"u="wavyDbl""#, String::new(), CharStyle { underline: true, ..plain.clone() }),
        (r#"strike="sngStrike""#, String::new(), CharStyle { strikethrough: true, ..plain.clone() }),
        (r#"strike="dblStrike""#, String::new(), CharStyle { strikethrough: true, ..plain.clone() }),
        (r#"cap="all""#, String::new(), CharStyle { all_caps: true, ..plain.clone() }),
        ("", latin("Courier New"), family("Courier New")),
        ("", latin("+mj-lt"), family("Arial")),
        ("", latin("+mn-lt"), family("Georgia")),
        ("", color("FF0010"), red),
        // Out of range, or not a value of the property.
        (r#"sz="0""#, String::new(), plain.clone()),
        (r#"sz="1e999""#, String::new(), plain.clone()),
        (r#"b="0" i="x" u="none" strike="noStrike" cap="none" baseline="0""#, String::new(), plain.clone()),
        ("", [latin(""), color("red")].concat(), plain.clone()),
        ("", r#"<a:solidFill><a:schemeClr val="accent1"/></a:solidFill>"#.to_string(), plain.clone()),
        ("", latin("+mn-ea"), plain.clone()),
    ];
    for (attrs, inside, style) in cases {
        assert_eq!(styled(attrs, &inside), style, "{attrs} {inside}");
    }
    assert!(styled(r#"cap="small""#, "").small_caps.is_some());
    assert!(matches!(styled(r#"baseline="30000""#, "").position, CharPosition::Superscript(_)));
    assert!(matches!(styled(r#"baseline="-25%""#, "").position, CharPosition::Subscript(_)));
}

/// A paragraph and its runs take what they don't say from its level of the shape's list styles. A space
/// or a color that isn't read replaces that of the level, a bullet's paragraph has no hanging first line,
/// and `a:defPPr` and a paragraph's own `a:defRPr` say nothing.
#[test]
fn a_paragraph_of_a_shape_takes_its_level_of_the_list_styles() {
    let styles = concat!(
        r#"<a:lstStyle><a:defPPr algn="r" marL="12700"><a:defRPr sz="1000" i="1"/></a:defPPr>"#,
        r#"<a:lvl1pPr algn="ctr"><a:defRPr sz="2000" i="1"><a:solidFill><a:srgbClr val="FF0010"/></a:solidFill></a:defRPr></a:lvl1pPr>"#,
        r#"<a:lvl2pPr algn="r" marL="457200" indent="-228600"><a:spcBef><a:spcPts val="600"/></a:spcBef>"#,
        r#"<a:spcAft><a:spcPct val="50000"/></a:spcAft><a:buChar char="*"/></a:lvl2pPr></a:lstStyle>"#,
    );
    let line = |ppr: &str, rpr: &str, text: &str| format!("<a:p>{ppr}<a:r>{rpr}<a:t>{text}</a:t></a:r></a:p>");
    let body = [
        styles.to_string(),
        line("", "", "first"),
        line(r#"<a:pPr lvl="1"/>"#, "", "second"),
        line(
            r#"<a:pPr lvl="1" algn="just" marL="0"><a:spcBef><a:spcPct val="0"/></a:spcBef><a:buNone/><a:defRPr b="1"/></a:pPr>"#,
            r#"<a:rPr sz="3000"/>"#,
            "own",
        ),
        line(r#"<a:pPr lvl="9"/>"#, "", "none"),
        line(
            r#"<a:pPr algn="justLow" marL="127000" marR="254000" rtl="1"/>"#,
            r#"<a:rPr i="0"><a:solidFill><a:schemeClr val="tx1"/></a:solidFill></a:rPr>"#,
            "right",
        ),
    ];
    let t = placed(&body.concat());
    assert_eq!(t.plain_text(), "Text\nfirst\nsecond\nown\nnone\nright");
    let (red, new) = (Paint::solid(Color::rgb8(255, 0, 16)), CharStyle::default().fill);
    let styled = [
        ("first", 20.0, "Italic", &red),
        ("second", 18.0, "Regular", &new),
        ("own", 30.0, "Regular", &new),
        ("none", 18.0, "Regular", &new),
        ("right", 20.0, "Regular", &new),
    ];
    for (word, size, face, fill) in styled {
        let style = &t.runs.iter().find(|r| r.text.contains(word)).unwrap().style;
        assert_eq!((style.size, style.font_style.as_str(), &style.fill), (size, face, fill), "{word}");
    }
    let plain = ParaStyle::default();
    let aligned = |justify| ParaStyle { justify, ..plain.clone() };
    let expected = [
        aligned(Justify::Center),
        ParaStyle { left_indent: 36.0, space_before: 6.0, ..aligned(Justify::Right) },
        ParaStyle { first_line_indent: -18.0, ..aligned(Justify::JustifyLeft) },
        plain.clone(),
        ParaStyle {
            justify: Justify::JustifyRight,
            kashida: Kashida::Short,
            left_indent: 20.0,
            right_indent: 10.0,
            direction: Some(ParaDirection::RightToLeft),
            ..plain.clone()
        },
    ];
    assert_eq!(t.paragraph_styles()[1..], expected);
}

/// The text of shapes is in the order of the anchors with that of the other text boxes, shape after
/// shape in the order of the file, also in groups and without a shape around it. A shape with blank text
/// places nothing.
#[test]
fn the_text_of_shapes_is_in_order_with_the_text_boxes() {
    let blank = ["", "<a:p/>", r#"<a:p><a:r><a:t> </a:t></a:r></a:p><a:p><a:endParaRPr b="1"/></a:p>"#].map(shape).concat();
    let group = format!("<a:grpSp><a:grpSpPr/>{}{}</a:grpSp>", shape(&line("2")), text_shape(&line("3")));
    let first = [blank.clone(), shape(&line("1")), blank.clone(), group].concat();
    let body = [words("Text"), canvas(&first), run(&boxed(&paragraph(&words("4")))), canvas(&shape(&line("5"))), canvas(&blank)];
    let (t, warnings) = place(&mut session(), &document(&body.concat()));
    assert_eq!(t.plain_text(), "Text\n1\n2\n3\n4\n5");
    assert_eq!(warnings, [BOXES]);
}

/// The text of a hidden shape and of a canvas in hidden text is left out, and that of a canvas that the
/// file also holds in another form is placed once: that of the first form that has some.
#[test]
fn hidden_and_alternate_text_of_shapes_is_placed_as_that_of_text_boxes_is() {
    let hidden = shape(&line("hidden")).replace(r#"name="Box""#, r#"name="Box" hidden="1""#);
    let shown = canvas(&[hidden, shape(&line("shown"))].concat());
    let vanished = canvas(&shape(&line("vanished"))).replace("<w:r>", "<w:r><w:rPr><w:vanish/></w:rPr>");
    let forms = |body: &str, text: &str| {
        let choice = canvas(&shape(body)).replace("<w:r>", "").replace("</w:r>", "");
        let content = paragraph(&words(text));
        let fallback = format!("<w:pict><v:rect><v:textbox><w:txbxContent>{content}</w:txbxContent></v:textbox></v:rect></w:pict>");
        run(&alternate(&choice, &fallback))
    };
    let body = [words("Text"), shown, vanished, forms(&line("choice"), "unused"), forms("<a:p><a:endParaRPr/></a:p>", "fallback")];
    let (t, warnings) = place(&mut session(), &document(&body.concat()));
    assert_eq!(t.plain_text(), "Text\nshown\nchoice\nfallback");
    assert_eq!(warnings, [BOXES]);
}

/// The text of shapes counts towards the most text, paragraphs, runs and text boxes a document may have.
#[test]
fn the_text_of_shapes_counts_towards_the_limits() {
    // Shapes without text are no text boxes.
    let blank = text_shape("<a:p/>").repeat(10_001);
    let (t, warnings) = place(&mut session(), &document(&[words("Text"), canvas(&blank)].concat()));
    assert_eq!(t.plain_text(), "Text");
    assert!(warnings.is_empty(), "{warnings:?}");
    let bold = r#"<a:r><a:rPr b="1"/><a:t>b</a:t></a:r><a:r><a:t>r</a:t></a:r>"#;
    let past = [
        ("text boxes", text_shape(&line("x")).repeat(10_001)),
        ("text", shape(&line(&"x".repeat(2_100_000))).repeat(2)),
        ("paragraphs", shape(&["<a:p/>".repeat(100_001), line("end")].concat())),
        ("runs", shape(&format!("<a:p>{}</a:p>", bold.repeat(50_001)))),
    ];
    for (what, shapes) in past {
        let docx = document(&[words("Text"), canvas(&shapes)].concat());
        let params = json!({"name": "letter.docx", "dataBase64": vectorcraft_format::base64_encode(&docx)});
        let e = session().execute("file.place", &params).unwrap_err().to_string();
        assert!(e.contains("too much text or formatting"), "{what}: {e}");
    }
}
