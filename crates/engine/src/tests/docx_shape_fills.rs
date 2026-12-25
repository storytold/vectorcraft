//! The pictures that fill the shapes of a placed Word document: inline graphics of its text, as its
//! other pictures are.

use craft_geom::{Point, Rect};
use vectorcraft_doc::ImageObject;

use super::docx_notes::{notes_part, reference};
use super::docx_pictures::{
    ART, BLUE, BOXES, RED, TRANSITIONAL, alternate, assert_near, assert_size, boxed, drawn, frame, group, images, main_part, package, paragraph, pic,
    place, run, session, shown, symbol, words,
};
use super::links::png;
use crate::*;

const LINKED: &str = "linked to a file outside the document";
const TILED: &str = "repeated as tiles to fill a shape";
const FITTED: &str = "filling a shape in a way that isn't placed, such as without turning with it";
const DAMAGED: &str = "missing from the document or damaged";

/// The warning that `n` pictures are left out because they are `why`.
fn left_out(n: usize, why: &str) -> String {
    let pictures = if n == 1 { "picture in the Word document was" } else { "pictures in the Word document were" };
    format!("{n} {pictures} left out: {why}")
}

/// The fill of a shape with the picture `rId1`, with `inside` after its image.
pub(super) fn picture_fill(inside: &str) -> String {
    format!(r#"<a:blipFill dpi="0" rotWithShape="1"><a:blip r:embed="rId1"/>{inside}</a:blipFill>"#)
}

/// A DrawingML shape of the geometry `kind`, `w` by `h` points, with `turn` on its transform and the
/// fill `fill`, and `text` in it.
fn shape_of(kind: &str, (w, h): (u32, u32), turn: &str, fill: &str, text: &str) -> String {
    let (cx, cy) = (w * 12_700, h * 12_700);
    let text =
        if text.is_empty() { String::new() } else { format!("<wps:txbx><w:txbxContent>{}</w:txbxContent></wps:txbx>", paragraph(&words(text))) };
    format!(
        r#"<wps:wsp><wps:cNvPr id="2" name="Shape"/><wps:spPr><a:xfrm {turn}><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="{kind}"/>{fill}</wps:spPr>{text}<wps:bodyPr/></wps:wsp>"#
    )
}

/// A drawing of a rectangle `size` points with the fill `fill`.
pub(super) fn filled(size: (u32, u32), fill: &str) -> String {
    frame("anchor", &shape_of("rect", size, "", fill, ""), size)
}

/// A VML rectangle with `attrs`, the fill `fill` and `text` in it.
pub(super) fn vml(attrs: &str, fill: &str, text: &str) -> String {
    let text =
        if text.is_empty() { String::new() } else { format!("<v:textbox><w:txbxContent>{}</w:txbxContent></v:textbox>", paragraph(&words(text))) };
    format!("<w:pict><v:rect {attrs}><v:fill {fill}/>{text}</v:rect></w:pict>")
}

/// A VML rectangle 30 by 15 points with the fill `fill`.
pub(super) fn vml_filled(fill: &str) -> String {
    vml(r#"style="width:30pt;height:15pt""#, fill, "")
}

/// A document of `body` with one red picture, `rId1`, 20 by 10 pixels, a damaged one, `rIdBad`, and
/// one outside the package, `rIdOut`.
pub(super) fn document(body: &str) -> Vec<u8> {
    let rels = [("rId1", "media/image1.png"), ("rIdBad", "media/bad.png"), ("rIdOut", "https://example.com/logo.png")];
    let media: [(&str, &[u8]); 2] = [("word/media/image1.png", &png(20, 10, RED)), ("word/media/bad.png", b"\x89PNG\r\n\x1a\nnot a header")];
    package(&main_part(body), &rels, &media)
}

/// The text placed of a paragraph of `Text` and then `drawings`, each in a run, and the warnings.
fn placed(drawings: &[String]) -> (String, Vec<String>) {
    let runs: String = drawings.iter().map(|d| run(d)).collect();
    let (t, warnings) = place(&mut session(), &document(&paragraph(&[words("Text"), runs].concat())));
    (t.plain_text(), warnings)
}

/// The whole of `image` as it is drawn, what is cropped from it included.
fn whole(image: &ImageObject) -> Rect {
    image.xf.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(image.width), f64::from(image.height)))
}

/// A picture that fills a shape, whatever its outline, is an inline graphic of the shape's size where
/// the shape is anchored, and the same picture in shapes of one size is one symbol.
#[test]
fn a_picture_that_fills_a_shape_is_placed() {
    let mut s = session();
    let fill = picture_fill("<a:srcRect/><a:stretch><a:fillRect/></a:stretch>");
    let ellipse = frame("inline", &shape_of("ellipse", (60, 30), "", &fill, ""), (60, 30));
    // Neither stretched nor tiled.
    let plain = filled((40, 30), &picture_fill(""));
    let vml = vml_filled(r#"r:id="rId1" recolor="t" rotate="t" type="frame""#);
    let body = paragraph(&[words("Be"), run(&filled((60, 30), &fill)), words("fore"), run(&ellipse), run(&plain), run(&vml)].concat());
    let (t, warnings) = place(&mut s, &document(&body));
    assert_eq!(t.plain_text(), format!("Be{ART}fore{ART}{ART}{ART}"));
    assert_eq!(warnings, Vec::<String>::new());
    assert_eq!(shown(&t), ["Picture", "Picture", "Picture 2", "Picture 3"]);
    let art = drawn(&t);
    assert_eq!(art.len(), 4);
    for ((bounds, _), size) in art.iter().zip([(60.0, 30.0), (60.0, 30.0), (40.0, 30.0), (30.0, 15.0)]) {
        assert_size(*bounds, size);
    }
    assert_eq!(images(&symbol(&s, "Picture")).len(), 1);
}

/// The other fills of a shape are left out with it: those that are not pictures, the image of a VML
/// pattern, which only tells where its two colors go, and fills that are off.
#[test]
fn fills_that_are_not_pictures_are_left_out_with_the_shape() {
    let fills = ["<a:noFill/>", "<a:grpFill/>", r#"<a:solidFill><a:srgbClr val="FF0000"/></a:solidFill>"#, r#"<a:pattFill prst="pct5"/>"#];
    let mut drawings: Vec<String> = fills.iter().map(|fill| filled((40, 20), fill)).collect();
    drawings.extend([r#"color="red""#, r#"r:id="rId1" type="pattern""#, r#"r:id="rId1""#, r#"r:id="rId1" type="frame" on="f""#].map(vml_filled));
    drawings.push(vml(r#"style="width:30pt;height:15pt" filled="f""#, r#"r:id="rId1" type="frame""#, ""));
    assert_eq!(placed(&drawings), ("Text".to_string(), vec![]));
}

/// A fill's crop shows part of its image. Its rectangle is the part of the shape that the image
/// covers: the shape cuts off what is past its sides, and an inset picture has the size it covers.
#[test]
fn a_fill_is_cropped_and_offset() {
    let mut s = session();
    let fill = |source: &str, rect: &str| picture_fill(&format!("<a:srcRect {source}/><a:stretch><a:fillRect {rect}/></a:stretch>"));
    let fills = [
        fill(r#"l="25000" b="50%""#, ""),
        fill("", r#"l="-50000" r="-50000""#),
        fill("", r#"l="25000" b="50000""#),
        // The right half of the image over twice the shape's width: the shape shows its right quarter.
        fill(r#"l="50000""#, r#"l="-100000""#),
        // An inset doesn't show what the crop hides.
        fill(r#"l="50000""#, r#"l="50000""#),
        // The image covers nothing of the shape.
        fill("", r#"l="50000" r="50000""#),
        fill("", r#"t="150000" b="-300000""#),
    ];
    let runs: String = fills.iter().map(|fill| run(&filled((60, 20), fill))).collect();
    let (t, warnings) = place(&mut s, &document(&paragraph(&runs)));
    assert_eq!(warnings, Vec::<String>::new());
    // Each picture's size, and the size and left side of its whole image about the picture's center.
    let expected = [
        ((60.0, 20.0), (80.0, 40.0), -50.0),
        ((60.0, 20.0), (120.0, 20.0), -60.0),
        ((45.0, 10.0), (45.0, 10.0), -22.5),
        ((60.0, 20.0), (240.0, 20.0), -210.0),
        ((30.0, 20.0), (60.0, 20.0), -45.0),
    ];
    let (art, names) = (drawn(&t), shown(&t));
    assert_eq!((art.len(), names.len()), (expected.len(), expected.len()));
    for (((bounds, _), name), (size, all, left)) in art.iter().zip(names).zip(expected) {
        assert_size(*bounds, size);
        let image = whole(&images(&symbol(&s, name))[0]);
        assert_size(image, all);
        assert_near(image.x0, left);
    }
}

/// A picture that is repeated as tiles, or that a shape shows in another way that isn't placed, is
/// left out with a warning that says so.
#[test]
fn a_fill_that_cant_be_placed_as_it_is_shown_has_a_warning() {
    let stretched = picture_fill("<a:stretch/>");
    let tiled = picture_fill(r#"<a:tile tx="0" ty="0" sx="50000" sy="50000" flip="none" algn="tl"/>"#);
    let tiles = [filled((40, 20), &tiled), vml_filled(r#"r:id="rId1" type="tile""#)];
    assert_eq!(placed(&tiles), ("Text".to_string(), vec![left_out(2, TILED)]));

    let turned = |turn: &str| {
        let fixed = stretched.replace(r#"rotWithShape="1""#, r#"rotWithShape="0""#);
        frame("anchor", &shape_of("rect", (40, 20), turn, &fixed, ""), (40, 20))
    };
    // The shapes of a group show parts of one picture.
    let grouped =
        |inside: &str| group("", (40, 40), (40, 40), inside).replacen("</a:xfrm></wpg:grpSpPr>", &format!("</a:xfrm>{stretched}</wpg:grpSpPr>"), 1);
    let part = shape_of("rect", (20, 20), "", "<a:grpFill/>", "");
    let inner = group("", (20, 20), (20, 20), &part).replacen("</a:xfrm></wpg:grpSpPr>", "</a:xfrm><a:grpFill/></wpg:grpSpPr>", 1);
    let vml_turned = r#"style="width:30pt;height:15pt;rotation:90""#;
    let fitted = [
        turned(r#"rot="2700000""#),
        turned(r#"flipH="1""#),
        frame("anchor", &grouped(&[part.as_str(), inner.as_str()].concat()), (40, 40)),
        vml(vml_turned, r#"r:id="rId1" type="frame""#, ""),
        vml("", r#"r:id="rId1" type="frame""#, ""),
        vml_filled(r#"r:id="rId1" type="frame" size="0,0" aspect="atLeast""#),
        vml_filled(r#"r:id="rId1" type="frame" size="10pt,10pt""#),
    ];
    assert_eq!(placed(&fitted), ("Text".to_string(), vec![left_out(8, FITTED)]));

    // The fill turns with its shape, or the shape is as if it weren't turned.
    let good = [
        turned(""),
        turned(r#"rot="10800000" flipH="1" flipV="1""#),
        vml(vml_turned, r#"r:id="rId1" type="frame" rotate="t""#, ""),
        vml_filled(r#"r:id="rId1" type="Frame" size="0,0""#),
    ];
    assert_eq!(placed(&good), (format!("Text{ART}{ART}{ART}{ART}"), vec![]));
}

/// A VML shape that doesn't say whether it is filled is as its type says. The type of pictures isn't
/// filled, also when the document doesn't define it.
#[test]
fn a_vml_shape_takes_whether_it_is_filled_from_its_type() {
    let shape =
        |kind: &str, attrs: &str| vml(&format!(r##"type="#{kind}" style="width:30pt;height:15pt" {attrs}"##), r#"r:id="rId1" type="frame""#, "");
    let define = |kind: &str, attrs: &str, shape: String| {
        shape.replacen("<w:pict>", &format!(r#"<w:pict><v:shapetype id="{kind}" {attrs}><v:path/></v:shapetype>"#), 1)
    };
    let unfilled = [define("open", r#"filled="f""#, shape("open", "")), shape("open", ""), shape("_x0000_t75", "")];
    assert_eq!(placed(&unfilled), ("Text".to_string(), vec![]));
    // The type is defined in the form of a drawing that isn't placed.
    let boxed = shape_of("rect", (40, 20), "", "", "New");
    let old = define("open", r#"filled="f""#, vml("", "", "New"));
    let drawings = [alternate(&frame("anchor", &boxed, (40, 20)), &old), shape("open", "")];
    assert_eq!(placed(&drawings), ("Text\nNew".to_string(), vec![BOXES.to_string()]));
    let filled = [
        define("open", r#"filled="f""#, shape("open", r#"filled="t""#)),
        define("_x0000_t202", "", shape("_x0000_t202", "")),
        define("_x0000_t75", r#"filled="t""#, shape("_x0000_t75", "")),
    ];
    assert_eq!(placed(&filled), (format!("Text{ART}{ART}{ART}"), vec![]));
}

/// The `on` of a VML fill goes before what its shape and the shape's type say.
#[test]
fn a_vml_fill_says_itself_whether_it_is_on() {
    let shape =
        |attrs: &str, on: &str| vml(&format!(r#"style="width:30pt;height:15pt" {attrs}"#), &format!(r#"r:id="rId1" type="frame" on="{on}""#), "");
    let unfilled = r#"<w:pict><v:shapetype id="open" filled="f"><v:path/></v:shapetype>"#;
    for attrs in [r#"filled="f""#, r##"type="#open""##, r##"type="#_x0000_t75""##] {
        let drawing = |on: &str| shape(attrs, on).replacen("<w:pict>", unfilled, 1);
        assert_eq!(placed(&[drawing("t")]), (format!("Text{ART}"), vec![]), "{attrs}");
        assert_eq!(placed(&[drawing("f")]), ("Text".to_string(), vec![]), "{attrs}");
    }
    assert_eq!(placed(&[shape(r#"filled="t""#, "f")]), ("Text".to_string(), vec![]));
}

/// A VML rectangle `width` by 15 points of the shape type `kind`, with a picture that fills it.
fn of_type(kind: &str, width: u32) -> String {
    vml(&format!(r##"type="#{kind}" style="width:{width}pt;height:15pt""##), r#"r:id="rId1" type="frame""#, "")
}

/// [`of_type`], after the definition of the type with `attrs`.
fn defined(kind: &str, attrs: &str, width: u32) -> String {
    of_type(kind, width).replacen("<w:pict>", &format!(r#"<w:pict><v:shapetype id="{kind}" {attrs}><v:path/></v:shapetype>"#), 1)
}

/// The relationships `inside` of a part.
fn relationships(inside: &[(&str, &str, &str)]) -> String {
    let one = |(id, kind, target): &(&str, &str, &str)| format!(r#"<Relationship Id="{id}" Type="{}/{kind}" Target="{target}"/>"#, TRANSITIONAL[2]);
    format!("<Relationships>{}</Relationships>", inside.iter().map(one).collect::<String>())
}

/// A shape in a note is of the shape type that another note defines, also when that note is placed
/// after it or not at all.
#[test]
fn a_shape_type_of_a_note_is_that_of_all_notes() {
    let body = paragraph(&[words("Text"), reference("footnote", 2), reference("footnote", 1)].concat());
    let noted = |id: i64, shape: &str| format!(r#"<w:footnote w:id="{id}">{}</w:footnote>"#, paragraph(&[words("Note"), run(shape)].concat()));
    let foot = [
        noted(1, &defined("late", r#"filled="f""#, 30)),
        noted(2, &[of_type("late", 30), of_type("unused", 30), of_type("other", 20)].concat()),
        // The first definition of a type is the one read.
        noted(3, &[defined("unused", r#"filled="f""#, 30), defined("late", r#"filled="t""#, 30)].concat()),
    ];
    let (main, foot) = (main_part(&body), notes_part("footnotes", &foot.concat()));
    let (rels, red) = (relationships(&[("rId1", "image", "red.png")]), png(20, 10, RED));
    let files = [
        ("word/document.xml", main.as_bytes()),
        ("word/footnotes.xml", foot.as_bytes()),
        ("word/_rels/footnotes.xml.rels", rels.as_bytes()),
        ("word/red.png", red.as_slice()),
    ];
    let (t, _) = place(&mut session(), &cmd::fileio::zip::store(&files).unwrap());
    assert_eq!(t.plain_text(), format!("Text12\nNote{ART}\nNote"));
    assert_size(drawn(&t)[0].0, (20.0, 15.0));
}

/// The shape types of the main part, a header and a footer are their own, though they share their
/// ids, also for the text boxes of a header, which are placed after the footer.
#[test]
fn shape_types_are_those_of_their_own_part() {
    let unfilled = r#"filled="f""#;
    let refers = |kind: &str, id: &str| format!(r#"<w:{kind}Reference w:type="default" r:id="{id}"/>"#);
    let section = format!("<w:sectPr>{}{}</w:sectPr>", refers("header", "rIdHead"), refers("footer", "rIdFoot"));
    let text = |text: &str, drawings: &str| paragraph(&[words(text), run(drawings)].concat());
    let main = main_part(&[text("Text", &defined("one", unfilled, 10)), section].concat());
    let in_box = boxed(&text("Box", &of_type("two", 20)));
    // The first type says nothing, so its shapes are filled.
    let head = [defined("one", "", 30), defined("two", r#"filled="t""#, 40), in_box].concat();
    let (head, foot) = (notes_part("hdr", &text("Head", &head)), notes_part("ftr", &text("Foot", &defined("two", unfilled, 50))));
    let picture = ("rId1", "image", "red.png");
    let main_rels = relationships(&[picture, ("rIdHead", "header", "head.xml"), ("rIdFoot", "footer", "foot.xml")]);
    let (rels, red) = (relationships(&[picture]), png(20, 10, RED));
    let files = [
        ("word/document.xml", main.as_bytes()),
        ("word/_rels/document.xml.rels", main_rels.as_bytes()),
        ("word/head.xml", head.as_bytes()),
        ("word/_rels/head.xml.rels", rels.as_bytes()),
        ("word/foot.xml", foot.as_bytes()),
        ("word/_rels/foot.xml.rels", rels.as_bytes()),
        ("word/red.png", red.as_slice()),
    ];
    let (t, _) = place(&mut session(), &cmd::fileio::zip::store(&files).unwrap());
    assert_eq!(t.plain_text(), format!("Text\nHead{ART}{ART}\nFoot\nBox{ART}"));
    let widths: Vec<f64> = drawn(&t).iter().map(|(bounds, _)| bounds.width().round()).collect();
    assert_eq!(widths, [30.0, 40.0, 20.0]);
}

/// A picture that fills the shape behind another picture is left out with a warning, and the picture
/// in front is placed.
#[test]
fn a_picture_behind_another_is_left_out() {
    let behind = pic("rId1", (40, 20), "", "").replace("</a:xfrm>", &format!("</a:xfrm>{}", picture_fill("<a:stretch/>")));
    let front = r#"<v:imagedata r:id="rId1"/>"#;
    let vml = vml_filled(r#"r:id="rId1" type="frame""#).replace("<v:fill", &format!("{front}<v:fill"));
    let drawings = [frame("inline", &behind, (40, 20)), vml.clone()];
    assert_eq!(placed(&drawings), (format!("Text{ART}{ART}"), vec![left_out(2, FITTED)]));
    // When the one in front can't be read, the other form is the one placed.
    let damaged = frame("inline", &behind.replacen("rId1", "rIdBad", 1), (40, 20));
    assert_eq!(placed(&[alternate(&damaged, &vml)]), (format!("Text{ART}"), vec![left_out(1, FITTED)]));
}

/// A shape with a picture and text places both: the picture where the shape is anchored, and the text
/// after the text of the document. The two forms of the shape are one picture and one text box.
#[test]
fn a_shape_with_a_picture_and_text_is_placed_once() {
    let shape = |id: &str, text: &str| {
        let fill = picture_fill("<a:stretch/>").replace("rId1", id);
        frame("anchor", &shape_of("rect", (60, 30), "", &fill, text), (60, 30))
    };
    let old = |id: &str, text: &str| vml(r#"style="width:30pt;height:15pt""#, &format!(r#"r:id="{id}" type="frame""#), text);
    let place_it = |drawing: &str| {
        let (t, warnings) = place(&mut session(), &document(&paragraph(&[words("Be"), run(drawing), words("fore")].concat())));
        let sizes: Vec<f64> = drawn(&t).iter().map(|(bounds, _)| bounds.width().round()).collect();
        (t.plain_text(), sizes, warnings)
    };
    let boxes = || vec![BOXES.to_string()];
    let both = format!("Be{ART}fore\nNew");
    assert_eq!(place_it(&alternate(&shape("rId1", "New"), &old("rId1", "Old"))), (both.clone(), vec![60.0], boxes()));
    // The picture of the first form can't be read, and the one of the other can.
    assert_eq!(place_it(&alternate(&shape("rIdBad", "New"), &old("rId1", "Old"))), (both.clone(), vec![30.0], boxes()));
    let text = "Before\nNew".to_string();
    let warned = |why: &str| vec![BOXES.to_string(), left_out(1, why)];
    assert_eq!(place_it(&alternate(&shape("rIdBad", "New"), &old("rIdBad", "Old"))), (text.clone(), vec![], warned(DAMAGED)));
    // Only the other form has text.
    assert_eq!(place_it(&alternate(&shape("rIdBad", ""), &old("rIdOut", "New"))), (text.clone(), vec![], warned(DAMAGED)));
    assert_eq!(place_it(&alternate(&shape("rId1", ""), &old("rId1", "New"))), (both, vec![60.0], boxes()));
    let tiled = shape("rId1", "").replace("<a:stretch/>", "<a:tile/>");
    assert_eq!(place_it(&alternate(&tiled, &old("rId1", "New"))), (text.clone(), vec![], warned(TILED)));
    // A picture that isn't a fill can show the whole drawing, so it doesn't join the text of the other.
    let whole = frame("inline", &pic("rId1", (40, 20), "", ""), (40, 20));
    let whole_too = alternate(&shape("rIdBad", "New"), &whole);
    assert_eq!(place_it(&whole_too), (text.clone(), vec![], warned(DAMAGED)));
    // It isn't read, so the document has the symbol of the other picture only.
    let mut s = session();
    let (t, _) = place(&mut s, &document(&paragraph(&[run(&whole_too), run(&shape("rId1", ""))].concat())));
    assert_eq!((shown(&t), s.doc().unwrap().doc.symbols.iter().filter(|s| s.name.starts_with("Picture")).count()), (vec!["Picture"], 1));
    // Beside a repeated picture, one that can't be read is still looked for in the other form.
    let mixed = [shape_of("rect", (20, 20), "", &picture_fill("<a:tile/>"), ""), pic("rIdBad", (20, 20), "", "")].concat();
    let mixed = frame("inline", &group("", (40, 40), (40, 40), &mixed), (40, 40));
    assert_eq!(place_it(&alternate(&mixed, &whole)), (format!("Be{ART}fore"), vec![40.0], vec![]));
    // The first form says that the shape has no picture.
    let plain = shape("rId1", "New").replace(&picture_fill("<a:stretch/>"), "<a:noFill/>");
    assert_eq!(place_it(&alternate(&plain, &old("rId1", "Old"))), (text.clone(), vec![], boxes()));
    // The first form says that the picture is repeated.
    let tiled = shape("rId1", "New").replace("<a:stretch/>", "<a:tile/>");
    assert_eq!(place_it(&alternate(&tiled, &old("rId1", "Old"))).0, text);
    let tiled = filled((60, 30), &picture_fill("<a:tile/>"));
    assert_eq!(place_it(&alternate(&tiled, &old("rId1", ""))), ("Before".to_string(), vec![], vec![left_out(1, TILED)]));
}

/// A picture that fills a shape in a group has the size, turn and flip that the group gives the
/// shape, and one that fills a drawing canvas has the size of the canvas.
#[test]
fn a_fill_in_a_group_is_scaled_and_turned_with_it() {
    let mut s = session();
    let stretched = picture_fill("<a:stretch/>");
    let inside = shape_of("rect", (60, 20), r#"flipV="1""#, &stretched, "");
    let turned = frame("inline", &group(r#"rot="5400000""#, (100, 100), (200, 100), &inside), (100, 100));
    let canvas = frame("inline", &format!("<wpc:wpc><wpc:bg>{stretched}</wpc:bg><wpc:whole/></wpc:wpc>"), (90, 60));
    let old = r#"<w:pict><v:group style="width:100pt;height:50pt" coordsize="1000,1000"><v:rect style="width:400;height:400"><v:fill r:id="rId1" type="frame"/></v:rect></v:group></w:pict>"#;
    let (t, warnings) = place(&mut s, &document(&paragraph(&[run(&turned), run(&canvas), run(old)].concat())));
    assert_eq!(warnings, Vec::<String>::new());
    let art = drawn(&t);
    assert_eq!(art.len(), 3);
    for ((bounds, _), size) in art.iter().zip([(20.0, 30.0), (90.0, 60.0), (40.0, 20.0)]) {
        assert_size(*bounds, size);
    }
    // The shape's flip is before the group's turn: the image's top side, at the bottom, goes left.
    let xf = images(&symbol(&s, shown(&t)[0]))[0].xf;
    assert!((xf * Point::new(10.0, 0.0)).x < -1.0);
    assert!((xf * Point::new(0.0, 5.0)).y < -1.0);
}

/// A linked fill is never read, however it is shown, and has the warning of linked pictures. A damaged
/// or missing one has the warning of those, and those of hidden and deleted shapes have none.
#[test]
fn fills_that_are_linked_hidden_or_damaged_are_left_out() {
    let fill = picture_fill("<a:stretch/>");
    let linked = [
        filled((40, 20), &fill.replace("r:embed", "r:link")),
        filled((40, 20), &fill.replace("rId1", "rIdOut")),
        filled((40, 20), &picture_fill("<a:tile/>").replace("rId1", "rIdOut")),
        vml_filled(r#"r:id="rIdOut" type="frame""#),
        vml_filled(r#"src="https://example.com/seal.png" type="tile""#),
    ];
    assert_eq!(placed(&linked), ("Text".to_string(), vec![left_out(5, LINKED)]));
    let damaged = ["rIdBad", "rIdGone"].map(|id| filled((40, 20), &fill.replace("rId1", id)));
    assert_eq!(placed(&damaged), ("Text".to_string(), vec![left_out(2, DAMAGED)]));

    let good = filled((40, 20), &fill);
    let locked = |attrs: &str| {
        let shape = format!(r#"<a:sp><a:nvSpPr><a:cNvPr id="2" name="Shape" {attrs}/></a:nvSpPr><a:spPr>{fill}</a:spPr></a:sp>"#);
        let ns = "http://schemas.openxmlformats.org/drawingml/2006/lockedCanvas";
        filled((40, 20), "").replace("<wps:wsp>", &format!(r#"<lc:lockedCanvas xmlns:lc="{ns}">{shape}</lc:lockedCanvas><wps:wsp>"#))
    };
    // A shape with no size of its own.
    assert_eq!(placed(&[locked("")]), ("Text".to_string(), vec![left_out(1, FITTED)]));
    let hidden = [
        run(&locked(r#"hidden="1""#)),
        run(&good.replace(r#"name="Shape""#, r#"name="Shape" hidden="1""#)),
        run(&vml(r#"style="width:30pt;height:15pt;visibility:hidden""#, r#"r:id="rId1" type="frame""#, "")),
        run(&format!("<w:rPr><w:vanish/></w:rPr>{good}")),
        format!("<w:del>{}</w:del>", run(&good)),
    ];
    let (t, warnings) = place(&mut session(), &document(&paragraph(&[words("Text"), hidden.concat()].concat())));
    assert_eq!((t.plain_text().as_str(), warnings), ("Text", vec![]));
}

/// A picture that fills a shape in a header is that of the header's own relationships.
#[test]
fn a_fill_in_a_header_is_that_of_its_own_part() {
    let mut s = session();
    let drawing = filled((40, 20), &picture_fill("<a:stretch/>"));
    let body = format!(r#"{}<w:sectPr><w:headerReference w:type="default" r:id="rIdHead"/></w:sectPr>"#, paragraph(&words("Text")));
    let (main, head) = (main_part(&body), notes_part("hdr", &paragraph(&run(&drawing))));
    let rels = |id: &str, kind: &str, target: &str| {
        format!(r#"<Relationships><Relationship Id="{id}" Type="{}/{kind}" Target="{target}"/></Relationships>"#, TRANSITIONAL[2])
    };
    // The main part has no `rId1`.
    let (main_rels, head_rels) = (rels("rIdHead", "header", "head.xml"), rels("rId1", "image", "blue.png"));
    let blue = png(30, 10, BLUE);
    let files = [
        ("word/document.xml", main.as_bytes()),
        ("word/_rels/document.xml.rels", main_rels.as_bytes()),
        ("word/head.xml", head.as_bytes()),
        ("word/_rels/head.xml.rels", head_rels.as_bytes()),
        ("word/blue.png", blue.as_slice()),
    ];
    let (t, _) = place(&mut s, &cmd::fileio::zip::store(&files).unwrap());
    assert_eq!(t.plain_text(), format!("Text\n{ART}"));
    let pictures = images(&symbol(&s, "Picture"));
    assert_eq!(pictures.iter().map(|image| image.width).collect::<Vec<_>>(), [30]);
}
