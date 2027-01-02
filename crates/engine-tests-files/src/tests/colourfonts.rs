//! Colour fonts through the session: the SVG importer it registers reads OpenType SVG glyphs,
//! which then draw, export and outline as art.

use serde_json::{Value, json};
use vectorcraft_doc::NodeKind;
use vectorcraft_text::test_fonts::{SVG_CHAR, source_sans_gid, svg_font};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn ids(v: &Value) -> Vec<NodeId> {
    v["ids"].as_array().unwrap().iter().map(|x| NodeId(x.as_u64().unwrap())).collect()
}

fn node(s: &Session, id: NodeId) -> vectorcraft_doc::Node {
    s.doc().unwrap().doc.node(id).cloned().unwrap()
}

/// `font` with licence flags (OS/2 `fsType`) that forbid embedding it.
fn not_embeddable(mut font: Vec<u8>) -> Vec<u8> {
    let tables = usize::from(u16::from_be_bytes([font[4], font[5]]));
    let os2 = (0..tables).map(|i| 12 + 16 * i).find(|r| &font[*r..*r + 4] == b"OS/2").unwrap();
    let at = u32::from_be_bytes(font[os2 + 8..os2 + 12].try_into().unwrap()) as usize;
    font[at + 8..at + 10].copy_from_slice(&0x0002u16.to_be_bytes());
    font
}

/// The fills of `pdf`'s art read back, and where each is.
fn fills_of(pdf: &[u8]) -> Vec<(vectorcraft_color::Paint, craft_geom::Rect)> {
    let back = vectorcraft_pdf::import_with_report(pdf, &vectorcraft_pdf::ImportOptions::default()).unwrap().document;
    let mut fills = vec![];
    for l in &back.layers {
        l.walk(&mut |n| {
            if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
                && let Some(b) = n.geometric_bounds()
            {
                fills.push((n.appearance.fill_paint(), b));
            }
        });
    }
    fills
}

/// A session with `family`, the SVG test font of `document` for [`SVG_CHAR`]'s glyph, and 32 pt
/// type of `SVG_CHAR` and `F` in it at (10, 50).
fn with_svg_type(family: &str, document: &str) -> Session {
    let g = source_sans_gid(SVG_CHAR).unwrap();
    let mut s = session();
    vectorcraft_text::FontDb::global().add_font(svg_font(family, &[(g, g, document)]).unwrap());
    s.execute("text.create", &json!({"x": 10, "y": 50, "text": format!("{SVG_CHAR}F"), "size": 32, "font": family})).unwrap();
    s
}

/// OpenType SVG glyphs become groups of the art their documents draw, through the SVG importer the
/// session registers.
#[test]
fn create_outlines_turns_svg_glyphs_into_groups() {
    let _fonts = crate::adding_fonts();
    let g = source_sans_gid(SVG_CHAR).unwrap();
    let doc = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg"><defs><linearGradient id="a"><stop offset="0" stop-color="#f00"/><stop offset="1" stop-color="#00f"/></linearGradient></defs><g id="glyph{g}"><path fill="url(#a)" d="M0 0h500v-700h-500z"/></g></svg>"##
    );
    let mut s = with_svg_type("Svgtest Outlines", &doc);
    let r = ids(&s.execute("type.createOutlines", &json!({})).unwrap());
    let ch = node(&s, r[0]).children().unwrap().clone();
    assert!(matches!(ch[0].kind, NodeKind::Group { .. }), "the glyph's art: {:?}", ch[0].kind_label());
    let mut gradient = false;
    ch[0].walk(&mut |n| gradient |= matches!(n.appearance.fill_paint(), vectorcraft_color::Paint::Gradient(_)));
    assert!(gradient, "with its gradient");
    // Half an em wide at 32 pt, standing 0.7 em on the baseline at y 50.
    let b = ch[0].geometric_bounds().unwrap();
    assert!((b.width() - 16.0).abs() < 1e-6 && (b.y1 - 50.0).abs() < 1e-6 && (b.height() - 22.4).abs() < 1e-6, "{b:?}");
    assert!(matches!(ch[1].kind, NodeKind::Path { .. } | NodeKind::Compound { .. }), "the `F` an outline");
}

/// The colors that fill the outlines Create Outlines makes, from the bottom up, of 32 pt type of `text` with
/// Rotate and a green fill of its own below its characters. The characters are black, and the glyph of
/// [`SVG_CHAR`] is one red path that is in no group.
fn fills_of_3d_outlines(family: &str, text: &str, underline: bool) -> Vec<[f32; 3]> {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, AppearanceItem, Effect, FillLayer};

    let g = source_sans_gid(SVG_CHAR).unwrap();
    let document = format!(r##"<svg xmlns="http://www.w3.org/2000/svg"><path id="glyph{g}" fill="#f00" d="M0 0h500v-700h-500z"/></svg>"##);
    let mut s = session();
    vectorcraft_text::FontDb::global().add_font(svg_font(family, &[(g, g, &document)]).unwrap());
    let r = s.execute("text.create", &json!({"x": 10, "y": 50, "text": text, "size": 32, "font": family})).unwrap();
    let n = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(NodeId(r["id"].as_u64().unwrap())).unwrap();
    n.appearance =
        Appearance { items: vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb8(0, 255, 0))))], ..Default::default() }.into();
    n.appearance.set_contents_at(1);
    n.appearance.effects.push(Effect { id: "threeD.rotate".into(), params: json!({}), visible: true });
    let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
    for run in &mut t.runs {
        run.style.fill = Paint::solid(Color::rgb8(0, 0, 0));
        run.style.underline = underline;
    }
    let r = ids(&s.execute("type.createOutlines", &json!({})).unwrap());
    let outlines = node(&s, r[0]);
    let outlines = outlines.children().unwrap();
    assert!(outlines.iter().all(|c| matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })), "{text}: paths only");
    outlines.iter().map(|c| c.appearance.fill_paint().color().unwrap().to_rgb().map(f32::round)).collect()
}

const GREEN: [f32; 3] = [0.0, 1.0, 0.0];
const RED: [f32; 3] = [1.0, 0.0, 0.0];
const BLACK: [f32; 3] = [0.0; 3];

/// Create Outlines of type with a 3D effect and paint of its own makes one path of the letters and keeps the
/// art of a color glyph, also when that art is a path in no group.
#[test]
fn create_outlines_of_3d_type_keeps_an_svg_glyph_that_is_one_path() {
    let _fonts = crate::adding_fonts();
    assert_eq!(fills_of_3d_outlines("Svgtest Bare", &format!("{SVG_CHAR}F"), false), [GREEN, RED]);
}

/// Type with a 3D effect whose characters are all color glyphs keeps the paths that Create Outlines makes of
/// type without one: an underline keeps the paint of its characters. A space makes no difference.
#[test]
fn create_outlines_of_3d_type_of_color_glyphs_keeps_the_paint_of_its_underline() {
    let _fonts = crate::adding_fonts();
    for text in [SVG_CHAR.to_string(), format!("{SVG_CHAR} {SVG_CHAR}")] {
        assert!(!fills_of_3d_outlines("Svgtest Lines", &text, false).contains(&BLACK), "{text}: no underline");
        let fills = fills_of_3d_outlines("Svgtest Lines", &text, true);
        assert!(fills.contains(&BLACK), "{text}: the underline in the color of the characters: {fills:?}");
        assert_eq!((fills[0], fills.contains(&RED)), (GREEN, true), "{text}: the type's own fill and the glyphs: {fills:?}");
    }
}

/// The stroke of a group around type with an SVG glyph does not go around the paths in the glyph's art, so
/// Create Outlines makes a path of it first.
#[test]
fn create_outlines_keeps_the_stroke_of_a_group_around_svg_glyphs() {
    use vectorcraft_color::{Color, Paint};

    let _fonts = crate::adding_fonts();
    let g = source_sans_gid(SVG_CHAR).unwrap();
    // Two halves, with an edge in the middle of the glyph that a stroke of the art would show.
    let doc = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg"><g id="glyph{g}"><path fill="#f00" d="M0 0h250v-700h-250z"/><path fill="#0f0" d="M250 0h250v-700h-250z"/></g></svg>"##
    );
    let mut s = with_svg_type("Svgtest Painted Group", &doc);
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    let text = node(&s, group).children().unwrap()[0].id;
    let blue = Paint::solid(Color::rgb8(0, 0, 255));
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(group).unwrap().appearance =
        vectorcraft_doc::Appearance::basic(Paint::None, blue, 3.0).into();
    s.execute("select.set", &json!({"ids": [text.0]})).unwrap();
    let picture = |s: &Session| {
        let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
        vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 100, 100, craft_geom::Affine::IDENTITY, &opts).pixels
    };
    let before = picture(&s);

    s.execute("type.createOutlines", &json!({})).unwrap();

    let group = node(&s, group);
    group.walk(&mut |n| assert!(!matches!(n.kind, NodeKind::Text(_)), "the type is outlined"));
    assert!(group.appearance.items.is_empty(), "the group's stroke is a path");
    let after = picture(&s);
    let changed = before.as_chunks::<4>().0.iter().zip(after.as_chunks::<4>().0);
    let changed = changed.filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 64)).count();
    // A stroke along the edge between the halves covers more than 60 pixels.
    assert!(changed < 30, "{changed} pixels changed");
}

/// Create Outlines of a struck-through letter in a font with `CFF2` outlines, which run against
/// `glyf` ones: the letter's own path keeps the font's direction, and the path the type object's
/// fill paints, letter and bar together, has no hole where they cross.
#[test]
fn create_outlines_of_struck_cff_type_keeps_letters_and_fills_the_crossing() {
    use craft_geom::Shape;
    use vectorcraft_color::Paint;
    use vectorcraft_text::test_fonts::{VARIABLE_LIGATURE_CARET_FAMILY, VARIED_VERTICAL_GLYPH, cff2_vertical_metrics_font};
    let _fonts = crate::adding_fonts();
    vectorcraft_text::FontDb::global().add_font(cff2_vertical_metrics_font(0, 0, false).unwrap());
    let mut s = session();
    let made = s
        .execute(
            "text.create",
            &json!({"x": 10, "y": 50, "text": VARIED_VERTICAL_GLYPH.to_string(), "size": 32, "font": VARIABLE_LIGATURE_CARET_FAMILY}),
        )
        .unwrap();
    s.execute("text.setFormat", &json!({"strikethrough": true})).unwrap();
    let id = NodeId(made["id"].as_u64().unwrap());
    s.edit("test", |d, _| {
        let red = Paint::solid(vectorcraft_color::Color::rgb8(255, 0, 0));
        d.node_mut(id).unwrap().appearance = vectorcraft_doc::Appearance::basic(red, Paint::None, 1.0).into();
        Ok(())
    })
    .unwrap();
    let r = ids(&s.execute("type.createOutlines", &json!({})).unwrap());
    // The path of the object's own fill has two contours; the letter and the bar in their
    // characters' paint have one each, in that order.
    let group = node(&s, r[0]);
    let (whole, single): (Vec<_>, Vec<_>) = group.children().unwrap().iter().map(|n| n.path_data().unwrap()).partition(|p| p.subpaths.len() == 2);
    let ([whole], [letter, bar]) = (&whole[..], &single[..]) else { panic!("one whole path, a letter and a bar: {}", single.len()) };
    let [whole, letter, bar] = [whole, letter, bar].map(|p| p.to_bezpath());
    assert!(letter.area() < 0.0, "the font's own direction: {}", letter.area());
    // The letter is wider than its advance, which the bar ends at.
    let crossing = letter.bounding_box().intersect(bar.bounding_box()).center();
    assert!(letter.winding(crossing) != 0 && bar.winding(crossing) != 0, "the bar crosses the letter");
    assert_ne!(whole.winding(crossing), 0, "no hole where they cross");
}

/// In a PDF with real text, an SVG glyph is text like any other (selectable, searchable), which
/// draws nothing itself, and its art is drawn where it sits: no outline of the font's covers it.
#[test]
fn pdf_real_text_draws_svg_glyphs_as_art_and_keeps_their_characters() {
    let _fonts = crate::adding_fonts();
    let g = source_sans_gid(SVG_CHAR).unwrap();
    let doc = format!(r##"<svg xmlns="http://www.w3.org/2000/svg"><g id="glyph{g}"><path fill="#f00" d="M0 0h500v-700h-500z"/></g></svg>"##);
    let s = with_svg_type("Svgtest Pdf", &doc);
    let d = s.doc().unwrap().doc.clone();
    let pdf = vectorcraft_pdf::export(&d, &vectorcraft_pdf::PdfOptions::uncompressed()).unwrap();
    // The glyphs each text-showing line writes (the font's codes are octal escapes), and whether
    // it is invisible. Only text objects count: the file ID in the trailer and the XMP is random
    // base64, which now and then spells `Tj` or `TJ`.
    let raw = String::from_utf8_lossy(&pdf);
    let shown: Vec<(bool, usize)> = raw
        .lines()
        .filter(|l| l.starts_with("BT ") && (l.contains("Tj") || l.contains("TJ")))
        .map(|l| (l.contains("3 Tr"), l.matches("\\0").count()))
        .collect();
    assert_eq!(shown, [(false, 2)], "both characters once, as text");
    // The glyphs as the font draws them (its Type 3 glyph procedures, `<width> 0 d0` and what
    // they paint): the SVG glyph's draws nothing, rather than the font's plain outline over the
    // art; the `F` its outline.
    let procs: Vec<&str> = raw.split("stream\n").filter(|c| c.contains(" d0")).collect();
    assert_eq!(procs.len(), 2, "{procs:?}");
    assert_eq!(procs.iter().filter(|c| !c.contains(" Do")).count(), 1, "one glyph draws nothing: {procs:?}");
    let back = vectorcraft_pdf::import_with_report(&pdf, &vectorcraft_pdf::ImportOptions::default()).unwrap().document;
    let mut red = false;
    for l in &back.layers {
        l.walk(&mut |n| red |= n.appearance.fill_paint() == vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(255, 0, 0)));
    }
    assert!(red, "the glyph's art");
}

/// An SVG glyph whose document holds no art for it keeps its outline in PDF real text too (its
/// text draws nothing, as SVG glyphs' do).
#[test]
fn pdf_real_text_draws_the_outline_of_an_svg_glyph_without_art() {
    let _fonts = crate::adding_fonts();
    let doc = r##"<svg xmlns="http://www.w3.org/2000/svg"><g id="glyph1"/></svg>"##;
    let s = with_svg_type("Svgtest Bare Pdf", doc);
    let d = s.doc().unwrap().doc.clone();
    let pdf = vectorcraft_pdf::export(&d, &vectorcraft_pdf::PdfOptions::uncompressed()).unwrap();
    // The `E`'s outline: from x 10 (its side bearing past it), 0.66 em tall, on the baseline at 50.
    let e = craft_geom::Rect::new(12.0, 32.0, 20.0, 48.0);
    assert!(fills_of(&pdf).iter().any(|(_, b)| b.intersect(e).area() > 10.0), "the glyph's outline");
}

/// In a font that may not be embedded, an SVG glyph's art is drawn once.
#[test]
fn pdf_draws_an_svg_glyphs_art_once_when_its_font_cant_be_embedded() {
    let _fonts = crate::adding_fonts();
    let g = source_sans_gid(SVG_CHAR).unwrap();
    let doc = format!(r##"<svg xmlns="http://www.w3.org/2000/svg"><g id="glyph{g}"><path fill="#f00" d="M0 0h500v-700h-500z"/></g></svg>"##);
    let mut s = session();
    vectorcraft_text::FontDb::global().add_font(not_embeddable(svg_font("Svgtest Locked", &[(g, g, &doc)]).unwrap()));
    s.execute("text.create", &json!({"x": 10, "y": 50, "text": format!("{SVG_CHAR}F"), "size": 32, "font": "Svgtest Locked"})).unwrap();
    let d = s.doc().unwrap().doc.clone();
    let pdf = vectorcraft_pdf::export(&d, &vectorcraft_pdf::PdfOptions::uncompressed()).unwrap();
    let red = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(255, 0, 0));
    assert_eq!(fills_of(&pdf).iter().filter(|(p, _)| *p == red).count(), 1);
}

/// Expand Appearance of type with an effect of its own (drawn reshaped as its outlines) keeps its
/// colour glyphs, as their art.
#[test]
fn expand_appearance_keeps_the_colour_glyphs_of_type_with_effects() {
    let _fonts = crate::adding_fonts();
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colr_family, colr_font};
    vectorcraft_text::FontDb::global().add_font(colr_font(true).unwrap());
    let mut s = session();
    let r = s.execute("text.create", &json!({"x": 10, "y": 50, "text": format!("{COLOUR_CHAR}F"), "size": 32, "font": colr_family(true)})).unwrap();
    let t = NodeId(r["id"].as_u64().unwrap());
    s.execute("effect.apply", &json!({"ids": [t.0], "effect": "distort.transform", "params": {"moveH": 5}})).unwrap();
    let r = ids(&s.execute("effect.expandAppearance", &json!({})).unwrap());
    let mut gradients = 0;
    for id in r {
        node(&s, id).walk(&mut |n| gradients += usize::from(matches!(n.appearance.fill_paint(), vectorcraft_color::Paint::Gradient(_))));
    }
    assert!(gradients > 0, "the colour glyph's gradient layers");
    vectorcraft_testkit::invariants::check_document(&s.doc().unwrap().doc).unwrap();
}

/// The canvas draws an SVG glyph as its art: its own colours, and the type's fill where it uses
/// `currentColor`.
#[test]
fn the_canvas_draws_svg_glyphs_as_their_art() {
    let _fonts = crate::adding_fonts();
    let g = source_sans_gid(SVG_CHAR).unwrap();
    // The left half of a 500 by 700 box red, the right half in the text's colour.
    let doc = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg"><g id="glyph{g}"><path fill="#f00" d="M0 0h250v-700h-250z"/><path fill="currentColor" d="M250 0h250v-700h-250z"/></g></svg>"##
    );
    let s = with_svg_type("Svgtest Canvas", &doc);
    let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let img = vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 100, 100, craft_geom::Affine::IDENTITY, &opts);
    // At 32 pt from x 10 on the baseline at y 50: 16 pt wide, 22.4 pt tall.
    assert_eq!(img.pixel(14, 40), [255, 0, 0, 255], "its own red");
    assert_eq!(img.pixel(22, 40), [0, 0, 0, 255], "the type's black fill");
}

/// Expand Appearance of type with an effect keeps its emoji as images, their pixels taken into
/// the document; the PDF of the type before expanding draws them too.
#[test]
fn expand_appearance_keeps_the_emoji_of_type_with_effects() {
    let _fonts = crate::adding_fonts();
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, COLOUR_LARGE, COLOUR_PPEM, colour_bitmap_family, colour_bitmap_font, solid_png};
    vectorcraft_text::FontDb::global().add_font(colour_bitmap_font(false).unwrap());
    let mut s = session();
    let r = s
        .execute("text.create", &json!({"x": 10, "y": 50, "text": format!("{COLOUR_CHAR}F"), "size": 32, "font": colour_bitmap_family(false)}))
        .unwrap();
    let t = NodeId(r["id"].as_u64().unwrap());
    // Turned, not only moved: type that a Transform only moves stays type in exports.
    s.execute("effect.apply", &json!({"ids": [t.0], "effect": "distort.transform", "params": {"rotate": 10}})).unwrap();
    let pdf = vectorcraft_pdf::export_with_report(&s.doc().unwrap().doc, &vectorcraft_pdf::PdfOptions::uncompressed()).unwrap();
    assert!(pdf.warnings.is_empty(), "{:?}", pdf.warnings);
    assert!(pdf.bytes.windows(14).any(|w| w == b"/Subtype/Image"), "the emoji, in the PDF");
    let r = ids(&s.execute("effect.expandAppearance", &json!({})).unwrap());
    let mut images = vec![];
    for id in r {
        node(&s, id).walk(&mut |n| {
            if let NodeKind::Image(im) = &n.kind {
                images.push((**im).clone());
            }
        });
    }
    let d = &s.doc().unwrap().doc;
    let glyph = vectorcraft_doc::ImageBlob::png(solid_png(COLOUR_PPEM.into(), COLOUR_LARGE));
    assert_eq!(images.len(), 1, "the emoji");
    assert!(images[0].pixels.is_none(), "the document holds them");
    assert_eq!(d.images[&images[0].key].bytes, glyph.bytes);
    vectorcraft_testkit::invariants::check_document(d).unwrap();
}

/// Emoji type in a warp envelope: SVG export writes each emoji's pixels once for all the warp's
/// pieces, and Object › Expand takes them into the document.
#[test]
fn an_envelope_shares_and_expands_the_emoji_of_its_type() {
    let _fonts = crate::adding_fonts();
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colour_bitmap_family, colour_bitmap_font};
    vectorcraft_text::FontDb::global().add_font(colour_bitmap_font(false).unwrap());
    let mut s = session();
    let r = s
        .execute("text.create", &json!({"x": 10, "y": 50, "text": COLOUR_CHAR.to_string(), "size": 32, "font": colour_bitmap_family(false)}))
        .unwrap();
    s.execute("select.set", &json!({"ids": [r["id"]]})).unwrap();
    let e = NodeId(s.execute("object.envelope.makeWithWarp", &json!({"style": "arch", "bend": 50})).unwrap()["id"].as_u64().unwrap());
    let svg = vectorcraft_svg::export_full(&s.doc().unwrap().doc, &Default::default(), None).svg;
    assert_eq!(svg.matches("data:image/png").count(), 1, "one copy of the pixels");
    s.execute("object.envelope.expand", &json!({})).unwrap();
    let mut images = vec![];
    node(&s, e).walk(&mut |n| {
        if let NodeKind::Image(im) = &n.kind {
            images.push((**im).clone());
        }
    });
    let d = &s.doc().unwrap().doc;
    assert!(images.len() > 1, "the warp's pieces");
    assert!(images.iter().all(|im| im.pixels.is_none() && d.images.contains_key(&im.key)), "the document holds them");
    vectorcraft_testkit::invariants::check_document(d).unwrap();
}

/// An image in an SVG glyph's document draws on the canvas, and Create Outlines takes its pixels
/// into the document.
#[test]
fn svg_glyph_images_draw_and_outline() {
    let g = source_sans_gid(SVG_CHAR).unwrap();
    let png = vectorcraft_text::test_fonts::solid_png(4, [0, 0, 255, 255]);
    let doc = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"><image id="glyph{g}" y="-700" width="500" height="700" xlink:href="data:image/png;base64,{}"/></svg>"##,
        vectorcraft_svg::base64_encode(&png)
    );
    let mut s = with_svg_type("Svgtest Images", &doc);
    let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let img = vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 100, 100, craft_geom::Affine::IDENTITY, &opts);
    // At 32 pt from x 10 on the baseline at y 50: 16 pt wide, 22.4 pt tall.
    assert_eq!(img.pixel(18, 40), [0, 0, 255, 255], "the glyph's image");
    let r = ids(&s.execute("type.createOutlines", &json!({})).unwrap());
    let mut images = vec![];
    node(&s, r[0]).walk(&mut |n| {
        if let NodeKind::Image(im) = &n.kind {
            images.push((**im).clone());
        }
    });
    let d = &s.doc().unwrap().doc;
    assert_eq!(images.len(), 1);
    assert!(images[0].pixels.is_none() && d.images[&images[0].key].bytes.as_slice() == png.as_slice(), "the document holds its pixels");
    vectorcraft_testkit::invariants::check_document(d).unwrap();
}
