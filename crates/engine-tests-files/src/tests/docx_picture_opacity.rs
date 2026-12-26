//! The opacity of the pictures of a placed Word document: that of the art of their symbols.

use serde_json::json;
use vectorcraft_doc::Node;

use super::clip;
use super::docx_pictures::{
    alternate, assert_size, drawn, frame, group, images, inline, main_part, metafile, package, paragraph, pic, place, run, session, shown, symbol,
};
use super::docx_shape_fills::{document, filled, picture_fill, vml, vml_filled};
use crate::*;

/// `drawing` with `effects` in its one image.
fn with_effects(drawing: &str, effects: &str) -> String {
    let (start, rest) = drawing.split_once("<a:blip ").expect("an image");
    let (image, end) = rest.split_once("/>").expect("the end of the image");
    assert!(!end.contains("<a:blip "), "one image");
    format!("{start}<a:blip {image}>{effects}</a:blip>{end}")
}

/// `drawing` with the fixed alpha `amount` on its one image.
fn faint(drawing: &str, amount: &str) -> String {
    with_effects(drawing, &format!(r#"<a:alphaModFix amt="{amount}"/>"#))
}

/// The opacity of the symbol that each of the `drawings` places, one inline graphic each.
fn opacities(s: &mut Session, drawings: &[String]) -> Vec<f32> {
    let runs: String = drawings.iter().map(|d| run(d)).collect();
    let (t, warnings) = place(s, &document(&paragraph(&runs)));
    assert_eq!(warnings, Vec::<String>::new());
    assert_eq!(shown(&t).len(), drawings.len(), "a picture of each drawing");
    shown(&t).into_iter().map(|name| symbol(s, name).opacity).collect()
}

/// The opacity of every object of `art` that isn't opaque.
fn see_through(art: &Node) -> Vec<f32> {
    let mut found = vec![];
    art.walk(&mut |n| found.extend((n.opacity != 1.0).then_some(n.opacity)));
    found
}

/// The fixed alpha of an image, in thousandths of a percent or with a percent sign, is the opacity of
/// a picture and of the fill of a shape. It is 100% without an amount or with one that is no number,
/// and an amount out of range is the nearest one in it.
#[test]
fn a_picture_has_the_fixed_alpha_of_its_image() {
    let amounts = [("50000", 0.5), ("50%", 0.5), ("0", 0.0), ("150000", 1.0), ("-20000", 0.0), ("x", 1.0), ("NaN", 1.0), ("1e999", 1.0), ("", 1.0)];
    let mut effects: Vec<(String, f32)> = amounts.iter().map(|(amount, opacity)| (format!(r#"<a:alphaModFix amt="{amount}"/>"#), *opacity)).collect();
    effects.extend([
        (String::new(), 1.0),
        ("<a:alphaModFix/>".to_string(), 1.0),
        // Each one is of what the one before leaves.
        (r#"<a:alphaModFix amt="50000"/><a:grayscl/><a:alphaModFix amt="50%"/>"#.to_string(), 0.25),
        // Another effect on the alpha.
        (r#"<a:alphaBiLevel thresh="50000"/>"#.to_string(), 1.0),
    ]);
    for plain in [inline("rId1", (40, 20)), filled((40, 20), &picture_fill("<a:stretch/>"))] {
        for (effects, opacity) in &effects {
            assert_eq!(opacities(&mut session(), &[with_effects(&plain, effects)]), [*opacity], "{effects}");
        }
    }
}

/// The opacity of a VML fill is a fraction, a percentage or a number of 65,536ths. A fill without one
/// has that of its shape.
#[test]
fn a_vml_fill_has_its_opacity() {
    let values = [
        (".5", 0.5),
        ("50%", 0.5),
        ("32768f", 0.5),
        ("0", 0.0),
        ("0f", 0.0),
        ("2", 1.0),
        ("200%", 1.0),
        ("-1", 0.0),
        ("x", 1.0),
        ("NaN", 1.0),
        ("", 1.0),
    ];
    for (value, opacity) in values {
        let fill = vml_filled(&format!(r#"r:id="rId1" type="frame" opacity="{value}""#));
        assert_eq!(opacities(&mut session(), &[fill]), [opacity], "{value}");
    }
    let shape = |fill: &str| vml(r#"style="width:30pt;height:15pt" opacity="50%""#, &format!(r#"r:id="rId1" type="frame" {fill}"#), "");
    let shapes = [shape(""), shape(r#"opacity="x""#), shape(r#"opacity="16384f""#)];
    assert_eq!(opacities(&mut session(), &shapes), [0.5, 0.5, 0.25]);
}

/// One image shown at two opacities is two symbols that share it, and the same opacity written in two
/// ways is one. A picture that can't be seen takes its room.
#[test]
fn pictures_of_one_image_share_it_at_any_opacity() {
    let mut s = session();
    let picture = inline("rId1", (40, 20));
    let drawings = [picture.clone(), faint(&picture, "50000"), faint(&picture, "50%"), faint(&picture, "0"), faint(&picture, "100000")];
    let runs: String = drawings.iter().map(|d| run(d)).collect();
    let (t, warnings) = place(&mut s, &document(&paragraph(&runs)));
    assert_eq!(warnings, Vec::<String>::new());
    assert_eq!(shown(&t), ["Picture", "Picture 2", "Picture 2", "Picture 3", "Picture"]);
    assert_eq!(["Picture", "Picture 2", "Picture 3"].map(|name| symbol(&s, name).opacity), [1.0, 0.5, 0.0]);
    let key = |name: &str| images(&symbol(&s, name))[0].key.clone();
    assert_eq!((key("Picture 2"), key("Picture 3")), (key("Picture"), key("Picture")));
    assert_eq!(s.doc().unwrap().doc.images.len(), 1);
    let art = drawn(&t);
    assert_eq!(art.len(), 5);
    for (bounds, _) in art {
        assert_size(bounds, (40.0, 20.0));
    }
}

/// The opacity is on the whole of a picture once: over its crop and turn, those of its group
/// included, and over all the objects of a metafile.
#[test]
fn the_opacity_is_that_of_the_whole_picture() {
    let mut s = session();
    let cropped = pic("rId1", (60, 20), r#"<a:srcRect l="25000"/>"#, r#"flipH="1""#);
    let turned = frame("inline", &group(r#"rot="5400000""#, (100, 100), (200, 100), &cropped), (100, 100));
    assert_eq!(opacities(&mut s, &[faint(&turned, "50000")]), [0.5]);
    assert_eq!(see_through(&symbol(&s, "Picture")), [0.5]);

    let mut s = session();
    let emf = metafile(vectorcraft_metafile::Kind::Emf);
    let body = paragraph(&run(&faint(&inline("rId1", (120, 80)), "50000")));
    let (t, _) = place(&mut s, &package(&main_part(&body), &[("rId1", "media/image1.emf")], &[("word/media/image1.emf", &emf)]));
    assert_eq!(shown(&t), ["Picture"]);
    let art = symbol(&s, "Picture");
    assert_eq!((art.opacity, see_through(&art)), (0.5, vec![0.5]));
}

/// The opacity is that of the form of a drawing, or of an image, that is placed.
#[test]
fn the_opacity_is_that_of_the_form_placed() {
    let old = vml_filled(r#"r:id="rId1" type="frame" opacity="25%""#);
    let new = |id: &str| faint(&filled((40, 20), &picture_fill("<a:stretch/>").replace("rId1", id)), "50000");
    assert_eq!(opacities(&mut session(), &[alternate(&new("rId1"), &old)]), [0.5]);
    assert_eq!(opacities(&mut session(), &[alternate(&new("rIdBad"), &old)]), [0.25]);

    let image = |id: &str, amount: &str| format!(r#"<a:blip r:embed="{id}"><a:alphaModFix amt="{amount}"/></a:blip>"#);
    let images = alternate(&image("rIdBad", "75%"), &image("rId1", "50%"));
    let fill = picture_fill("<a:stretch/>").replace(r#"<a:blip r:embed="rId1"/>"#, &images);
    assert_eq!(opacities(&mut session(), &[filled((40, 20), &fill)]), [0.5]);
}

/// The opacity is drawn, and a saved, SVG or PDF copy of the document opens with it.
#[test]
fn the_opacity_is_drawn_saved_and_exported() {
    let mut s = clip::session();
    let docx = document(&paragraph(&run(&faint(&inline("rId1", (40, 20)), "50000"))));
    let params = json!({"name": "letter.docx", "dataBase64": vectorcraft_format::base64_encode(&docx), "rect": [0, 0, 100, 100]});
    let placed = s.execute("file.place", &params).unwrap();
    let node = s.doc().unwrap().doc.node(NodeId(placed["ids"][0].as_u64().unwrap())).unwrap().clone();
    let NodeKind::Text(t) = &node.kind else { panic!("not type") };
    let art = drawn(t);
    assert_eq!(art.len(), 1);
    let center = t.xf * art[0].0.center();
    let assert_faint = |s: &Session, what: &str| {
        let [r, g, _, a] = clip::render(s).pixel(center.x as u32, center.y as u32);
        assert!(r > g && (110..=145).contains(&a), "{what}: {r} {g} {a}");
    };
    assert_faint(&s, "drawn");
    for format in ["vectorcraft", "svg", "pdf"] {
        let data = s.execute("document.export", &json!({"format": format})).unwrap()["dataBase64"].clone();
        let mut opened = Session::new();
        opened.execute("document.open", &json!({"name": format!("letter.{format}"), "dataBase64": data})).unwrap();
        assert_faint(&opened, format);
        if format == "vectorcraft" {
            assert_eq!(symbol(&opened, "Picture").opacity, 0.5);
        }
    }
}
