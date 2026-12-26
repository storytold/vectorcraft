//! The pictures of a placed Word document that its theme fills shapes with, and those in locked
//! canvases: inline graphics of its text, as its other pictures are.

use super::docx_pictures::{
    ART, BLUE, RED, TRANSITIONAL, assert_size, drawn, frame, images, main_part, package, paragraph, place, run, session, shown, symbol, words,
};
use super::links::png;

/// A drawing of a rectangle 40 by 20 points with the fill `fill` of its own and the theme's fill `index`.
fn styled(index: &str, fill: &str) -> String {
    let shape = format!(
        r#"<wps:wsp><wps:spPr><a:xfrm><a:ext cx="508000" cy="254000"/></a:xfrm>{fill}</wps:spPr><wps:style><a:lnRef idx="0"/><a:fillRef idx="{index}"><a:schemeClr val="accent1"/></a:fillRef></wps:style></wps:wsp>"#
    );
    run(&frame("inline", &shape, (40, 20)))
}

/// A document of the runs `runs` whose theme's third fill is a blue picture, 10 by 10 pixels, stretched,
/// and whose third background fill is that picture in tiles. `rId1` is that picture in the theme part
/// and a red one, 20 by 10 pixels, in the text.
fn document(runs: &str) -> Vec<u8> {
    let picture = |mode: &str| format!(r#"<a:blipFill><a:blip r:embed="rId1"/>{mode}</a:blipFill>"#);
    let theme = format!(
        r#"<a:theme xmlns:a="{}main" xmlns:r="{}"><a:themeElements><a:fmtScheme><a:fillStyleLst><a:solidFill/><a:gradFill/>{}</a:fillStyleLst><a:bgFillStyleLst><a:solidFill/><a:gradFill/>{}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>"#,
        TRANSITIONAL[1],
        TRANSITIONAL[2],
        picture("<a:stretch/>"),
        picture("<a:tile/>")
    );
    let rels = r#"<Relationships><Relationship Id="rId1" Type="image" Target="../media/fill.png"/></Relationships>"#;
    let parts: [(&str, &[u8]); 4] = [
        ("word/theme/theme1.xml", theme.as_bytes()),
        ("word/theme/_rels/theme1.xml.rels", rels.as_bytes()),
        ("word/media/fill.png", &png(10, 10, BLUE)),
        ("word/media/image1.png", &png(20, 10, RED)),
    ];
    package(&main_part(&paragraph(&[words("Text").as_str(), runs].concat())), &[("rId1", "media/image1.png")], &parts)
}

/// The theme's picture that a shape's style names fills the shape when it has no fill of its own. It is
/// the picture of the theme part's relationship, not of the main part's of the same id.
#[test]
fn a_picture_of_the_theme_that_fills_a_shape_is_placed() {
    let mut s = session();
    let (t, warnings) = place(&mut s, &document(&styled("3", "")));
    assert_eq!(t.plain_text(), format!("Text{ART}"));
    assert_eq!(warnings, Vec::<String>::new());
    let art = drawn(&t);
    let [(bounds, _)] = art[..] else { panic!("one graphic: {art:?}") };
    assert_size(bounds, (40.0, 20.0));
    let pictures = images(&symbol(&s, "Picture"));
    let [image] = &pictures[..] else { panic!("one image: {pictures:?}") };
    assert_eq!((image.width, image.height), (10, 10));
    // An index past 1000 is one of the background fills.
    let (t, warnings) = place(&mut session(), &document(&styled("1003", "")));
    assert_eq!(t.plain_text(), "Text");
    assert_eq!(warnings, ["1 picture in the Word document was left out: repeated as tiles to fill a shape"]);
}

/// The theme's other fills, an index that names none, and the picture of a shape with a fill of its own
/// are left out with the shape.
#[test]
fn a_shape_without_a_picture_of_the_theme_is_left_out() {
    let fills = ["0", "1", "2", "4", "1000", "1001", "1004", "18446744073709551616", "-1", "x"].map(|index| styled(index, ""));
    let own = ["<a:noFill/>", r#"<a:solidFill><a:srgbClr val="FF0000"/></a:solidFill>"#, "<a:grpFill/>"].map(|fill| styled("3", fill));
    let (t, warnings) = place(&mut session(), &document(&[fills.concat(), own.concat()].concat()));
    assert_eq!((t.plain_text(), warnings), ("Text".to_string(), vec![]));
}

/// The pictures of a locked canvas are placed as those of a group are, at the size that the canvas
/// gives them, without the hidden ones.
#[test]
fn a_picture_in_a_locked_canvas_is_placed() {
    let extent = |name: &str, w: u32, h: u32| format!(r#"<a:{name} cx="{}" cy="{}"/>"#, w * 12_700, h * 12_700);
    let picture = |hidden: u32| {
        format!(
            r#"<a:pic><a:nvPicPr><a:cNvPr id="2" name="Logo" hidden="{hidden}"/></a:nvPicPr><a:blipFill><a:blip r:embed="rId1"/><a:stretch/></a:blipFill><a:spPr><a:xfrm>{}</a:xfrm></a:spPr></a:pic>"#,
            extent("ext", 120, 40)
        )
    };
    let canvas = format!(
        r#"<lc:lockedCanvas xmlns:lc="http://schemas.openxmlformats.org/drawingml/2006/lockedCanvas"><a:nvGrpSpPr><a:cNvPr id="0" name=""/></a:nvGrpSpPr><a:grpSpPr><a:xfrm>{}{}</a:xfrm></a:grpSpPr>{}{}</lc:lockedCanvas>"#,
        extent("ext", 60, 30),
        extent("chExt", 120, 60),
        picture(1),
        picture(0)
    );
    let mut s = session();
    let (t, warnings) = place(&mut s, &document(&run(&frame("inline", &canvas, (60, 30)))));
    assert_eq!(t.plain_text(), format!("Text{ART}"));
    assert_eq!((shown(&t), warnings), (vec!["Picture"], vec![]));
    assert_size(drawn(&t)[0].0, (60.0, 20.0));
    assert_eq!(images(&symbol(&s, "Picture"))[0].width, 20);
}
