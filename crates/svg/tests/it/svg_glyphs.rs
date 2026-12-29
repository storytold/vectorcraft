//! OpenType SVG glyphs: `glyph_art` makes a glyph's art of its SVG document, as the importer opens
//! SVG files, in font units.

use proptest::prelude::*;
use vectorcraft_doc::color::{Color, Paint};
use vectorcraft_doc::{Node, NodeKind};
use vectorcraft_svg::glyph_art;

const BLUE: Color = Color::Rgb { r: 0.0, g: 0.0, b: 1.0 };

/// [`glyph_art`] in a font of 1000 units per em, in black text.
fn art(doc: &str, gid: u32) -> Option<Node> {
    glyph_art(doc.as_bytes(), gid, 1000.0, Color::BLACK, None).map(|(n, _)| n)
}

fn fills(n: &Node) -> Vec<Paint> {
    let mut out = vec![];
    n.walk(&mut |c| out.push(c.appearance.fill_paint()));
    out
}

#[test]
fn the_glyphs_element_is_its_art_in_font_units() {
    let doc = r##"<svg xmlns="http://www.w3.org/2000/svg">
      <defs><linearGradient id="g"><stop offset="0" stop-color="#f00"/><stop offset="1" stop-color="#00f"/></linearGradient></defs>
      <g id="glyph3"><path fill="#0f0" d="M0 0h10v-10z"/></g>
      <g id="glyph7"><path fill="url(#g)" d="M100 0h500v-700h-500z"/></g>
    </svg>"##;
    let art7 = art(doc, 7).unwrap();
    let b = art7.geometric_bounds().unwrap();
    assert!((b.x0 - 100.0).abs() < 1e-6 && (b.x1 - 600.0).abs() < 1e-6 && (b.y0 + 700.0).abs() < 1e-6 && b.y1.abs() < 1e-6, "{b:?}");
    let fills = fills(&art7);
    assert!(fills.iter().any(|p| matches!(p, Paint::Gradient(_))), "its gradient: {fills:?}");
    assert!(!fills.contains(&Paint::solid(Color::rgb8(0, 255, 0))), "not the other glyph's art");
    assert!(art(doc, 5).is_none(), "no element, no art");
}

#[test]
fn a_glyph_that_is_its_whole_document_is_its_art() {
    let doc = r##"<svg xmlns="http://www.w3.org/2000/svg" id="glyph9"><path fill="#f00" d="M0 0h500v-500z"/></svg>"##;
    assert_eq!(fills(&art(doc, 9).unwrap()).iter().filter(|p| **p == Paint::solid(Color::rgb8(255, 0, 0))).count(), 1);
}

#[test]
fn current_color_and_context_colours_are_the_texts() {
    let doc = r##"<svg xmlns="http://www.w3.org/2000/svg"><g id="glyph1">
      <path fill="currentColor" d="M0 0h500v-500z"/>
      <path fill="context-fill" stroke="context-stroke" stroke-width="10" d="M0 0h500v-500z"/>
    </g></svg>"##;
    let (art, coloured) = glyph_art(doc.as_bytes(), 1, 1000.0, BLUE, Some(Color::rgb8(255, 0, 0))).unwrap();
    assert!(coloured);
    let mut seen = vec![];
    art.walk(&mut |c| seen.push((c.appearance.fill_paint(), c.appearance.stroke_paint())));
    assert!(seen.contains(&(Paint::solid(BLUE), Paint::None)), "currentColor: {seen:?}");
    assert!(seen.contains(&(Paint::solid(BLUE), Paint::solid(Color::rgb8(255, 0, 0)))), "context-fill and -stroke: {seen:?}");
    let (art, _) = glyph_art(doc.as_bytes(), 1, 1000.0, BLUE, None).unwrap();
    let mut strokes = vec![];
    art.walk(&mut |c| strokes.push(c.appearance.stroke_paint()));
    assert_eq!(strokes.len(), seen.len(), "the same art without the text's stroke: {strokes:?}");
    assert!(strokes.iter().all(|p| *p == Paint::None), "no stroke without the text's: {strokes:?}");
    let plain = r##"<svg xmlns="http://www.w3.org/2000/svg"><g id="glyph1"><path fill="#f00" d="M0 0h5v-5z"/></g></svg>"##;
    assert!(!glyph_art(plain.as_bytes(), 1, 1000.0, BLUE, None).unwrap().1, "a document in its own colours");
    for keyword in ["CURRENTCOLOR", "Context-Fill"] {
        // Only a value is the keyword, not an attribute's name.
        let doc = plain.replace(
            "fill=\"#f00\"",
            &format!(r#"data-CONTEXT-FILL="x" Context-Fill = "y" xmlns:CONTEXT-FILL="urn:x" CONTEXT-FILL:a="z" fill="{keyword}""#),
        );
        let (art, coloured) = glyph_art(doc.as_bytes(), 1, 1000.0, BLUE, None).unwrap();
        assert!(coloured && fills(&art).contains(&Paint::solid(BLUE)), "{keyword}: {:?}", fills(&art));
    }
    // Nor is an element's name.
    for element in [
        "<CONTEXT-FILL/>",
        "<context-fill></context-fill>",
        r#"<m:CONTEXT-FILL xmlns:m="urn:m"/>"#,
        r#"<m:context-stroke xmlns:m="urn:m"></m:context-stroke>"#,
        r#"<m.context-fill.x/>"#,
    ] {
        let doc = plain.replace("fill=\"#f00\"", "style=\"fill:context-fill\"").replace("</g>", &format!("{element}</g>"));
        let art = glyph_art(doc.as_bytes(), 1, 1000.0, BLUE, None).map(|(art, _)| fills(&art));
        assert!(art.as_ref().is_some_and(|f| f.contains(&Paint::solid(BLUE))), "{element}: {art:?}");
    }
    // Nor is a class or an id, which a style sheet selects.
    for name in ["context-fill", "Context-Fill"] {
        for (selector, attribute) in [
            (format!(".{name}"), "class"),
            (format!("#{name}"), "id"),
            (format!("[class='{name}']"), "class"),
            (format!("[stroke=\"{name}\"]"), "stroke"),
        ] {
            let doc = plain
                .replace("fill=\"#f00\"", &format!(r#"{attribute}="{name}""#))
                .replace("<g id", &format!("<style>{selector}{{fill:{name}}}</style><g id"));
            let art = glyph_art(doc.as_bytes(), 1, 1000.0, BLUE, None).map(|(art, _)| fills(&art));
            assert!(art.as_ref().is_some_and(|f| f.contains(&Paint::solid(BLUE))), "{doc}: {art:?}");
        }
    }
    // A selector's value changes only with the attribute it selects, wherever the keyword is in it.
    for (attribute, value) in
        [("class", "x CONTEXT-FILL"), ("class", "x context-stroke y"), ("data-k", "fill: context-fill"), ("style", "stroke:context-stroke")]
    {
        let sheet = format!("<style>/* [it's] */[{attribute}=\"{value}\"]{{fill:#0f0}}.b{{fill:context-fill}}</style>");
        let doc = plain.replace("fill=\"#f00\"", &format!(r#"{attribute}="{value}""#)).replace("<g id", &format!("{sheet}<g id"));
        let doc = doc.replace("</g>", r#"<path class="b" d="M0 0h5v-5z"/></g>"#);
        let art = glyph_art(doc.as_bytes(), 1, 1000.0, BLUE, None).map(|(art, _)| fills(&art)).unwrap();
        assert!(art.contains(&Paint::solid(Color::rgb8(0, 255, 0))), "{doc}: {art:?}");
        assert!(art.contains(&Paint::solid(BLUE)), "a value after the selector: {doc}: {art:?}");
    }
    // Written with character references.
    for keyword in ["current&#67;olor", "context&#45;fill"] {
        for (fill, sheet) in [(format!(r#"fill="{keyword}""#), String::new()), (String::new(), format!("<style>path{{fill:{keyword}}}</style>"))] {
            let doc = plain.replace("fill=\"#f00\"", &fill).replace("<g id", &format!("{sheet}<g id"));
            let (art, coloured) = glyph_art(doc.as_bytes(), 1, 1000.0, BLUE, None).unwrap();
            assert!(coloured && fills(&art).contains(&Paint::solid(BLUE)), "{doc}: {coloured} {:?}", fills(&art));
        }
    }
    // An entity's text and an attribute with a prefix are values too.
    for (fill, sheet) in [("class=\"a\"", "<style>.a{fill:&c;}</style>"), ("fill=\"&c;\"", ""), ("s:fill=\"context-fill\"", "")] {
        let doc = plain.replace("fill=\"#f00\"", fill).replace("<g id", &format!("{sheet}<g id"));
        let doc = doc.replace("<svg ", r#"<!DOCTYPE svg [<!ENTITY c "context-fill">]><svg xmlns:s="http://www.w3.org/2000/svg" "#);
        let art = glyph_art(doc.as_bytes(), 1, 1000.0, BLUE, None).map(|(art, _)| fills(&art));
        assert!(art.as_ref().is_some_and(|f| f.contains(&Paint::solid(BLUE))), "{doc}: {art:?}");
    }
}

#[test]
fn a_view_box_is_the_em_square() {
    // The view box 2000 units wide is the em: in a font of 1000 units per em, art at 500 is at 250,
    // in one of 2048 at 512; a size on the root counts for nothing.
    let doc = r##"<svg xmlns="http://www.w3.org/2000/svg" width="10pt" height="10pt" viewBox="0 0 2000 2000">
      <g id="glyph2"><path fill="#000" d="M500 500h500v500h-500z"/></g></svg>"##;
    for (upem, x) in [(1000.0, 250.0), (2048.0, 512.0)] {
        let b = glyph_art(doc.as_bytes(), 2, upem, Color::BLACK, None).unwrap().0.geometric_bounds().unwrap();
        assert!((b.x0 - x).abs() < 1e-6 && (b.width() - x).abs() < 1e-6, "{upem}: {b:?}");
    }
}

/// Text (which would lay type out inside type), embedded content and scripts are left out of a
/// glyph, as the OpenType `SVG ` table asks.
#[test]
fn text_and_scripts_are_left_out() {
    let doc = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"><g id="glyph1">
      <path fill="#f00" d="M0 0h500v-500z"/>
      <text font-family="Svgtest Glyphs" font-size="500">E<tspan>F</tspan></text>
      <script>alert(1)</script>
    </g></svg>"##;
    let art = art(doc, 1).unwrap();
    let mut kinds = vec![];
    art.walk(&mut |n| kinds.push(n.kind_label()));
    assert!(art.children().is_some_and(|c| !c.is_empty()), "the path stays");
    let mut other = false;
    art.walk(&mut |n| other |= matches!(n.kind, NodeKind::Text(_)));
    assert!(!other, "{kinds:?}");
}

#[test]
fn gzipped_documents_are_read_and_malformed_ones_are_no_art() {
    let doc = r##"<svg xmlns="http://www.w3.org/2000/svg"><g id="glyph4"><path fill="#000" d="M0 0h10v-10z"/></g></svg>"##;
    assert!(glyph_art(&vectorcraft_svg::compress(doc), 4, 1000.0, Color::BLACK, None).is_some(), "gzipped");
    assert!(art("not xml <", 4).is_none());
    // A document that unpacks past the glyph cap (a bomb).
    let huge = format!("<svg xmlns=\"http://www.w3.org/2000/svg\"><g id=\"glyph4\"><!--{}--></g></svg>", "x".repeat(4 << 20));
    assert!(glyph_art(&vectorcraft_svg::compress(&huge), 4, 1000.0, Color::BLACK, None).is_none());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// A font's glyph documents are untrusted: whatever they hold, reading one doesn't panic.
    // test-lint: allow no-assertion a fuzz test: any document may hold a glyph or not; it only must not panic
    #[test]
    fn any_document_reads_without_panicking(body in "[<>/=\"a-z0-9 #:.()-]{0,200}", bytes in proptest::collection::vec(any::<u8>(), 0..200)) {
        let doc = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 1 1\"><g id=\"glyph1\">{body}</g></svg>");
        let _ = glyph_art(doc.as_bytes(), 1, 1000.0, Color::BLACK, Some(BLUE));
        let _ = glyph_art(&bytes, 1, 0.0, Color::BLACK, None);
    }
}

/// A left-out element inside another glyph's element goes with it, and the glyph asked for, nested
/// in a group that holds other glyphs' art, is still found.
#[test]
fn cuts_inside_cuts_and_nested_glyphs_read() {
    let doc = r##"<svg xmlns="http://www.w3.org/2000/svg">
      <g id="glyph1"><path fill="#0f0" d="M0 0h5v-5z"/><text>A</text></g>
      <g><g id="glyph2"><path fill="#f00" d="M0 0h500v-500z"/><script>x</script></g></g>
    </svg>"##;
    assert!(fills(&art(doc, 2).unwrap()).contains(&Paint::solid(Color::rgb8(255, 0, 0))));
    assert!(art(doc, 1).is_some_and(|a| fills(&a).contains(&Paint::solid(Color::rgb8(0, 255, 0)))));
}

/// A font's glyph is art, never a script: event attributes on its shapes are left out, so no
/// export carries them on.
#[test]
fn event_attributes_are_left_out() {
    let doc = r##"<svg xmlns="http://www.w3.org/2000/svg" onload="a()"><g id="glyph1" onclick="b()">
      <path id="p" fill="#f00" onmouseover="c()" d="M0 0h500v-500z"/></g></svg>"##;
    let art = art(doc, 1).unwrap();
    let mut events = vec![];
    art.walk(&mut |n| events.extend(n.extras().attrs.as_ref().map(|a| a.events.clone()).unwrap_or_default()));
    assert!(events.is_empty(), "{events:?}");
}

/// A size on the root without a `viewBox` sets up the em square as a `viewBox` would.
#[test]
fn a_root_size_is_the_em_square_without_a_view_box() {
    let doc = r##"<svg xmlns="http://www.w3.org/2000/svg" width="2000" height="2000">
      <g id="glyph2"><path fill="#000" d="M500 500h500v500h-500z"/></g></svg>"##;
    let b = art(doc, 2).unwrap().geometric_bounds().unwrap();
    assert!((b.x0 - 250.0).abs() < 1e-6 && (b.width() - 250.0).abs() < 1e-6, "{b:?}");
}

/// A `viewBox` that isn't square fits the em square by its larger side, centred along the other.
#[test]
fn a_view_box_that_isnt_square_is_centred_in_the_em_square() {
    // 2000 wide, 1000 high: half a unit per unit, the box 500 high centred in the em's 1000.
    let doc = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 2000 1000">
      <g id="glyph2"><path fill="#000" d="M0 0h2000v1000h-2000z"/></g></svg>"##;
    let b = art(doc, 2).unwrap().geometric_bounds().unwrap();
    assert!(b.x0.abs() < 1e-6 && (b.y0 - 250.0).abs() < 1e-6 && (b.height() - 500.0).abs() < 1e-6, "{b:?}");
}

/// A glyph element inside others is drawn on its own, as if used: what its parents apply doesn't
/// reach it, and what it refers to still does.
#[test]
fn a_nested_glyph_is_drawn_on_its_own() {
    let doc = r##"<svg xmlns="http://www.w3.org/2000/svg">
      <defs><linearGradient id="g"><stop offset="0" stop-color="#f00"/><stop offset="1" stop-color="#00f"/></linearGradient></defs>
      <g transform="translate(1000 0)" opacity="0.5"><g id="glyph3"><path fill="url(#g)" d="M0 0h500v-500z"/></g></g>
    </svg>"##;
    let art = art(doc, 3).unwrap();
    let b = art.geometric_bounds().unwrap();
    assert!(b.x0.abs() < 1e-6 && (b.x1 - 500.0).abs() < 1e-6, "not moved by its parent: {b:?}");
    let mut opacities = vec![];
    art.walk(&mut |n| opacities.push(n.opacity));
    assert!(opacities.iter().all(|o| *o == 1.0), "not faded by its parent: {opacities:?}");
    assert!(fills(&art).iter().any(|p| matches!(p, Paint::Gradient(_))), "its gradient");
}

/// A namespace the glyph's parents declare still binds it when it is drawn on its own.
#[test]
fn a_nested_glyph_keeps_the_namespaces_its_parents_declare() {
    let doc = r##"<svg xmlns="http://www.w3.org/2000/svg">
      <g xmlns:l="http://www.w3.org/1999/xlink"><defs><path id="a" d="M0 0h500v-500z"/></defs>
        <g id="glyph3"><use fill="#f00" l:href="#a"/></g></g>
    </svg>"##;
    assert!(art(doc, 3).is_some_and(|a| fills(&a).contains(&Paint::solid(Color::rgb8(255, 0, 0)))));
}

/// An image in a glyph's document is in its art, holding its pixels (the art has no document to
/// keep them in), named by their content; one whose pixels don't read is left out.
#[test]
fn images_are_in_the_art_with_their_pixels() {
    let png = vectorcraft_text::test_fonts::solid_png(4, [0, 0, 255, 255]);
    let doc = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"><g id="glyph1">
      <image x="0" y="-500" width="500" height="500" xlink:href="data:image/png;base64,{}"/>
      <image width="10" height="10" xlink:href="missing.png"/>
    </g></svg>"##,
        vectorcraft_svg::base64_encode(&png)
    );
    let art = art(&doc, 1).unwrap();
    let mut images = vec![];
    art.walk(&mut |n| {
        if let NodeKind::Image(im) = &n.kind {
            images.push((**im).clone());
        }
    });
    assert_eq!(images.len(), 1, "the one that reads");
    let pixels = images[0].pixels.as_ref().expect("its own pixels");
    assert_eq!(pixels.bytes.as_slice(), png.as_slice());
    assert_eq!(images[0].key, pixels.content_key());
    let b = art.geometric_bounds().unwrap();
    assert!(b.x0.abs() < 1e-6 && (b.width() - 500.0).abs() < 1e-6 && (b.y0 + 500.0).abs() < 1e-6, "in font units: {b:?}");
}

/// An image whose data is an SVG document, or a data URL not typed as a raster, is left out, as
/// the `SVG ` table asks: a glyph draws no documents inside it.
#[test]
fn svg_images_are_left_out() {
    let inner = r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="#f00"/></svg>"##;
    let doc = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"><g id="glyph1">
      <path fill="#00f" d="M0 0h500v-500z"/>
      <image width="500" height="500" xlink:href="data:image/svg+xml;base64,{}"/>
      <image width="500" height="500" href=" DATA:image/SVG+xml;utf8,{}"/>
      <image width="500" height="500" href="data:text/plain;base64,{}"/>
      <image width="500" height="500" href="data:;base64,{}"/>
    </g></svg>"##,
        vectorcraft_svg::base64_encode(inner.as_bytes()),
        vectorcraft_svg::xml_escape(&inner.replace('#', "%23")),
        vectorcraft_svg::base64_encode(inner.as_bytes()),
        vectorcraft_svg::base64_encode(inner.as_bytes())
    );
    let fills = fills(&art(&doc, 1).unwrap());
    assert!(fills.contains(&Paint::solid(Color::rgb8(0, 0, 255))), "the glyph's own art");
    assert!(!fills.contains(&Paint::solid(Color::rgb8(255, 0, 0))), "not the images' documents: {fills:?}");
}

/// Of `href` and `xlink:href`, the plain one counts, as the importer reads them (SVG 2): an image
/// whose `href` is a PNG stays, whatever its `xlink:href`; one whose `href` is a document goes.
#[test]
fn an_images_plain_href_decides_whether_it_is_an_svg_image() {
    let png = vectorcraft_svg::base64_encode(&vectorcraft_text::test_fonts::solid_png(4, [0, 0, 255, 255]));
    let svg = vectorcraft_svg::base64_encode(
        br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="#f00"/></svg>"##,
    );
    let data = |kind: &str| format!("data:image/{kind};base64,{}", if kind == "png" { &png } else { &svg });
    let image = |href: &str, xlink: &str| format!(r##"<image width="500" height="500" href="{}" xlink:href="{}"/>"##, data(href), data(xlink));
    // The same, `xlink:href` written first.
    let xlink_first = |href: &str, xlink: &str| format!(r##"<image width="500" height="500" xlink:href="{}" href="{}"/>"##, data(xlink), data(href));
    let images = |inner: String| {
        let doc = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"><g id="glyph1"><path d="M0 0h1v-1z"/>{inner}</g></svg>"##
        );
        let mut n = 0;
        art(&doc, 1).unwrap().walk(&mut |c| n += usize::from(matches!(c.kind, NodeKind::Image(_))));
        n
    };
    assert_eq!(images(image("png", "svg+xml")), 1, "the PNG stays");
    assert_eq!(images(image("svg+xml", "png")), 0, "the document goes");
    assert_eq!(images(xlink_first("png", "svg+xml")), 1, "the PNG stays, its link written last");
    assert_eq!(images(xlink_first("svg+xml", "png")), 0, "the document goes, its link written last");
}

/// A glyph draws what it refers to wherever its document defines it: here a sheet's `url()` to a
/// gradient inside another glyph's element, which takes its stops from one in `defs`. The other
/// glyph's own art is not drawn.
#[test]
fn a_glyph_draws_what_it_refers_to_from_anywhere_in_its_document() {
    let doc = r##"<svg xmlns="http://www.w3.org/2000/svg"><style>.p { fill: url(#g) }</style>
      <defs><linearGradient id="stops"><stop offset="0" stop-color="#f00"/><stop offset="1" stop-color="#00f"/></linearGradient></defs>
      <g id="glyph2"><linearGradient id="g" href="#stops"/><path fill="#0f0" d="M0 0h10v-10z"/></g>
      <g id="glyph5"><path class="p" d="M0 0h500v-500z"/></g>
    </svg>"##;
    let fills = fills(&art(doc, 5).unwrap());
    let stops = fills.iter().find_map(|p| match p {
        Paint::Gradient(g) => Some(g.gradient.stops.iter().map(|s| s.color).collect::<Vec<_>>()),
        _ => None,
    });
    assert_eq!(stops, Some(vec![Color::rgb8(255, 0, 0), Color::rgb8(0, 0, 255)]), "{fills:?}");
    assert!(!fills.contains(&Paint::solid(Color::rgb8(0, 255, 0))), "not the other glyph's art: {fills:?}");
}

/// A glyph in colors of its own doesn't use the text's because another glyph of its document does.
#[test]
fn another_glyphs_current_color_does_not_color_a_glyph() {
    let doc = r##"<svg xmlns="http://www.w3.org/2000/svg">
      <g id="glyph1"><path fill="#f00" d="M0 0h500v-500z"/></g>
      <g id="glyph2"><path fill="currentColor" d="M0 0h500v-500z"/></g>
    </svg>"##;
    assert!(!glyph_art(doc.as_bytes(), 1, 1000.0, BLUE, None).unwrap().1);
    assert!(glyph_art(doc.as_bytes(), 2, 1000.0, BLUE, None).unwrap().1);
}

/// A glyph's `<a>` draws its art but keeps no link: outlined text must not export a
/// `javascript:` link from a font.
#[test]
fn links_in_a_glyph_are_left_out() {
    let doc = r##"<svg xmlns="http://www.w3.org/2000/svg"><g id="glyph1"><a href="javascript:alert(1)"><path fill="#00f" d="M0 0h500v-500z"/></a></g></svg>"##;
    let art = art(doc, 1).unwrap();
    assert!(fills(&art).contains(&Paint::solid(Color::rgb8(0, 0, 255))));
    let mut urls = vec![];
    art.walk(&mut |n| urls.extend(n.url().map(str::to_string)));
    assert!(urls.is_empty(), "{urls:?}");
}
