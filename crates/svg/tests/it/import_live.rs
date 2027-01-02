//! SVG import keeps what the canvas edits live: `<pattern>` becomes a pattern swatch, `<symbol>`
//! with `<use>` a symbol and its instances, blurs and drop-shadow chains live effects; and
//! export → import keeps them.

use craft_svg::tree::draw::resvg;
use std::sync::Arc;

use craft_geom::{Point, Rect, shapes};
use serde_json::json;
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{Appearance, Document, Effect, Node, NodeKind, Shared};
use vectorcraft_effects::RasterFx;
use vectorcraft_svg::{ExportOptions, export, import, import_with_report};
use vectorcraft_testkit::raster::{Image, assert_similar, render_artboard, render_region};

fn svg(body: &str) -> String {
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="200" height="120">{body}</svg>"#)
}

fn open(body: &str) -> (Document, Vec<String>) {
    import_with_report(&svg(body)).unwrap()
}

#[test]
fn decoded_id_selectors_do_not_recolor_bare_ellipses() {
    for selector in ["circle&#91;id]", "ellipse&#x5b;id]", "circle[id]", "ellipse[id]", "circle[ id ]", r"ellipse[\69 d]"] {
        let source = svg(&format!(
            "<style>{selector} {{ fill: red }}</style><circle cx=\"40\" cy=\"50\" r=\"20\"/><ellipse cx=\"100\" cy=\"50\" rx=\"20\" ry=\"10\"/><circle id=\"c\" cx=\"40\" cy=\"100\" r=\"8\"/><ellipse id=\"e\" cx=\"100\" cy=\"100\" rx=\"12\" ry=\"8\"/>"
        ));
        let doc = import(&source).unwrap();
        let actual = render_artboard(&doc);
        let expected = resvg_render(&source, 200, 120);
        assert_eq!((actual.width, actual.height), (expected.width, expected.height));
        for (x, y) in [(40, 50), (100, 50), (40, 100), (100, 100)] {
            let at = 4 * (y * actual.width + x) as usize;
            assert_eq!(&actual.rgba[at..at + 4], &expected.rgba[at..at + 4], "{selector}: ({x}, {y})");
        }
    }
}

#[test]
fn metadata_ids_preserve_attribute_selector_colors_and_metadata() {
    for attrs in [r#"data-foo="kept""#, r#"xmlns:meta="https://example.org/metadata" meta:key="kept""#, r#"onclick="kept""#] {
        let source = svg(&format!(
            r#"<style>circle[id], ellipse[id] {{ fill:red }}</style><circle {attrs} cx="40" cy="50" r="20"/><ellipse {attrs} cx="100" cy="50" rx="20" ry="10"/>"#
        ));
        let doc = import(&source).unwrap();
        let actual = render_artboard(&doc);
        let expected = resvg_render(&source, 200, 120);
        for (x, y) in [(40, 50), (100, 50)] {
            let at = 4 * (y * actual.width + x) as usize;
            assert_eq!(&actual.rgba[at..at + 4], &expected.rgba[at..at + 4], "{attrs}: ({x}, {y})");
        }
        let has_metadata = |doc: &Document| {
            art(doc)
                .into_iter()
                .filter(|n| {
                    n.extras().attrs.as_deref().is_some_and(|a| {
                        a.data.iter().any(|(k, v)| k == "foo" && v == "kept")
                            || a.foreign.iter().any(|a| a.ns == "https://example.org/metadata" && a.name == "key" && a.value == "kept")
                            || a.events.iter().any(|(k, v)| k == "onclick" && v == "kept")
                    })
                })
                .count()
        };
        assert_eq!(has_metadata(&doc), 2, "{attrs}");
        let back = import(&export(&doc, &ExportOptions::default())).unwrap();
        assert_eq!(has_metadata(&back), 2, "round trip: {attrs}");
    }
}

/// The attribute selectors of a style sheet match the lengths that the file has in a symbol with a `viewBox`,
/// and not those that import writes there.
#[test]
fn symbol_sizes_preserve_attribute_selector_matches() {
    for (rule, content, expected) in [
        ("svg[width] > rect", r##"<svg><rect width="20" height="20" fill="#00f"/></svg>"##, [0, 0, 255, 255]),
        (r#"rect[width="50%"]"#, r##"<rect width="50%" height="20" fill="#00f"/>"##, [255, 0, 0, 255]),
    ] {
        let body = format!(
            r##"<style>{rule} {{ fill:#f00 }}</style><symbol id="s" viewBox="0 0 100 100">{content}</symbol>
            <use id="instance" href="#s" width="100" height="100"/>"##
        );
        let (doc, _) = open(&body);
        let actual = render_artboard(&doc);
        let at = 4 * (10 * actual.width + 10) as usize;
        assert_eq!(&actual.rgba[at..at + 4], &expected, "{rule}");
    }
}

#[test]
fn metadata_id_styles_keep_the_original_cascade_and_structure() {
    for body in [
        r#"<style>circle[id] {fill:red} .dot {fill:blue} circle {fill:green}</style><circle class="dot" data-foo="kept" cx="40" cy="50" r="20"/>"#,
        r#"<style>circle[id] {fill:red} circle {fill:blue}</style><style>circle {fill:green}</style><circle data-foo="kept" cx="40" cy="50" r="20"/>"#,
        r#"<style>circle[id] {fill:red} circle {fill:blue!important}</style><circle style="fill:green" data-foo="kept" cx="40" cy="50" r="20"/>"#,
        r#"<style>circle[id] {fill:red} circle {fill:blue!important}</style><circle style="fill:green!important" data-foo="kept" cx="40" cy="50" r="20"/>"#,
        r#"<style>circle[id] {fill:red} g {fill:blue} circle + ellipse {fill:green}</style><g><circle data-foo="kept" cx="40" cy="50" r="20"/><ellipse cx="100" cy="50" rx="20" ry="10"/></g>"#,
        r#"<style>circle[id] {fill:red} circle:first-child {fill:blue}</style><g><circle data-foo="kept" cx="40" cy="50" r="20"/><circle cx="100" cy="50" r="20"/></g>"#,
        r#"<style>circle[id] {fill:red} #existing {fill:blue}</style><circle id="existing" data-foo="kept" cx="40" cy="50" r="20"/>"#,
    ] {
        let source = svg(body);
        let actual = render_artboard(&import(&source).unwrap());
        let expected = resvg_render(&source, 200, 120);
        for (x, y) in [(40, 50), (100, 50)] {
            let at = 4 * (y * actual.width + x) as usize;
            assert_eq!(&actual.rgba[at..at + 4], &expected.rgba[at..at + 4], "{body}: ({x}, {y})");
        }
    }
}

/// All non-layer nodes in paint order.
fn art(d: &Document) -> Vec<&Node> {
    let mut v = Vec::new();
    d.walk(|n| {
        if !n.is_layer() {
            v.push(n)
        }
    });
    v
}

/// The SVG rendered by resvg on white at 1 px/pt.
fn resvg_render(svg: &str, w: u32, h: u32) -> Image {
    resvg_render_at(svg, w, h, 1.0)
}

/// The SVG rendered by resvg on white at `scale` px/pt.
fn resvg_render_at(svg: &str, w: u32, h: u32, scale: f32) -> Image {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).expect("parse");
    let mut pm = resvg::tiny_skia::Pixmap::new(w, h).unwrap();
    pm.fill(resvg::tiny_skia::Color::WHITE);
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(scale, scale), &mut pm.as_mut());
    Image { width: w, height: h, rgba: pm.data().to_vec() }
}

/// The effects of the only object.
fn effects(d: &Document) -> Vec<Effect> {
    // Not the clip group a filter's region may put it in (SVG 1.1 §15.5), nor its clipping path.
    let a: Vec<&Node> =
        art(d).into_iter().filter(|n| !matches!(n.kind, NodeKind::Group { clip: true, .. } | NodeKind::Path { clipping: true, .. })).collect();
    assert_eq!(a.len(), 1, "{a:?}");
    a[0].appearance.effects.clone()
}

#[test]
fn a_checker_pattern_becomes_a_pattern_swatch() {
    let (d, w) = open(
        r##"<defs><pattern id="Checker" width="20" height="20" patternUnits="userSpaceOnUse">
          <rect width="10" height="10" fill="#000"/><rect x="10" y="10" width="10" height="10" fill="#000"/>
        </pattern></defs>
        <rect width="200" height="120" fill="url(#Checker)"/>"##,
    );
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(d.patterns.len(), 1);
    let p = &d.patterns[0];
    assert_eq!((p.name.as_str(), p.tile), ("Checker", Rect::new(0.0, 0.0, 20.0, 20.0)));
    assert!(matches!(art(&d)[0].appearance.fill_paint(), Paint::Pattern { pattern, .. } if pattern == "Checker"));
    assert_similar(
        &render_artboard(&d),
        &resvg_render(
            &svg(
                r##"<defs><pattern id="Checker" width="20" height="20" patternUnits="userSpaceOnUse"><rect width="10" height="10" fill="#000"/><rect x="10" y="10" width="10" height="10" fill="#000"/></pattern></defs><rect width="200" height="120" fill="url(#Checker)"/>"##,
            ),
            200,
            120,
        ),
        24.0,
        0.01,
    );
}

const SYMBOL: &str = r##"<defs><symbol id="Star" data-name="Gold Star"><path d="M0 0H20V20H0Z" fill="#e0a000"/><circle cx="10" cy="10" r="4" fill="#fff"/></symbol></defs>"##;

#[test]
fn two_uses_give_one_symbol_and_two_instances() {
    let body = format!(r##"{SYMBOL}<use href="#Star" x="20" y="30"/><use xlink:href="#Star" transform="translate(100 50) rotate(30)"/>"##);
    let (d, w) = open(&body);
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(d.symbols.len(), 1);
    assert_eq!(d.symbols[0].name, "Gold Star");
    assert!(matches!(&d.symbols[0].art.kind, NodeKind::Group { children, .. } if children.len() == 2));
    let instances: Vec<_> = art(&d)
        .into_iter()
        .filter_map(|n| match &n.kind {
            NodeKind::SymbolInstance { symbol, xf } => Some((symbol.clone(), *xf)),
            _ => None,
        })
        .collect();
    assert_eq!(instances.len(), 2, "{:?}", art(&d));
    assert!(instances.iter().all(|(s, _)| s == "Gold Star"));
    assert!((instances[0].1 * Point::ORIGIN).distance(Point::new(20.0, 30.0)) < 1e-9);
    assert!((instances[1].1 * Point::ORIGIN).distance(Point::new(100.0, 50.0)) < 1e-9);
    assert_similar(&render_artboard(&d), &resvg_render(&svg(&body), 200, 120), 24.0, 0.003);
}

#[test]
fn an_instance_is_measured_by_its_symbols_art() {
    let (d, _) = open(&format!(r##"{SYMBOL}<use href="#Star" x="20" y="30"/>"##));
    let id = art(&d)[0].id;
    // The art, (0, 0) to (20, 20), drawn from (20, 30): not the 20 × 20 square around the origin,
    // which the same transform places from (10, 20) to (30, 40).
    assert_eq!(d.bounds_of(&[id], false), Some(Rect::new(20.0, 30.0, 40.0, 50.0)));
    assert_eq!(d.bounds_of(&[id], true), Some(Rect::new(20.0, 30.0, 40.0, 50.0)));
}

#[test]
fn uses_the_symbol_cant_stand_for_stay_art() {
    // Inherited paint: the second use shows the symbol in another colour. Scaled: the canvas keeps
    // stroke weights as they are.
    let body = r##"<defs><symbol id="Dot"><circle cx="5" cy="5" r="4" stroke="#000" stroke-width="2"/></symbol></defs>
        <use href="#Dot" fill="red"/><use href="#Dot" x="40" fill="blue"/><use href="#Dot" x="80" fill="red"/>
        <use href="#Dot" fill="red" transform="translate(120 0) scale(3)"/>"##;
    let (d, _) = open(body);
    assert_eq!(d.symbols.len(), 1);
    let a = art(&d);
    let instances = a.iter().filter(|n| matches!(n.kind, NodeKind::SymbolInstance { .. })).count();
    assert_eq!(instances, 2, "the red ones not scaled: {a:?}");
    assert_similar(&render_artboard(&d), &resvg_render(&svg(body), 200, 120), 24.0, 0.003);
}

/// A clip path on a `<use>` that cuts the symbol's art only between its corners stays, and the art is no
/// instance. One that leaves all of the art is left out.
#[test]
fn a_clip_path_on_a_use_stays_when_it_cuts_the_art_between_its_corners() {
    for (case, clip, instances) in [
        ("a hole", r#"<path clip-rule="evenodd" d="M0 0H60V60H0Z M20 20H40V40H20Z"/>"#, 0),
        ("a notch", r#"<path d="M0 0H25V30H35V0H60V60H0Z"/>"#, 0),
        ("a gap between two shapes", r#"<rect width="25" height="60"/><rect x="35" width="25" height="60"/>"#, 0),
        ("two shapes side by side", r#"<rect width="30" height="60"/><rect x="30" width="30" height="60"/>"#, 1),
        ("a circle around the art", r#"<circle cx="30" cy="30" r="40"/>"#, 1),
        ("a ring around the art", r#"<path clip-rule="evenodd" d="M-9 -9H69V69H-9Z M0 0H60V60H0Z"/>"#, 0),
        ("a path without its last side", r#"<path d="M0 0H60V60H0"/>"#, 1),
        ("a triangle without its last side", r#"<path d="M60 0H0V60"/>"#, 0),
    ] {
        let body = format!(
            r##"<defs><symbol id="S" overflow="visible"><rect x="10" y="10" width="40" height="40" fill="#c00"/></symbol><clipPath id="c">{clip}</clipPath></defs>
            <use href="#S" clip-path="url(#c)"/>"##
        );
        let (d, w) = open(&body);
        assert!(w.is_empty(), "{case}: {w:?}");
        let made = art(&d).into_iter().filter(|n| matches!(n.kind, NodeKind::SymbolInstance { .. })).count();
        assert_eq!(made, instances, "{case}: {:?}", art(&d));
        assert_similar(&render_artboard(&d), &resvg_render(&svg(&body), 200, 120), 24.0, 0.003);
    }
}

/// A clip path on a `<use>` that cuts only the shadow of an object in the symbol's art stays. One that leaves
/// the shadow whole is left out.
#[test]
fn a_clip_path_on_a_use_stays_when_it_cuts_a_shadow_in_the_art() {
    let shadowed = r##"<rect x="10" y="10" width="40" height="40" fill="#c00" filter="url(#f)"/>"##;
    let several = format!(r#"<rect x="10" y="52" width="40" height="4"/>{shadowed}"#);
    for (case, objects, width, instances) in [
        ("the only object", shadowed, 60, 0),
        ("the only object, with room for its shadow", shadowed, 120, 1),
        ("one of two objects", several.as_str(), 60, 0),
        ("one of two objects, with room for its shadow", several.as_str(), 120, 1),
    ] {
        let (d, w) = open(&format!(
            r##"<defs><filter id="f" filterUnits="userSpaceOnUse" x="-50" y="-50" width="300" height="300">
              <feDropShadow dx="40" dy="0" stdDeviation="2" flood-color="blue"/>
            </filter><symbol id="S" overflow="visible">{objects}</symbol><clipPath id="c"><rect width="{width}" height="60"/></clipPath></defs>
            <use href="#S" clip-path="url(#c)"/>"##
        ));
        assert!(w.is_empty(), "{case}: {w:?}");
        let made = art(&d).into_iter().filter(|n| matches!(n.kind, NodeKind::SymbolInstance { .. })).count();
        assert_eq!(made, instances, "{case}: {:?}", art(&d));
        let shown = render_artboard(&d).over_white(75, 30) != [255, 255, 255];
        assert_eq!(shown, instances == 1, "{case}: the shadow past x = 60");
    }
}

/// #14053: symbols no `<use>` shows are counted in a warning, in a file with nothing else (an icon
/// sprite) and in one that also draws.
#[test]
fn unused_symbols_are_reported() {
    let sprite = r#"<symbol id="a" viewBox="0 0 20 20"><circle cx="10" cy="10" r="8"/></symbol><symbol id="b"><g><path d="M2 2H9V9Z"/></g></symbol>"#;
    let one = format!(r##"<use href="#a"/>{sprite}"##);
    // Only `c` shows `b`, and nothing shows `c`.
    let nested = format!(r##"<defs>{sprite}<symbol id="c"><use href="#b"/></symbol></defs><use xlink:href="#a"/>"##);
    // A sprite put in a page is often not displayed.
    let hidden = format!(r#"<g display="none">{sprite}</g>"#);
    // The second symbol of an id can't be used.
    let twice = format!(r##"<use href="#a"/><symbol id="a"><rect width="5" height="5"/></symbol>{}"##, sprite.replace("\"b\"", "\"a\""));
    // usvg doesn't read the wrapper, so nothing in it uses `a`.
    let wrapped = format!(r##"<x:wrapper xmlns:x="urn:x"><use href="#a"/></x:wrapper>{sprite}"##);
    // A symbol whose art is what its `<use>` shows, and one that also uses itself.
    let shown = r##"<defs><g id="g"><rect width="5" height="5"/></g></defs><symbol id="s"><use href="#g"/></symbol>"##;
    let looped = r##"<symbol id="a"><use href="#a"/><rect width="5" height="5"/></symbol>"##;
    for (body, left_out) in [(sprite, 2), (one.as_str(), 1), (&nested, 2), (&hidden, 2), (&twice, 2), (&wrapped, 2), (shown, 1), (looped, 1)] {
        let (_, w) = open(body);
        assert!(matches!(w.as_slice(), [w] if w.contains("unused symbol") && w.starts_with(&left_out.to_string())), "{body}: {w:?}");
    }
}

#[test]
fn used_and_empty_symbols_are_not_reported() {
    let dot = r#"<symbol id="dot"><circle cx="5" cy="5" r="4"/></symbol>"#;
    for body in [
        format!(r##"{dot}<symbol id="pair"><use href="#dot"/><use href="#dot" x="20"/></symbol><use href="#pair"/>"##),
        format!(r##"{dot}<g display="none"><use href="#dot"/></g>"##),
        format!(r##"{dot}<defs><g id="g"><use href="#dot"/></g></defs><use href="#g"/>"##),
        format!(
            r##"{dot}<pattern id="p" width="10" height="10" patternUnits="userSpaceOnUse"><use href="#dot"/></pattern><rect width="50" height="50" fill="url(#p)"/>"##
        ),
        // The link without a prefix wins, wherever it stands.
        format!(r##"{dot}<use xlink:href="#missing" href="#dot"/>"##),
        r##"<symbol id="missing"><use href="#gone"/></symbol><symbol id="empty"><use href="#none"/></symbol><g id="none"/>"##.into(),
        r##"<symbol id="a"><use href="#a"/></symbol>"##.into(),
        r#"<symbol id="s"><x:wrapper xmlns:x="urn:x"><rect width="5" height="5"/></x:wrapper></symbol>"#.into(),
        r#"<symbol id="none"/><symbol id="defs"><title>Colors</title><defs><clipPath id="c"><rect width="5" height="5"/></clipPath></defs></symbol>"#
            .into(),
    ] {
        let (_, w) = open(&body);
        assert!(w.is_empty(), "{body}: {w:?}");
    }
}

#[test]
fn symbols_round_trip_through_export() {
    let (d, _) = open(&format!(r##"{SYMBOL}<use href="#Star" x="20" y="30"/><use href="#Star" x="120" y="60"/>"##));
    let back = import(&export(&d, &ExportOptions::default())).unwrap();
    assert_eq!(back.symbols.len(), 1);
    assert_eq!(back.symbols[0].name, "Gold Star");
    assert_eq!(art(&back).iter().filter(|n| matches!(n.kind, NodeKind::SymbolInstance { .. })).count(), 2);
    assert_similar(&render_artboard(&d), &render_artboard(&back), 8.0, 0.001);
}

/// `name="…"` of the first element `tag` in `svg`, as a number.
fn number_attr(svg: &str, tag: &str, name: &str) -> f64 {
    let at = svg.find(&format!("<{tag} ")).unwrap_or_else(|| panic!("no <{tag}> in {svg}"));
    let rest = &svg[at..];
    let from = rest.find(&format!(" {name}=\"")).unwrap() + name.len() + 3;
    rest[from..from + rest[from..].find('"').unwrap()].parse().unwrap()
}

#[test]
fn an_instances_shadow_filter_and_the_art_export_cover_its_symbols_art() {
    let (mut d, _) = open(&format!(r##"{SYMBOL}<use href="#Star" x="20" y="30"/>"##));
    let id = art(&d)[0].id;
    let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({"x": 0, "y": 0, "blur": 0}), visible: true };
    d.node_mut(id).unwrap().appearance.effects.push(shadow);
    // The filter region holds the art, (20, 30) to (40, 50).
    let svg = export(&d, &ExportOptions::default());
    let (x, y) = (number_attr(&svg, "filter", "x"), number_attr(&svg, "filter", "y"));
    let (w, h) = (number_attr(&svg, "filter", "width"), number_attr(&svg, "filter", "height"));
    assert!(x <= 20.0 && y <= 30.0 && x + w >= 40.0 && y + h >= 50.0, "({x}, {y}) {w} × {h}");
    // Exported without an artboard, the file is the art's size and the instance draws the art from
    // the file's top left corner.
    d.node_mut(id).unwrap().appearance.effects.clear();
    let svg = export(&d, &ExportOptions { artboard: None, ..ExportOptions::default() });
    assert_eq!((number_attr(&svg, "svg", "width"), number_attr(&svg, "svg", "height")), (20.0, 20.0), "{svg}");
    let back = import(&svg).unwrap();
    let NodeKind::SymbolInstance { xf, .. } = &art(&back)[0].kind else { panic!("an instance: {svg}") };
    assert!((*xf * Point::ORIGIN).distance(Point::ORIGIN) < 1e-9, "{svg}");
}

#[test]
fn a_figma_blurred_shape_filter_becomes_gaussian_blur() {
    let (d, w) = open(
        r##"<defs><filter id="b"><feFlood flood-opacity="0" result="BackgroundImageFix"/><feBlend in="SourceGraphic" in2="BackgroundImageFix" result="shape"/><feGaussianBlur result="effect1_foregroundBlur" stdDeviation="3"/></filter></defs><rect x="50" y="30" width="60" height="40" fill="#08f" filter="url(#b)"/>"##,
    );
    assert!(w.is_empty(), "{w:?}");
    let fx = effects(&d);
    assert_eq!(fx.len(), 1);
    assert_eq!((fx[0].id.as_str(), &fx[0].params), ("blur.gaussian", &json!({"radius": 6.0, "linear": true})));
}

#[test]
fn figma_blurred_shapes_inside_mask_import_with_effects_and_no_warnings() {
    let body = r##"<mask id="m"><circle cx="50" cy="50" r="40" fill="#fff"/></mask>
        <g mask="url(#m)">
            <g filter="url(#b1)"><circle cx="30" cy="30" r="20" fill="#ff0"/></g>
            <g filter="url(#b2)"><circle cx="70" cy="70" r="20" fill="#00f"/></g>
        </g>
        <defs>
            <filter id="b1"><feFlood flood-opacity="0" result="BackgroundImageFix"/><feBlend in="SourceGraphic" in2="BackgroundImageFix" result="shape"/><feGaussianBlur result="effect1_foregroundBlur" stdDeviation="2"/></filter>
            <filter id="b2"><feFlood flood-opacity="0" result="BackgroundImageFix"/><feBlend in="SourceGraphic" in2="BackgroundImageFix" result="shape"/><feGaussianBlur result="effect1_foregroundBlur" stdDeviation="4"/></filter>
        </defs>"##;
    let (d, w) = open(body);
    assert!(w.is_empty(), "{w:?}");
    let mut blurs = vec![];
    d.walk(|n| {
        for e in &n.appearance.effects {
            if e.id == "blur.gaussian" {
                blurs.push(e.params["radius"].as_f64().unwrap());
            }
        }
    });
    assert_eq!(blurs, vec![4.0, 8.0]);
}

#[test]
fn a_gaussian_blur_becomes_the_effect_with_its_radius() {
    let (d, w) = open(
        r##"<defs><filter id="b"><feGaussianBlur stdDeviation="3"/></filter></defs><rect x="50" y="30" width="60" height="40" fill="#08f" filter="url(#b)"/>"##,
    );
    assert!(w.is_empty(), "{w:?}");
    let fx = effects(&d);
    assert_eq!(fx.len(), 1);
    assert_eq!((fx[0].id.as_str(), &fx[0].params), ("blur.gaussian", &json!({"radius": 6.0, "linear": true})));
    // In a scaled group, the radius scales too.
    let (d, _) = open(
        r##"<defs><filter id="b"><feGaussianBlur stdDeviation="3"/></filter></defs><g transform="scale(2)"><rect width="30" height="20" filter="url(#b)"/></g>"##,
    );
    assert_eq!(effects(&d)[0].params["radius"], json!(12.0));
}

/// A blur that differs by direction in the document (standard deviations that differ, or an even
/// one in a user space scaled unevenly or skewed) is kept as an SVG filter, which draws it as it
/// is, not as an even Gaussian Blur. In a turned, flipped or evenly scaled user space an even blur
/// stays the effect.
#[test]
fn a_blur_that_differs_by_direction_is_kept_as_its_filter() {
    let ids = |body: &str| {
        let (d, w) = open(body);
        assert!(w.is_empty(), "{w:?}");
        effects(&d).iter().map(|e| e.id.clone()).collect::<Vec<_>>()
    };
    let blur = |sd: &str, transform: &str| {
        format!(
            r##"<defs><filter id="b"><feGaussianBlur stdDeviation="{sd}"/></filter></defs><rect x="50" y="30" width="60" height="40" fill="#08f" transform="{transform}" filter="url(#b)"/>"##
        )
    };
    assert_eq!(ids(&blur("4 1", "translate(0)")), ["svg.filter"]);
    assert_eq!(ids(&blur("3", "scale(1 4)")), ["svg.filter"]);
    assert_eq!(ids(&blur("3", "skewX(30)")), ["svg.filter"]);
    assert_eq!(ids(&blur("3", "rotate(30) scale(2)")), ["blur.gaussian"]);
    assert_eq!(ids(&blur("3", "scale(-2 2)")), ["blur.gaussian"]);
    let shadow = |sd: &str| {
        format!(
            r##"<defs><filter id="s"><feDropShadow dx="2" dy="2" stdDeviation="{sd}"/></filter></defs><rect width="60" height="40" filter="url(#s)"/>"##
        )
    };
    assert_eq!(ids(&shadow("3 1")), ["svg.filter"]);
    assert_eq!(ids(&shadow("3")), ["stylize.dropShadow"]);
}

/// An SVG filter's blur in a user space scaled unevenly is written live and opens again as the
/// same effect, which blurs more along the stretched axis, not as an even Gaussian Blur.
#[test]
fn an_exported_blur_in_a_stretched_user_space_opens_as_the_same_effect() {
    let xml = r#"<filter id="b" x="-1" y="-1" width="3" height="3"><feGaussianBlur stdDeviation="3"/></filter>"#;
    let mut d = Document::new(200.0, 120.0);
    let mut n = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(60.0, 40.0, 140.0, 80.0)),
        Appearance::basic(Paint::solid(Color::rgb(0.9, 0.1, 0.1)), Paint::None, 0.0),
    );
    let params = json!({ "xml": xml, "scale": 2.0, "origin": [0.0, 0.0], "axes": [0.5, 0.0, 0.0, 2.0] });
    n.appearance.effects = vec![Effect { id: "svg.filter".into(), params, visible: true }];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let out = export(&d, &ExportOptions::default());
    assert!(out.contains("<g filter=\"url(#") && !out.contains("<image"), "{out}");
    let (back, w) = import_with_report(&out).unwrap();
    assert!(w.is_empty(), "{w:?}");
    let fx = effects(&back);
    assert_eq!(fx.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["svg.filter"], "{out}");
    let num = |v: &serde_json::Value| v.as_f64().unwrap();
    let axes: Vec<f64> = fx[0].params["axes"].as_array().unwrap().iter().map(num).collect();
    assert_eq!(axes.len(), 4, "{axes:?}");
    assert!(axes.iter().zip([0.5, 0.0, 0.0, 2.0]).all(|(a, b)| (a - b).abs() < 1e-6), "{axes:?}");
    assert_similar(&render_artboard(&d), &render_artboard(&back), 40.0, 0.02);
}

/// `color-interpolation-filters` (SVG 1.1 §15.7.6, initially linearRGB:
/// https://www.w3.org/TR/SVG11/painting.html#ColorInterpolationFiltersProperty) picks whether the
/// blur mixes colours in linear light; sRGB, on the primitive or the filter, keeps them as they
/// are (#5877).
#[test]
fn a_gaussian_blur_keeps_its_colour_space() {
    let blur = |filter: &str, primitive: &str| {
        let (d, w) = open(&format!(
            r##"<defs><filter id="b"{filter}><feGaussianBlur stdDeviation="10"{primitive}/></filter></defs><rect width="100" height="200" filter="url(#b)"/>"##
        ));
        assert!(w.is_empty(), "{w:?}");
        effects(&d)[0].params.clone()
    };
    let linear = json!({"radius": 20.0, "linear": true});
    let srgb = json!({"radius": 20.0});
    assert_eq!(blur("", r#" color-interpolation-filters="linearRGB""#), linear);
    assert_eq!(blur("", ""), linear, "linearRGB is the initial value");
    assert_eq!(blur("", r#" color-interpolation-filters="sRGB""#), srgb);
    assert_eq!(blur(r#" color-interpolation-filters="sRGB""#, ""), srgb, "inherited from the filter");
    // Export writes the space back on the blur, so it survives a round trip.
    let (d, _) =
        open(r##"<defs><filter id="b"><feGaussianBlur stdDeviation="10"/></filter></defs><rect width="100" height="200" filter="url(#b)"/>"##);
    let svg = export(&d, &ExportOptions::default());
    assert!(svg.contains(r#"color-interpolation-filters="linearRGB"/>"#), "{svg}");
    assert_eq!(effects(&import(&svg).unwrap())[0].params, linear);
    // Drawn, black beside white meets as resvg (which blurs in either space) draws it.
    for space in ["linearRGB", "sRGB"] {
        let source = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200"><defs><filter id="f" x="-50%" y="-50%" width="200%" height="200%"><feGaussianBlur stdDeviation="10" color-interpolation-filters="{space}"/></filter></defs><g filter="url(#f)"><rect width="100" height="200"/><rect x="100" width="100" height="200" fill="white"/></g></svg>"##
        );
        let (ours, theirs) = (render_artboard(&import(&source).unwrap()), resvg_render(&source, 200, 200));
        for x in [95, 99, 100, 105] {
            let at = 4 * (100 * 200 + x) as usize;
            assert!(ours.rgba[at].abs_diff(theirs.rgba[at]) <= 6, "{space} at {x}: {} vs {}", ours.rgba[at], theirs.rgba[at]);
        }
    }
}

/// The colour of pixel (`x`, `y`) of `svg` imported and drawn on white.
fn drawn_at(svg: &str, x: u32, y: u32) -> [u8; 4] {
    let img = render_artboard(&import(svg).unwrap());
    let at = 4 * (y * img.width + x) as usize;
    [img.rgba[at], img.rgba[at + 1], img.rgba[at + 2], img.rgba[at + 3]]
}

/// The largest difference of two colors in one channel.
fn largest_difference([r, g, b]: [u8; 3], [r2, g2, b2]: [u8; 3]) -> u8 {
    r.abs_diff(r2).max(g.abs_diff(g2)).max(b.abs_diff(b2))
}

/// SVG 1.1 §15.5 (https://www.w3.org/TR/SVG11/filters.html#FilterEffectsRegion): a filter's
/// result is cut at its region, so a blurred square shows only inside it (#5876). A region that
/// holds the whole blur adds no clip.
#[test]
fn a_blur_is_cut_at_its_filter_region() {
    let doc = |width: u32| {
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200"><defs><filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="{width}" height="200"><feGaussianBlur stdDeviation="5"/></filter></defs><rect width="200" height="200" fill="red" filter="url(#f)"/></svg>"##
        )
    };
    let red = |p: [u8; 4]| p[0] > 240 && p[1] < 30 && p[2] < 30;
    assert!(red(drawn_at(&doc(50), 25, 100)));
    assert_eq!(drawn_at(&doc(50), 100, 100), [255, 255, 255, 255], "outside the region");
    assert!(red(drawn_at(&doc(200), 100, 100)));
    // With room for the blur all round, the object is as before: no clip group.
    let roomy = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200"><defs><filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="200" height="200"><feGaussianBlur stdDeviation="2"/></filter></defs><rect x="50" y="50" width="100" height="100" fill="red" filter="url(#f)"/></svg>"##;
    let d = import(roomy).unwrap();
    assert_eq!(art(&d).len(), 1);
    // Our own export sizes the region to the blur: it comes back unclipped.
    let back = import(&export(&d, &ExportOptions::default())).unwrap();
    assert_eq!(art(&back).len(), 1);
}

/// SVG 1.1 §14.4 (https://www.w3.org/TR/SVG11/masking.html#MaskElement): a mask's art counts
/// only inside the mask's region, in user space or the object's bounding box (#5875).
#[test]
fn a_mask_counts_only_inside_its_region() {
    let doc = |region: &str| {
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200"><defs><mask id="m" {region}><rect width="200" height="200" fill="white"/></mask></defs><rect width="200" height="200" fill="red" mask="url(#m)"/></svg>"##
        )
    };
    let red = [255, 0, 0, 255];
    for region in
        [r#"maskUnits="userSpaceOnUse" x="0" y="0" width="50" height="200""#, r#"maskUnits="objectBoundingBox" x="0" y="0" width="0.25" height="1""#]
    {
        assert_eq!(drawn_at(&doc(region), 25, 100), red, "{region}");
        assert_eq!(drawn_at(&doc(region), 100, 100), [255, 255, 255, 255], "{region}");
    }
    let wide = doc(r#"maskUnits="userSpaceOnUse" x="0" y="0" width="200" height="200""#);
    assert_eq!(drawn_at(&wide, 100, 100), red);
    // The default region (-10% to 120% of the object) holds the art: the mask art is as before.
    let d = import(&doc("")).unwrap();
    let mask = art(&d)[0].extras().mask.clone().unwrap();
    assert!(matches!(mask.art.kind, NodeKind::Path { .. }), "{:?}", mask.art.kind);
}

/// Art drawn through 20 masks of `mask` in a group filtered by a color matrix of `values`, as cairo
/// writes a group's opacity.
fn cairo_masks(values: &str, mask: &str) -> String {
    let body: String = (0..20)
        .map(|i| {
            let (x, y) = (i % 5 * 40, i / 5 * 30);
            format!(
                r##"<mask id="m{i}" maskUnits="userSpaceOnUse" x="0" y="0" width="200" height="120"><g filter="url(#f)">{mask}</g></mask><g mask="url(#m{i})"><rect x="{x}" y="{y}" width="36" height="26" fill="#06c"/></g>"##
            )
        })
        .collect();
    format!(
        r#"<filter id="f" x="0%" y="0%" width="100%" height="100%"><feColorMatrix in="SourceGraphic" type="matrix" values="{values}"/></filter>{body}"#
    )
}

/// The SVG filters that drawing the opacity masks of `d` runs.
fn filters_in_masks(d: &Document) -> usize {
    let mut n = 0;
    for m in art(d).iter().filter_map(|n| n.extras().mask.as_ref()) {
        m.art.walk(&mut |a| n += a.appearance.effects.len());
    }
    n
}

/// The matrix cairo's masks have: white, with the alpha of the art.
const WHITE: &str = "0 0 0 0 1 0 0 0 0 1 0 0 0 0 1 0 0 0 1 0";

/// #14052: a mask whose filter only makes its art white has white art and no filter to run each
/// time it is drawn, and draws the same.
#[test]
fn masks_that_only_make_their_art_white_run_no_filter() {
    const DEFS: &str = r##"<linearGradient id="g"><stop stop-color="#000"/><stop offset="1" stop-color="#f00" stop-opacity="0"/></linearGradient><clipPath id="c"><path d="M10 10H190V100H60Z"/></clipPath>"##;
    for mask in [
        r#"<rect width="200" height="120" fill-opacity="0.2"/>"#,
        // Art that overlaps, with a gradient, a stroke cut at the filter's region and a clip.
        r##"<rect x="5" y="5" width="150" height="80" fill="red" fill-opacity="0.5" stroke="#00f" stroke-width="10"/><g opacity="0.6"><circle cx="100" cy="60" r="50" fill="#0a0"/></g>"##,
        r##"<path d="M0 0H200V120H0Z" fill="url(#g)" clip-path="url(#c)"/>"##,
    ] {
        let body = format!("{DEFS}{}", cairo_masks(WHITE, mask));
        let (d, w) = open(&body);
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(art(&d).iter().filter(|n| n.extras().mask.is_some()).count(), 20, "{mask}");
        assert_eq!(filters_in_masks(&d), 0, "{mask}");
        assert_similar(&render_artboard(&d), &resvg_render(&svg(&body), 200, 120), 6.0, 0.003);
    }
}

/// The subpaths of a compound path share one appearance, with a gradient's stops in it, once they
/// are made white for a mask: one with cairo's filter, and an alpha mask.
#[test]
fn white_subpaths_in_a_mask_share_their_appearance() {
    let defs = r##"<linearGradient id="g"><stop stop-color="#f00"/><stop offset="1" stop-color="#00f" stop-opacity="0"/></linearGradient>"##;
    let path = r##"<path d="M0 0H30V30H0ZM50 0H80V30H50ZM100 0H130V30H100Z" fill="url(#g)"/>"##;
    let alpha = format!(r##"<mask id="m" mask-type="alpha">{path}</mask><rect width="200" height="120" mask="url(#m)"/>"##);
    for masks in [cairo_masks(WHITE, path), alpha] {
        let (d, _) = open(&format!("{defs}{masks}"));
        let all = art(&d);
        let mask = all.iter().find_map(|n| n.extras().mask.as_ref()).expect("a mask");
        let mut compounds = 0;
        mask.art.walk(&mut |n| {
            if let NodeKind::Compound { children, .. } = &n.kind {
                compounds += 1;
                let sharing = children.iter().filter(|c| Shared::ptr_eq(&c.appearance, &n.appearance)).count();
                assert_eq!((children.len(), sharing), (3, 3), "{masks}");
                let Paint::Gradient(g) = n.appearance.items[0].paint() else { panic!("{:?}", n.appearance) };
                assert_eq!(g.gradient.stops.iter().map(|s| s.color).collect::<Vec<_>>(), [Color::WHITE; 2], "{g:?}");
            }
        });
        assert_eq!(compounds, 1, "{masks}");
    }
}

/// White paints would not draw what the filter does here, so it stays: a matrix that reads the
/// art's colors, one with a region of its own, and art whose colors aren't in its paints.
#[test]
fn other_filters_in_masks_stay() {
    let rect = r##"<rect width="200" height="120" fill="#888" fill-opacity="0.5"/>"##;
    let own_region = cairo_masks(WHITE, rect).replace("<feColorMatrix", r#"<feColorMatrix x="0" y="0" width="100" height="120" "#);
    let difference = r##"<rect width="200" height="120" fill="#888"/><rect width="90" height="120" fill="#888" style="mix-blend-mode:difference"/>"##;
    let pattern = r##"<pattern id="p" width="20" height="20" patternUnits="userSpaceOnUse"><rect width="12" height="20" fill="#333"/></pattern><rect width="200" height="120" fill="url(#p)"/>"##;
    let pixel = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAAC0lEQVR4nGNoAAIABQUCAaxTIjoAAAAASUVORK5CYII=";
    let image = format!(r#"<image width="200" height="120" href="data:image/png;base64,{pixel}"/>"#);
    for body in [
        cairo_masks("0 0 0 0 1 0 0 0 0 1 0 0 0 0 1 0.2126 0.7152 0.0722 0 0", rect),
        cairo_masks("0 0 0 0 1 0 0 0 0 1 0 0 0 0 1 0 0 0 0.5 0", rect),
        own_region,
        cairo_masks(WHITE, difference),
        cairo_masks(WHITE, pattern),
        cairo_masks(WHITE, &image),
    ] {
        let (d, _) = open(&body);
        assert_eq!(filters_in_masks(&d), 20, "{body}");
    }
    // Outside a mask the art's colors are the user's to edit under the filter.
    let (d, _) = open(&format!(r##"<filter id="f"><feColorMatrix values="{WHITE}"/></filter><g filter="url(#f)">{rect}</g>"##));
    assert_eq!(effects(&d).len(), 1);
}

/// A symbol and a pattern whose own art has the filter keep it, whether a mask or the page shows
/// them first: their definition is one for both, and the page's colors are the user's to edit.
#[test]
fn art_shared_with_a_mask_keeps_its_filter_and_colors() {
    let filter = format!(r#"<filter id="f"><feColorMatrix values="{WHITE}"/></filter>"#);
    let red = r##"<g filter="url(#f)"><rect width="20" height="20" fill="#f00"/></g>"##;
    let symbol = format!(r#"{filter}<symbol id="s" overflow="visible">{red}</symbol>"#);
    let pattern = format!(r#"{filter}<pattern id="p" width="20" height="20" patternUnits="userSpaceOnUse">{red}</pattern>"#);
    for (defs, shown) in [(symbol, r##"<use href="#s"/>"##), (pattern, r##"<rect width="60" height="60" fill="url(#p)"/>"##)] {
        let masked = format!(r##"<mask id="m">{shown}</mask><rect width="60" height="60" fill="#06c" mask="url(#m)"/>"##);
        let page = format!(r#"<g transform="translate(100 0)">{shown}</g>"#);
        for body in [format!("{defs}{masked}{page}"), format!("{defs}{page}{masked}")] {
            let (d, _) = open(&body);
            let shared: Vec<&Node> = d.symbols.iter().map(|s| &*s.art).chain(d.patterns.iter().flat_map(|p| p.art.iter().map(|a| &**a))).collect();
            assert_eq!(shared.len(), 1, "{body}");
            let (mut filters, mut reds) = (0, 0);
            shared[0].walk(&mut |n| {
                filters += n.appearance.effects.len();
                reds += usize::from(n.appearance.items.iter().any(|i| *i.paint() == Paint::solid(Color::rgb8(255, 0, 0))));
            });
            assert_eq!((filters, reds), (1, 1), "{body}");
            let instances = |n: &Node| matches!(n.kind, NodeKind::SymbolInstance { .. });
            assert_eq!(art(&d).iter().filter(|n| instances(n)).count(), d.symbols.len(), "the page's: {body}");
        }
    }
}

/// The one drop shadow of the only object: (dx, dy, blur, colour, opacity %).
fn shadow(d: &Document) -> (f64, f64, f64, Color, f32) {
    let fx = vectorcraft_effects::raster_effects(&effects(d));
    match fx.as_slice() {
        [RasterFx::DropShadow { dx, dy, blur, color, opacity, mode, darkness }] => {
            assert_eq!(*mode, BlendMode::Normal, "filters composite normally");
            assert_eq!(*darkness, None);
            (*dx, *dy, *blur, *color, (opacity * 100.0).round())
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn drop_shadow_chains_become_drop_shadows() {
    let rect = r##"<rect x="50" y="30" width="60" height="40" fill="#08f" filter="url(#s)"/>"##;
    let chains = [
        // feDropShadow.
        r##"<feDropShadow dx="4" dy="5" stdDeviation="2" flood-color="#ff0000" flood-opacity="0.5"/>"##,
        // Offset, blur, flood, composite, merge.
        r##"<feOffset in="SourceAlpha" dx="4" dy="5"/><feGaussianBlur stdDeviation="2" result="b"/><feFlood flood-color="#ff0000" flood-opacity="0.5"/><feComposite in2="b" operator="in"/><feMerge><feMergeNode/><feMergeNode in="SourceGraphic"/></feMerge>"##,
        // Flood in the source, blur, offset, the source over it.
        r##"<feFlood flood-color="#ff0000" flood-opacity="0.5" result="f"/><feComposite in="f" in2="SourceGraphic" operator="in"/><feGaussianBlur stdDeviation="2"/><feOffset dx="4" dy="5" result="o"/><feComposite in="SourceGraphic" in2="o" operator="over"/>"##,
        // A colour matrix paints the blurred, moved silhouette.
        r##"<feGaussianBlur in="SourceAlpha" stdDeviation="2"/><feOffset dx="4" dy="5"/><feColorMatrix values="0 0 0 0 1  0 0 0 0 0  0 0 0 0 0  0 0 0 0.5 0" result="c"/><feMerge><feMergeNode in="c"/><feMergeNode in="SourceGraphic"/></feMerge>"##,
    ];
    for chain in chains {
        let (d, w) = open(&format!(r#"<defs><filter id="s">{chain}</filter></defs>{rect}"#));
        assert!(w.is_empty(), "{chain}: {w:?}");
        let (dx, dy, blur, color, opacity) = shadow(&d);
        assert_eq!((dx, dy, blur, opacity), (4.0, 5.0, 4.0, 50.0), "{chain}");
        assert_eq!(color.to_hex(), "#ff0000", "{chain}");
    }
}

#[test]
fn boosted_silhouettes_and_dilated_shadows_stay_filters() {
    let solid = r#"<feComponentTransfer in="SourceAlpha" result="solid"><feFuncA type="linear" slope="255"/></feComponentTransfer>"#;
    let dilate = r#"<feMorphology in="SourceAlpha" operator="dilate" radius="0.25" result="grown"/>"#;
    let offset = r#"<feOffset dx="4" dy="5"/>"#;
    for (first, input, movement, gain, id) in [
        ("", "SourceAlpha", offset, 1, "stylize.dropShadow"),
        // The art is translucent, and an Outer Glow would follow a solid silhouette of it.
        ("", "SourceAlpha", "", 1, "stylize.dropShadow"),
        ("", "SourceAlpha", offset, 2, "svg.filter"),
        ("", "SourceAlpha", "", 2, "svg.filter"),
        // The blurred source has the same alpha.
        ("", "SourceGraphic", "", 2, "svg.filter"),
        (solid, "solid", offset, 2, "svg.filter"),
        (solid, "solid", "", 2, "svg.filter"),
        (dilate, "grown", offset, 1, "svg.filter"),
    ] {
        let body = format!(
            r##"<defs><filter id="s">{first}<feGaussianBlur in="{input}" stdDeviation="2"/>{movement}<feColorMatrix values="0 0 0 0 1  0 0 0 0 0  0 0 0 0 0  0 0 0 {gain} 0" result="c"/><feMerge><feMergeNode in="c"/><feMergeNode in="SourceGraphic"/></feMerge></filter></defs><rect x="50" y="30" width="60" height="40" fill="#08f" fill-opacity="0.5" filter="url(#s)"/>"##
        );
        let (d, w) = open(&body);
        assert!(w.is_empty(), "{w:?}");
        assert!(matches!(effects(&d).as_slice(), [e] if e.id == id), "{first} {movement} {gain}");
        if id == "svg.filter" {
            // An SVG image can't keep the filter.
            let (d, w) = open(&as_image(&svg(&body)));
            assert!(matches!(w.as_slice(), [w] if w.contains("approximated")), "{w:?}");
            let fx: Vec<Effect> = art(&d).iter().flat_map(|n| n.appearance.effects.clone()).collect();
            let expected = if movement.is_empty() && input == "solid" { "stylize.outerGlow" } else { "stylize.dropShadow" };
            assert!(matches!(fx.as_slice(), [paint] if paint.id == expected), "{fx:?}");
            assert_eq!(fx[0].params["opacity"], json!(100.0), "{fx:?}");
        }
    }
    // Without a blur the raw silhouette of translucent art still has fractional alpha, and a solid one has none.
    for (first, input, id) in [("", "SourceAlpha", "svg.filter"), (solid, "solid", "stylize.outerGlow")] {
        let (d, w) = open(&format!(
            r##"<defs><filter id="s">{first}<feColorMatrix in="{input}" values="0 0 0 0 1  0 0 0 0 0  0 0 0 0 0  0 0 0 2 0" result="c"/><feMerge><feMergeNode in="c"/><feMergeNode in="SourceGraphic"/></feMerge></filter></defs><rect x="50" y="30" width="60" height="40" fill="#08f" fill-opacity="0.5" filter="url(#s)"/>"##
        ));
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(effect_ids(&d), [id], "{input}");
    }
}

/// Paints the silhouette of the art red and moves it by `dx` where given, blurred, below the art. The
/// silhouette is made solid first when `solid`.
fn red_silhouette(solid: bool, dx: Option<f64>) -> String {
    let (first, input) = if solid {
        (r#"<feComponentTransfer in="SourceAlpha" result="solid"><feFuncA type="linear" slope="255"/></feComponentTransfer>"#, "solid")
    } else {
        ("", "SourceAlpha")
    };
    let (moved, below) = match dx {
        Some(dx) => (format!(r#"<feOffset in="soft" dx="{dx}" result="moved"/>"#), "moved"),
        None => (String::new(), "soft"),
    };
    format!(
        r##"<filter id="s" filterUnits="userSpaceOnUse" x="0" y="0" width="200" height="120" color-interpolation-filters="sRGB">{first}<feGaussianBlur in="{input}" stdDeviation="4" result="soft"/>{moved}<feFlood flood-color="#ff0000"/><feComposite in2="{below}" operator="in" result="p"/><feMerge><feMergeNode in="p"/><feMergeNode in="SourceGraphic"/></feMerge></filter>"##
    )
}

/// A Drop Shadow follows the alpha of the art and an Outer Glow a solid silhouette, so over translucent
/// art each filter becomes the one that draws it, or stays a filter.
#[test]
fn silhouettes_of_translucent_art_draw_as_in_the_file() {
    for (solid, dx, id) in [
        (true, Some(40.0), "svg.filter"),
        (true, Some(0.0), "stylize.outerGlow"),
        (true, None, "stylize.outerGlow"),
        (false, Some(40.0), "stylize.dropShadow"),
        (false, None, "stylize.dropShadow"),
    ] {
        let source = svg(&format!(
            r##"<defs>{}</defs><rect x="50" y="30" width="60" height="60" fill="#0088ff" fill-opacity="0.5" filter="url(#s)"/>"##,
            red_silhouette(solid, dx)
        ));
        let (d, warnings) = import_with_report(&source).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(effect_ids(&d), [id], "solid {solid}, moved {dx:?}");
        let (canvas, reference) = (render_artboard(&d), resvg_render(&source, 200, 120));
        // Just past the right edge of the shadow or glow, and well inside it.
        let right = 110 + dx.unwrap_or(0.0) as u32;
        for x in [right + 2, right - 15] {
            let (got, want) = (canvas.over_white(x, 60), reference.over_white(x, 60));
            assert!(largest_difference(got, want) <= 16, "solid {solid}, moved {dx:?} at {x}: {got:?}, want {want:?}");
        }
    }
}

#[test]
fn a_filter_list_keeps_a_solid_shadow_live_over_opaque_art() {
    let inner = r##"<feComponentTransfer in="SourceAlpha"><feFuncA type="table" tableValues="1 0"/></feComponentTransfer>
        <feGaussianBlur stdDeviation="3" result="glow"/><feFlood flood-color="#ffff00" flood-opacity="0.6"/>
        <feComposite in2="glow" operator="in"/><feComposite in2="SourceAlpha" operator="in" result="paint"/>
        <feMerge><feMergeNode in="SourceGraphic"/><feMergeNode in="paint"/></feMerge>"##;
    let clear = r#"<feDropShadow dx="40" dy="0" stdDeviation="4" flood-opacity="0"/>"#;
    let blur = r#"<feGaussianBlur stdDeviation="3"/>"#;
    let shadow = red_silhouette(true, Some(40.0));
    for (first, expected) in [
        (inner, ["stylize.innerGlow", "stylize.dropShadow"]),
        (clear, ["stylize.dropShadow", "stylize.dropShadow"]),
        (blur, ["svg.filter", "svg.filter"]),
    ] {
        let (d, warnings) = open(&format!(
            r#"<defs><filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="200" height="120" color-interpolation-filters="sRGB">{first}</filter>{shadow}</defs>
            <rect x="50" y="30" width="60" height="60" filter="url(#f) url(#s)"/>"#
        ));
        assert!(warnings.is_empty(), "{first}: {warnings:?}");
        let fx = effects(&d);
        let ids: Vec<_> = fx.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, expected, "{first}");
    }
}

/// What counts as translucent art for a shadow of a solid silhouette. Where the filter can't be kept, the
/// nearest live effect comes with a warning.
#[test]
fn a_solid_shadow_stays_live_only_over_opaque_art() {
    use image::ImageEncoder as _;

    let filter = red_silhouette(true, Some(40.0));
    let fade = |opacity| {
        format!(
            r##"<linearGradient id="g"><stop stop-color="#0088ff"/><stop offset="1" stop-color="#0088ff" stop-opacity="{opacity}"/></linearGradient>"##
        )
    };
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png).write_image(&[0, 136, 255, 128].repeat(60 * 60), 60, 60, image::ExtendedColorType::Rgba8).unwrap();
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut jpeg).encode(&[0, 136, 255].repeat(60 * 60), 60, 60, image::ExtendedColorType::Rgb8).unwrap();
    let raster = |format, bytes: &[u8]| {
        let data = vectorcraft_svg::base64_encode(bytes);
        format!(r#"<image x="50" y="30" width="60" height="60" href="data:image/{format};base64,{data}"/>"#)
    };
    let rect = r#"<rect x="50" y="30" width="60" height="60""#;
    let pattern = r#"<defs><pattern id="p" patternUnits="userSpaceOnUse" width="10" height="10"><rect width="10" height="10" fill-opacity="0.5"/></pattern></defs>"#;
    for (art, translucent) in [
        (format!(r#"{rect}/>"#), false),
        // The object's own opacity applies after the filter, and a fill at no opacity paints nothing.
        (format!(r#"{rect} opacity="0.5"/>"#), false),
        (format!(r#"{rect} fill-opacity="0" stroke="black" stroke-width="8"/>"#), false),
        (format!(r#"{}{rect} fill="url(#g)"/>"#, fade(1.0)), false),
        (format!(r#"{}{rect} fill="url(#g)"/>"#, fade(0.5)), true),
        (format!(r#"{rect} stroke="black" stroke-width="8" stroke-opacity="0.5"/>"#), true),
        (format!(r#"<g>{rect}/><g opacity="0.5"><circle cx="150" cy="60" r="20"/></g></g>"#), true),
        (format!(r#"<g><defs><mask id="m">{rect} fill="gray"/></mask></defs>{rect} mask="url(#m)"/></g>"#), true),
        (format!(r#"{rect} fill="url(#p)"/>{pattern}"#), true),
        (raster("png", &png), true),
        (raster("jpeg", &jpeg), false),
    ] {
        let at = if art.starts_with("<g>") {
            "<g"
        } else if art.starts_with("<image ") {
            "<image"
        } else {
            "<rect"
        };
        let body = format!("<defs>{filter}</defs>{}", art.replacen(at, &format!(r#"{at} filter="url(#s)""#), 1));
        let (d, warnings) = open(&body);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(effect_ids(&d), [if translucent { "svg.filter" } else { "stylize.dropShadow" }], "{art}");
        let (d, warnings) = open(&as_image(&svg(&body)));
        assert_eq!(effect_ids(&d), ["stylize.dropShadow"], "{art}");
        let approximated = warnings.iter().filter(|w| w.contains("approximated")).count();
        assert_eq!((warnings.len(), approximated), if translucent { (1, 1) } else { (0, 0) }, "{art}: {warnings:?}");
    }
}

/// Each filter of a list, and of nested groups, runs on what the region of the one before it leaves
/// (<https://www.w3.org/TR/filter-effects-1/#FilterProperty>).
#[test]
fn each_filter_of_a_chain_is_cut_at_its_own_region() {
    let filters = |blur: u32, shadow: u32| {
        let region =
            |width: u32| format!(r#"filterUnits="userSpaceOnUse" x="0" y="0" width="{width}" height="120" color-interpolation-filters="sRGB""#);
        format!(
            r##"<defs><filter id="a" {}><feGaussianBlur stdDeviation="1"/></filter><filter id="b" {}><feDropShadow dx="60" dy="0" stdDeviation="1" flood-color="#0000ff"/></filter></defs>"##,
            region(blur),
            region(shadow)
        )
    };
    let rect = r#"<rect x="30" y="30" width="40" height="60" fill="red""#;
    let nested = format!(r#"<g filter="url(#b)">{rect} filter="url(#a)"/></g>"#);
    for art in [format!(r#"{rect} filter="url(#a) url(#b)"/>"#), nested.clone()] {
        // The blurred square is cut at x 50, so its shadow lies at x 90 to 110. A second region that
        // ends at 100 cuts the shadow too.
        for (shadow, past) in [(200, true), (100, false)] {
            let defs = filters(50, shadow);
            let source = svg(&format!("{defs}{art}"));
            let (d, warnings) = import_with_report(&source).unwrap();
            assert!(warnings.is_empty(), "{warnings:?}");
            assert_eq!(effect_ids(&d), ["blur.gaussian", "stylize.dropShadow"], "{source}");
            // Separate groups give resvg a separate layer bounded by each filter's region.
            let (canvas, reference) = (render_artboard(&d), resvg_render(&svg(&format!("{defs}{nested}")), 200, 120));
            assert_eq!(reference.over_white(106, 60)[0] < 30, past, "the shadow in {source}");
            for x in [40, 60, 95, 106, 120] {
                let (got, want) = (canvas.over_white(x, 60), reference.over_white(x, 60));
                assert!(largest_difference(got, want) <= 16, "at {x}: {got:?}, want {want:?} in {source}");
            }
        }
        // Regions that hold all the effects paint add no clip group.
        let (d, _) = open(&format!("{}{art}", filters(200, 200)));
        assert_eq!(self::art(&d).len(), 1, "{art}");
    }
}

const CUT_THEN_SHADOW: &str = r##"<defs>
    <filter id="a" filterUnits="userSpaceOnUse" x="20" y="20" width="30" height="80"><feOffset dx="0" dy="0"/></filter>
    <filter id="b" filterUnits="userSpaceOnUse" x="0" y="0" width="200" height="120" color-interpolation-filters="sRGB">
        <feDropShadow dx="60" dy="0" stdDeviation="1" flood-color="#0000ff"/>
    </filter>
    <filter id="c" filterUnits="userSpaceOnUse" x="0" y="0" width="100" height="120" color-interpolation-filters="sRGB">
        <feGaussianBlur stdDeviation="1"/>
    </filter>
</defs>"##;
const SHADOWED_RECT: &str = r#"<rect x="30" y="30" width="40" height="60" fill="red" filter="url(#a) url(#b)"/>"#;

/// A no-op filter cuts the source of the shadow. A named group's filter can cut that shadow again.
#[test]
fn a_no_op_filter_region_cuts_the_source_of_the_shadow() {
    // The outer region holds the first clip and the blur's reach around it. The shadow extends past it.
    let named = format!(r#"<g id="outer" filter="url(#c)">{SHADOWED_RECT}</g>"#);
    let nested = format!(r#"<g filter="url(#b)">{}</g>"#, SHADOWED_RECT.replace("url(#a) url(#b)", "url(#a)"));
    for (art, expected, past) in
        [(SHADOWED_RECT, ["stylize.dropShadow"].as_slice(), true), (named.as_str(), ["blur.gaussian", "stylize.dropShadow"].as_slice(), false)]
    {
        let source = svg(&format!("{CUT_THEN_SHADOW}{art}"));
        let (d, warnings) = import_with_report(&source).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(effect_ids(&d).as_slice(), expected);
        let (canvas, reference) = (render_artboard(&d), resvg_render(&source.replace(SHADOWED_RECT, &nested), 200, 120));
        assert!(reference.over_white(95, 60)[0] < 30);
        assert_eq!(reference.over_white(106, 60)[0] < 30, past);
        for x in [40, 60, 95, 106, 120] {
            let (got, want) = (canvas.over_white(x, 60), reference.over_white(x, 60));
            assert!(largest_difference(got, want) <= 16, "at {x}: {got:?}, want {want:?} in {source}");
        }
    }
}

#[test]
fn an_intermediate_filter_clip_counts_against_the_object_limit() {
    let source = svg(&format!("{CUT_THEN_SHADOW}{SHADOWED_RECT}"));
    let options = Default::default();
    // The layer, rectangle, intermediate content group, and clip path exhaust the limit.
    assert!(matches!(vectorcraft_svg::import_within(&source, &options, 4), Err(vectorcraft_svg::SvgError::TooLarge(4))));
    assert!(vectorcraft_svg::import_within(&source, &options, 5).is_ok());
}

/// The functions of a CSS `filter` have no region (<https://www.w3.org/TR/filter-effects-1/#FilterProperty>),
/// and none of the document's filters stands for one.
#[test]
fn a_css_filter_function_is_not_cut_or_taken_for_a_filter() {
    for filter in ["drop-shadow(90px 0 1px #0000ff)", "drop-shadow(90px 0 1px #0000ff) blur(1px)"] {
        let source = svg(&format!(r#"<rect x="30" y="30" width="40" height="60" fill="red" style="filter:{filter}"/>"#));
        let (d, warnings) = import_with_report(&source).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(art(&d).len(), 1, "{filter}");
        let [r, _, b] = render_artboard(&d).over_white(140, 60);
        assert!(r < 30 && b > 225, "{filter}: {r}, {b}");
    }
    let (d, warnings) = open(
        r#"<defs><filter id="other"><feGaussianBlur stdDeviation="20"/></filter></defs>
        <g transform="scale(2 1)"><rect x="30" y="30" width="20" height="60" style="filter:blur(2px)"/></g>"#,
    );
    assert_eq!(effect_ids(&d), ["blur.gaussian"]);
    assert!(matches!(warnings.as_slice(), [w] if w.contains("approximated")), "{warnings:?}");
}

/// Each use of an authored box-unit filter is clipped to its own region.
#[test]
fn both_uses_of_a_box_unit_filter_are_cut() {
    let (d, warnings) = open(
        r#"<defs><filter id="f" filterUnits="objectBoundingBox" x="0" y="0" width="0.5" height="1">
          <feGaussianBlur stdDeviation="1" result="result"/>
        </filter></defs>
        <rect x="30" y="30" width="40" height="60" fill="red" filter="url(#f)"/>
        <rect x="110" y="30" width="40" height="60" fill="red" filter="url(#f)"/>"#,
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(effect_ids(&d), ["blur.gaussian", "blur.gaussian"]);
    let canvas = render_artboard(&d);
    for (inside, outside) in [(40, 60), (120, 140)] {
        assert!(canvas.over_white(inside, 60)[1] < 30, "inside the region at {inside}");
        assert_eq!(canvas.over_white(outside, 60), [255, 255, 255], "outside the region at {outside}");
    }
}

/// The region of a `<filter>` cuts the art in an SVG image as in the drawing, also when the element reads as the
/// CSS function `blur()` does. The function has no region.
#[test]
fn the_region_of_a_filter_in_an_svg_image_cuts_its_art() {
    for (filter, outside) in [("url(#f)", [255, 255, 255]), ("url(#f) blur(1px)", [255, 255, 255]), ("blur(1px)", [255, 0, 0])] {
        let drawing = format!(
            r#"<defs><filter id="f" filterUnits="userSpaceOnUse" x="20" y="20" width="30" height="80"><feGaussianBlur stdDeviation="1" result="result"/></filter></defs>
            <rect x="30" y="30" width="40" height="60" fill="red" filter="{filter}"/>"#
        );
        for (what, body) in [("the drawing", drawing.clone()), ("an SVG image", as_image(&svg(&drawing)))] {
            let (d, warnings) = open(&body);
            assert!(warnings.is_empty(), "{filter} in {what}: {warnings:?}");
            let canvas = render_artboard(&d);
            assert!(canvas.over_white(40, 60)[1] < 30, "{filter} in {what}: inside the region");
            let found = canvas.over_white(60, 60);
            assert!((0..3).all(|i| found[i].abs_diff(outside[i]) < 30), "{filter} in {what}: {found:?} outside the region");
        }
    }
}

/// An Inner Glow after the region of a blur cut the art follows the blurred alpha, as an SVG filter, and not the
/// outline of the group that the region cuts.
#[test]
fn an_inner_glow_after_a_cut_blur_follows_the_blurred_alpha() {
    let [(_, raw), ..] = inside_effects();
    let body = format!(
        r#"<defs><filter id="b" filterUnits="userSpaceOnUse" x="70" y="0" width="130" height="120"><feGaussianBlur stdDeviation="3"/></filter>{raw}</defs>
        <rect x="50" y="30" width="60" height="60" fill-opacity="0.5" filter="url(#b) url(#f)"/>"#
    );
    let (d, warnings) = open(&body);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(effect_ids(&d), ["blur.gaussian", "svg.filter"]);
    // resvg misplaces the results of a list of filters whose regions start at different points. Separate groups give it
    // a layer for each filter, with the region of the glow in numbers: the rectangle and a tenth of it on each side.
    let nested = body
        .replace(r#"id="f""#, r#"id="f" filterUnits="userSpaceOnUse" x="44" y="24" width="72" height="72""#)
        .replace("<rect", r#"<g filter="url(#f)"><rect"#)
        .replace("url(#b) url(#f)", "url(#b)");
    let (canvas, reference) = (render_artboard(&d), resvg_render(&svg(&format!("{nested}</g>")), 200, 120));
    assert_similar(&canvas, &reference, 40.0, 0.02);
    // Nothing left of the blur's region, and the glow in the middle and near the edges of the blurred art.
    for (x, y) in [(60, 60), (90, 60), (106, 60), (90, 34), (90, 86)] {
        let (got, want) = (canvas.over_white(x, y), reference.over_white(x, y));
        assert!(largest_difference(got, want) <= 16, "at ({x}, {y}): {got:?}, want {want:?}");
    }
    // In an SVG image, whose filters aren't kept, the glow stays live, with a warning.
    let (d, warnings) = open(&as_image(&svg(&body)));
    assert!(matches!(warnings.as_slice(), [w] if w.contains("approximated") && vectorcraft_svg::is_loss(w)), "{warnings:?}");
    assert_eq!(effect_ids(&d), ["blur.gaussian", "stylize.innerGlow"]);
    // So it does in an alpha mask, whose art is made white.
    let masked = body.replace("<rect", r#"<mask id="m" mask-type="alpha"><rect"#);
    let (d, warnings) = open(&format!(r#"{masked}</mask><rect width="200" height="120" mask="url(#m)"/>"#));
    assert!(matches!(warnings.as_slice(), [w] if w.contains("approximated")), "{warnings:?}");
    let mut in_mask = vec![];
    for mask in art(&d).iter().filter_map(|n| n.extras().mask.as_ref()) {
        mask.art.walk(&mut |n| in_mask.extend(n.appearance.effects.iter().map(|e| e.id.clone())));
    }
    in_mask.sort_unstable();
    assert_eq!(in_mask, ["blur.gaussian", "stylize.innerGlow"]);
}

/// A zero-opacity shadow contributes no paint to the filter region check.
#[test]
fn a_zero_opacity_shadow_adds_no_clip_group() {
    let (d, warnings) = open(
        r#"<defs><filter id="f" filterUnits="userSpaceOnUse" x="10" y="10" width="80" height="100">
          <feDropShadow dx="90" dy="0" stdDeviation="1" flood-opacity="0"/>
        </filter></defs>
        <rect x="30" y="30" width="40" height="60" filter="url(#f)"/>"#,
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(effect_ids(&d), ["stylize.dropShadow"]);
    assert_eq!(art(&d).len(), 1);
}

#[test]
fn intermediate_filter_regions_that_shrink_empty_space_add_no_clips() {
    let regions = [(0, 50), (10, 50), (20, 50), (30, 50), (40, 50), (50, 50), (0, 200)];
    let defs: String = regions
        .iter()
        .enumerate()
        .map(|(i, &(y, width))| {
            let height = 120 - y;
            format!(
                r#"<filter id="f{i}" filterUnits="userSpaceOnUse" x="0" y="{y}" width="{width}" height="{height}"><feOffset dx="0" dy="0"/></filter>"#
            )
        })
        .collect();
    let filters: String = (0..regions.len()).map(|i| format!("url(#f{i}) ")).collect();
    let (d, warnings) = open(&format!(r#"<defs>{defs}</defs><rect x="30" y="70" width="40" height="20" filter="{filters}"/>"#));
    assert!(warnings.is_empty(), "{warnings:?}");
    let clips = art(&d).into_iter().filter(|n| matches!(n.kind, NodeKind::Group { clip: true, .. })).count();
    assert_eq!(clips, 1);
}

/// Every region that cuts nests the art deeper, so a long list of them cuts only at the first few and the
/// last, and a warning says so. All the effects stay.
#[test]
fn a_long_chain_of_cutting_filters_keeps_its_effects() {
    let filter = r#"<filter id="a" filterUnits="userSpaceOnUse" x="0" y="0" width="50" height="120"><feGaussianBlur stdDeviation="1"/></filter>"#;
    let list = |uses: usize| {
        let (d, warnings) =
            open(&format!(r#"<defs>{filter}</defs><rect x="30" y="30" width="40" height="60" filter="{}"/>"#, "url(#a) ".repeat(uses)));
        (effect_ids(&d).len(), warnings)
    };
    assert_eq!(list(4), (4, vec![]));
    let (effects, warnings) = list(20);
    assert_eq!(effects, 20);
    assert!(matches!(warnings.as_slice(), [w] if w.contains("approximated")), "{warnings:?}");
}

/// A proportional RGB filter is not additive Darkness. A fully black shadow remains
/// recognizable, while other proportional transforms are kept as SVG filters rather than
/// misrepresented.
#[test]
fn proportional_filters_are_not_misread_as_additive_darkness() {
    let chain = |space: &str, transfer: &str, slope: f64| {
        format!(
            r##"<defs><filter id="s"{space}><feGaussianBlur in="SourceGraphic" stdDeviation="3" color-interpolation-filters="linearRGB" result="unused"/><feGaussianBlur in="SourceGraphic" stdDeviation="2"/><feOffset dx="4" dy="5"/><feComponentTransfer result="p"{transfer}><feFuncR type="linear" slope="{slope}"/><feFuncG type="linear" slope="{slope}"/><feFuncB type="linear" slope="{slope}"/><feFuncA type="linear" slope="0.6"/></feComponentTransfer><feMerge><feMergeNode in="p"/><feMergeNode in="SourceGraphic"/></feMerge></filter></defs><rect x="50" y="30" width="60" height="40" fill="#f00" filter="url(#s)"/>"##
        )
    };
    let srgb = r#" color-interpolation-filters="sRGB""#;
    // The scale 0 makes black whatever values it works on.
    for (space, slope, darkness) in [(srgb, 0.0, 100.0), ("", 0.0, 100.0)] {
        let (d, w) = open(&chain(space, "", slope));
        assert!(w.is_empty(), "{w:?}");
        let fx = effects(&d);
        let p = &fx[0].params;
        assert_eq!(
            (fx[0].id.as_str(), &p["shade"], &p["darkness"], &p["opacity"]),
            ("stylize.dropShadow", &json!("darkness"), &json!(darkness), &json!(60.0))
        );
        assert_eq!((&p["x"], &p["y"], &p["blur"]), (&json!(4.0), &json!(5.0), &json!(4.0)));
    }
    // Scaled on linear values, or blurred on them before an sRGB scale.
    for (space, transfer) in [(srgb, ""), ("", ""), ("", srgb)] {
        let (d, w) = open(&chain(space, transfer, 0.5));
        assert!(w.is_empty(), "{transfer}: {w:?}");
        let ids: Vec<String> = effects(&d).iter().map(|e| e.id.clone()).collect();
        assert_eq!(ids, ["svg.filter"], "{transfer}: kept as it is written, not as a shadow");
    }
}

/// Filters used by several objects keep their own XML on each, also when two filters have the same
/// primitives with other values.
#[test]
fn reused_filters_keep_their_own_xml() {
    let body = r##"<defs><filter id="a"><feTurbulence baseFrequency="0.05"/></filter><filter id="b"><feTurbulence baseFrequency="0.2"/></filter></defs>
        <rect width="20" height="20" filter="url(#a)"/><rect x="30" width="20" height="20" filter="url(#b)"/>
        <rect y="30" width="20" height="20" filter="url(#a)"/><rect x="30" y="30" width="20" height="20" filter="url(#b)"/>"##;
    let (d, w) = open(body);
    assert!(w.is_empty(), "{w:?}");
    let names: Vec<String> =
        art(&d).into_iter().flat_map(|n| &n.appearance.effects).map(|e| e.params["name"].as_str().unwrap().to_string()).collect();
    assert_eq!(names, ["a", "b", "a", "b"]);
    // Two filters that differ only in their ids draw alike: a further use of either takes the first.
    let same = r##"<defs><filter id="a"><feTurbulence baseFrequency="0.05"/></filter><filter id="b"><feTurbulence baseFrequency="0.05"/></filter></defs>
        <rect width="20" height="20" filter="url(#a)"/><rect x="30" width="20" height="20" filter="url(#b)"/>
        <rect y="30" width="20" height="20" filter="url(#a)"/><rect x="30" y="30" width="20" height="20" filter="url(#b)"/>"##;
    let (d, w) = open(same);
    assert!(w.is_empty(), "{w:?}");
    let xml: Vec<String> = art(&d).into_iter().flat_map(|n| &n.appearance.effects).map(|e| e.params["xml"].as_str().unwrap().to_string()).collect();
    assert_eq!(xml.len(), 4);
    assert!(xml.iter().all(|x| x.contains("baseFrequency=\"0.05\"")), "{xml:?}");
    // A `filter` element of another namespace with the same id isn't the source.
    let foreign = r##"<defs><filter id="t"><feTurbulence baseFrequency="0.05"/></filter><o:filter xmlns:o="urn:other" id="t"><o:x/></o:filter></defs>
        <rect width="20" height="20" filter="url(#t)"/>"##;
    let (d, w) = open(foreign);
    assert!(w.is_empty(), "{w:?}");
    let fx = effects(&d);
    assert!(fx[0].params["xml"].as_str().unwrap().contains("feTurbulence"), "{fx:?}");
}

/// An SVG image's filters are its own: one with the same id as a filter of the outer document is
/// not imported with the outer document's XML. The image's own source isn't read, so its filter is
/// left out with a warning.
#[test]
fn an_svg_images_filter_does_not_take_the_outer_filter_of_its_id() {
    let inner = r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><filter id="f"><feTurbulence baseFrequency="0.2"/></filter><rect width="10" height="10" filter="url(#f)"/></svg>"##;
    let data = format!("data:image/svg+xml;base64,{}", vectorcraft_svg::base64_encode(inner.as_bytes()));
    let (d, w) = open(&format!(
        r#"<defs><filter id="f"><feTurbulence baseFrequency="0.05"/></filter></defs><rect width="20" height="20" filter="url(#f)"/><image href="{data}" x="100" width="40" height="20"/>"#
    ));
    let xml: Vec<String> = art(&d)
        .into_iter()
        .flat_map(|n| &n.appearance.effects)
        .filter(|e| e.id == "svg.filter")
        .map(|e| e.params["xml"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(xml.len(), 1, "only the outer rect: {xml:?}");
    assert!(xml[0].contains("baseFrequency=\"0.05\""), "{xml:?}");
    assert!(w.iter().any(|w| w.contains("filter")), "{w:?}");
}

/// A filter the document's style sheet colors would draw differently on its own: it is reported
/// and left out.
#[test]
fn filters_styled_by_the_document_are_reported() {
    let (d, w) = open(
        r##"<style>.red{flood-color:#f00}</style><defs><filter id="t"><feFlood class="red"/><feComposite in2="SourceGraphic" operator="in"/></filter></defs><rect width="60" height="40" filter="url(#t)"/>"##,
    );
    assert!(w.iter().any(|w| w.contains("filter")), "{w:?}");
    assert!(effects(&d).is_empty());
}

/// A filter in a nested SVG of zero size, which shows nothing, stays on the art outside that uses it, as one in
/// an SVG with a size does.
#[test]
fn a_filter_from_a_zero_size_svg_is_kept() {
    let filters = |size: &str| {
        let (d, w) = open(&format!(
            r##"<svg {size}><filter id="t"><feTurbulence baseFrequency="0.05"/></filter></svg><rect width="60" height="40" filter="url(#t)"/>"##
        ));
        assert!(w.is_empty(), "{size}: {w:?}");
        effects(&d)
    };
    let kept = filters(r#"width="20" height="20""#);
    assert_eq!(kept.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["svg.filter"]);
    for size in [r#"width="0" height="20""#, r#"width="0" height="0" overflow="visible""#] {
        assert_eq!(filters(size), kept, "{size}");
    }
}

/// Among many filters, art that uses one twice keeps it both times (the second use is a copy
/// under another id).
#[test]
fn a_filter_used_twice_among_many_is_kept_twice() {
    let used = r##"<filter id="g"><feOffset dx="1"/><feFlood flood-color="#f00"/><feComposite in2="SourceGraphic" operator="in"/></filter>"##;
    let defs: String = (0..300)
        .map(|i| format!(r##"<filter id="f{i}"><feFlood flood-color="#00f"/><feComposite in2="SourceGraphic" operator="in"/></filter>"##))
        .collect();
    let (d, w) = open(&format!(
        r#"<defs>{defs}{used}</defs><rect width="60" height="40" filter="url(#g)"/><rect x="100" width="60" height="40" filter="url(#g)"/>"#
    ));
    assert!(w.is_empty(), "{w:?}");
    let named = |n: &&Node| n.appearance.effects.iter().filter(|e| e.id == "svg.filter").map(|e| e.params["name"].clone()).collect::<Vec<_>>();
    let filters: Vec<Vec<serde_json::Value>> = art(&d).iter().map(named).collect();
    assert_eq!(filters, vec![vec![json!("g")], vec![json!("g")]], "{:?}", art(&d));
}

/// Other filters come in as SVG filters, on a turned or skewed object too, with the object's user
/// space in `scale`, `origin` and `axes`; one past what the effect measures is reported and left out.
#[test]
fn other_filters_are_kept_or_reported() {
    let (d, w) =
        open(r##"<defs><filter id="t"><feTurbulence baseFrequency="0.05"/></filter></defs><rect width="60" height="40" filter="url(#t)"/>"##);
    assert!(w.is_empty(), "{w:?}");
    let fx = effects(&d);
    assert_eq!((fx.len(), fx[0].id.as_str(), &fx[0].params["name"]), (1, "svg.filter", &json!("t")));
    assert!(fx[0].params.get("axes").is_none(), "the document's axes: {:?}", fx[0].params);
    let (d, w) = open(
        r##"<defs><filter id="t"><feTurbulence baseFrequency="0.05"/></filter></defs><rect width="60" height="40" transform="translate(10 20) scale(2) rotate(30)" filter="url(#t)"/>"##,
    );
    assert!(w.is_empty(), "{w:?}");
    let fx = effects(&d);
    assert_eq!(fx.len(), 1);
    let p = &fx[0].params;
    let (c, s) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
    let num = |v: &serde_json::Value| v.as_f64().unwrap();
    assert!((num(&p["scale"]) - 2.0).abs() < 1e-6 && p["origin"] == json!([10.0, 20.0]), "{p}");
    let axes: Vec<f64> = p["axes"].as_array().unwrap().iter().map(num).collect();
    assert!(axes.iter().zip([c, s, -s, c]).all(|(a, b)| (a - b).abs() < 1e-6), "{axes:?}");
    // Skewed, and scaled unevenly: the axes keep both.
    let (d, w) = open(
        r##"<defs><filter id="t"><feTurbulence baseFrequency="0.05"/></filter></defs><rect width="60" height="40" transform="skewX(45)" filter="url(#t)"/><rect width="60" height="40" transform="scale(1 4)" filter="url(#t)"/>"##,
    );
    assert!(w.is_empty(), "{w:?}");
    let all: Vec<Vec<f64>> =
        art(&d).iter().flat_map(|n| &n.appearance.effects).map(|e| e.params["axes"].as_array().unwrap().iter().map(num).collect()).collect();
    assert_eq!(all.len(), 2);
    assert!(all.iter().any(|a| a.iter().zip([1.0, 0.0, 1.0, 1.0]).all(|(a, b)| (a - b).abs() < 1e-6)), "{all:?}");
    assert!(all.iter().any(|a| a.iter().zip([0.5, 0.0, 0.0, 2.0]).all(|(a, b)| (a - b).abs() < 1e-6)), "{all:?}");
    // Skewed so far that an axis would stretch past 1000 times: reported and left out.
    let (d, w) = open(
        r##"<defs><filter id="t"><feTurbulence baseFrequency="0.05"/></filter></defs><rect width="0.01" height="0.01" transform="skewX(89.95)" filter="url(#t)"/>"##,
    );
    assert!(w.iter().any(|w| w.contains("filter")), "{w:?}");
    assert!(effects(&d).is_empty());
    // Past the 0.001 to 1000 points a unit of the effect measures: reported and left out too.
    let (d, w) = open(
        r##"<defs><filter id="t"><feTurbulence baseFrequency="0.05"/></filter></defs><rect width="0.04" height="0.04" transform="scale(2000)" filter="url(#t)"/>"##,
    );
    assert!(w.iter().any(|w| w.contains("filter")), "{w:?}");
    assert!(effects(&d).is_empty());
}

/// A filter on a turned object runs in the object's user space (SVG 1.1 measures its lengths
/// there): opened, it draws as the same filter does on the same art drawn unturned with its offset
/// turned by hand.
#[test]
fn a_filter_on_a_turned_object_draws_in_its_user_space() {
    let filter = |dx: f64, dy: f64| {
        format!(
            r#"<filter id="m" x="-1" y="-1" width="3" height="3"><feOffset dx="{dx}" dy="{dy}"/><feColorMatrix type="hueRotate" values="90"/></filter>"#
        )
    };
    let turned = format!(
        r##"<defs>{}</defs><rect x="60" y="30" width="40" height="40" fill="#08f" transform="rotate(30 80 50)" filter="url(#m)"/>"##,
        filter(24.0, 0.0)
    );
    let (d, w) = open(&turned);
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(effects(&d).iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["svg.filter"]);
    // The same square, its corners turned by hand, with the offset 24 along the turned x axis.
    let (c, s) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
    let corner = |x: f64, y: f64| format!("{},{}", 80.0 + c * (x - 80.0) - s * (y - 50.0), 50.0 + s * (x - 80.0) + c * (y - 50.0));
    let reference = format!(
        r##"<defs>{}</defs><polygon points="{} {} {} {}" fill="#08f" filter="url(#m)"/>"##,
        filter(24.0 * c, 24.0 * s),
        corner(60.0, 30.0),
        corner(100.0, 30.0),
        corner(100.0, 70.0),
        corner(60.0, 70.0)
    );
    let canvas = render_artboard(&d);
    // The moved square lies beyond where it was: its center, turned and moved, is near (100.8, 62).
    assert!(canvas.over_white(101, 62) != [255, 255, 255], "drawn where the offset puts it");
    assert_similar(&canvas, &resvg_render(&svg(&reference), 200, 120), 40.0, 0.02);
}

#[test]
fn a_filter_and_a_clip_on_one_object_filter_first() {
    let body = r##"<defs><filter id="b"><feGaussianBlur stdDeviation="4"/></filter><clipPath id="c"><rect x="60" y="40" width="40" height="40"/></clipPath></defs>
        <rect x="50" y="30" width="60" height="60" fill="#08f" filter="url(#b)" clip-path="url(#c)"/>"##;
    let (d, w) = open(body);
    assert!(w.is_empty(), "{w:?}");
    let a = art(&d);
    assert!(matches!(a[0].kind, NodeKind::Group { clip: true, .. }) && a[0].appearance.effects.is_empty());
    assert!(a.iter().any(|n| n.appearance.effects.iter().any(|e| e.id == "blur.gaussian")));
    assert_similar(&render_artboard(&d), &resvg_render(&svg(body), 200, 120), 40.0, 0.02);
}

#[test]
fn exported_effects_import_as_the_same_effects() {
    let fx = |id: &str, p: serde_json::Value| Effect { id: id.into(), params: p, visible: true };
    let cases = [
        vec![fx("stylize.dropShadow", json!({"x": 7.0, "y": -3.0, "blur": 5.0, "opacity": 60.0, "color": "#203040"}))],
        vec![fx("stylize.dropShadow", json!({"x": 7.0, "y": -3.0, "blur": 5.0, "opacity": 60.0, "shade": "darkness", "darkness": 40.0}))],
        vec![fx("stylize.outerGlow", json!({"blur": 8.0, "color": "#ffcc00", "opacity": 80.0}))],
        vec![fx("stylize.innerGlow", json!({"blur": 6.0, "color": "#ffffff", "source": "edge", "mode": "normal"}))],
        vec![fx("stylize.innerGlow", json!({"blur": 6.0, "color": "#00ff00", "source": "center", "mode": "multiply"}))],
        vec![fx("stylize.feather", json!({"radius": 4.0}))],
        vec![fx("stylize.feather", json!({"radius": 0.0}))],
        vec![fx("stylize.feather", json!({"radius": 0.03}))],
        vec![fx("stylize.feather", json!({"radius": 237.31}))],
        vec![fx("blur.gaussian", json!({"radius": 3.0})), fx("stylize.feather", json!({"radius": 4.0}))],
        vec![fx("blur.gaussian", json!({"radius": 0.1, "linear": true})), fx("stylize.feather", json!({"radius": 900.0}))],
        vec![
            fx("stylize.dropShadow", json!({"x": 2.0, "y": 2.0, "blur": 1.0})),
            fx("blur.gaussian", json!({"radius": 3.0})),
            fx("stylize.feather", json!({"radius": 4.0})),
            fx("stylize.outerGlow", json!({"blur": 8.0})),
        ],
        vec![fx("blur.gaussian", json!({"radius": 3.0})), fx("blur.gaussian", json!({"radius": 5.0})), fx("stylize.feather", json!({"radius": 4.0}))],
        // Stacked: the first innermost.
        vec![fx("blur.gaussian", json!({"radius": 3.0})), fx("stylize.dropShadow", json!({"x": 2.0, "y": 2.0, "blur": 1.0}))],
    ];
    for effects in cases {
        let mut d = Document::new(200.0, 120.0);
        let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(50.0, 30.0, 110.0, 90.0)), Appearance::default_art());
        n.appearance.effects = effects.clone();
        let l = d.layers[0].id;
        d.insert(Some(l), 0, n).unwrap();
        let (back, w) = import_with_report(&export(&d, &ExportOptions::default())).unwrap();
        assert!(w.is_empty(), "{w:?}");
        let got = vectorcraft_effects::raster_effects(&art(&back)[0].appearance.effects);
        assert_eq!(got, vectorcraft_effects::raster_effects(&effects), "{effects:?}");
    }
}

/// A Feather filter as earlier versions wrote it.
#[test]
fn an_older_exports_feather_filter_becomes_the_effect() {
    let written = r##"<defs><filter id="f" color-interpolation-filters="sRGB"><feGaussianBlur in="SourceAlpha" stdDeviation="5" result="soft"/><feComposite in="SourceGraphic" in2="soft" operator="in" result="f"/><feComposite in="f" in2="SourceAlpha" operator="in"/></filter></defs><rect x="50" y="30" width="60" height="60" fill="#08f" filter="url(#f)"/>"##;
    let (d, w) = open(written);
    assert!(w.is_empty(), "{w:?}");
    let fx = vectorcraft_effects::raster_effects(&art(&d)[0].appearance.effects);
    assert!(matches!(fx.as_slice(), [RasterFx::Feather { radius, wide: false }] if *radius == 10.0), "{fx:?}");
    let unclipped = written.replace(r#"<feComposite in="f" in2="SourceAlpha" operator="in"/>"#, "");
    assert_ne!(unclipped, written);
    let (d, w) = open(&unclipped);
    assert!(w.is_empty(), "{w:?}");
    assert!(matches!(effects(&d).as_slice(), [e] if e.id == "stylize.feather"));
    let clipped_again = written.replace("</filter>", r#"<feComposite in2="SourceAlpha" operator="in"/></filter>"#);
    let (d, w) = open(&clipped_again);
    assert!(w.is_empty(), "{w:?}");
    assert!(matches!(effects(&d).as_slice(), [e] if e.id == "svg.filter"));
}

/// The Feather our export writes fades along a solid silhouette. Without that step the filter leaves
/// nothing of faint art, which a Feather doesn't do: it stays the SVG filter it is.
#[test]
fn a_feather_filter_without_its_solid_step_stays_a_filter() {
    let mut d =
        faded_square(1.0, BlendMode::Normal, &[Effect { id: "stylize.feather".into(), params: json!({"radius": 10.0}), visible: true }], false);
    let id = art(&d)[0].id;
    d.node_mut(id).unwrap().appearance.fill_mut().unwrap().opacity = 0.3;
    let written = export(&d, &ExportOptions::default());
    let without = written.replace("in=\"shape\"", "in=\"SourceAlpha\"");
    assert_ne!(written, without);
    for (svg, id) in [(&written, "stylize.feather"), (&without, "svg.filter")] {
        let read: Vec<Effect> = art(&import(svg).unwrap()).iter().flat_map(|n| n.appearance.effects.clone()).collect();
        assert!(matches!(read.as_slice(), [e] if e.id == id), "{read:?}: {svg}");
    }
}

/// Changes to the Feather's blur, silhouette, or clip stay in the SVG filter.
#[test]
fn a_feather_filter_that_changes_the_fade_stays_a_filter() {
    let feather = Effect { id: "stylize.feather".into(), params: json!({"radius": 4.0}), visible: true };
    let written = export(&faded_square(1.0, BlendMode::Normal, &[feather], false), &ExportOptions::default());
    let own = r#"<feGaussianBlur in="SourceGraphic" stdDeviation="2"/>"#;
    let linear = written.replace(own, &own.replace("/>", " color-interpolation-filters=\"linearRGB\"/>"));
    let twice = written.replace(own, r#"<feGaussianBlur in="SourceGraphic" stdDeviation="1.5"/><feGaussianBlur stdDeviation="2"/>"#);
    // A last step that shows only the left half of the square.
    let cut = written.replace(r#"in2="fade" operator="in"/>"#, r#"in2="fade" operator="in" x="70" y="30" width="30" height="60"/>"#);
    let unclipped =
        written.replace(r#"<feComposite in="steps" in2="shape" operator="in" result="fade"/>"#, "").replace(r#"in2="fade""#, r#"in2="steps""#);
    let clipped_again = written.replace("</filter>", r#"<feComposite in2="SourceAlpha" operator="in"/></filter>"#);
    let grown = written.replacen(
        r#"<feGaussianBlur in="shape""#,
        r#"<feMorphology in="shape" operator="dilate" radius="0.25" result="grown"/><feGaussianBlur in="grown""#,
        1,
    );
    for (svg, id) in [
        (&written, "stylize.feather"),
        (&linear, "svg.filter"),
        (&twice, "svg.filter"),
        (&cut, "svg.filter"),
        (&unclipped, "svg.filter"),
        (&clipped_again, "svg.filter"),
        (&grown, "svg.filter"),
    ] {
        assert_eq!(svg == &written, id == "stylize.feather", "{svg}");
        let read: Vec<Effect> = art(&import(svg).unwrap()).iter().flat_map(|n| n.appearance.effects.clone()).collect();
        assert_eq!(read.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), [id], "{svg}");
    }
    // A style sheet for filter steps rules out the filter effect. Import says that it leaves the filter out.
    let styled = cut.replace("<defs>", "<style>feOffset { color: red }</style><defs>");
    assert_ne!(styled, cut);
    let (back, warnings) = import_with_report(&styled).unwrap();
    let read = art(&back);
    assert!(!read.is_empty() && read.iter().all(|n| n.appearance.effects.is_empty()), "{styled}");
    assert!(matches!(warnings.as_slice(), [w] if w.contains("drawn without it")), "{warnings:?}");
}

/// Blurs must fit the live radii, and each fade step of a Feather and its own blur must match their share.
#[test]
fn a_filter_with_unrepresentable_deviations_stays_a_filter() {
    let effect = Effect { id: "stylize.feather".into(), params: json!({"radius": 8.0}), visible: true };
    let feather = export(&faded_square(1.0, BlendMode::Normal, &[effect], false), &ExportOptions::default());
    let changed = |svg: &str, from: &str, to: &str| {
        let modified = svg.replace(from, to);
        assert_ne!(modified, svg);
        modified
    };
    // A filter's own deviations are at most 500: twice as large in the drawing, these are past the live radii.
    let doubled = |svg: &str| {
        let root = svg.find("<svg").unwrap();
        let (head, body) = svg.split_at(root + svg[root..].find('>').unwrap() + 1);
        format!("{head}<g transform=\"scale(2)\">{}", changed(body, "</svg>", "</g></svg>"))
    };
    let feather_radius = feather
        .replace("stdDeviation=\"1\"", "stdDeviation=\"100\"")
        .replace("stdDeviation=\"2\"", "stdDeviation=\"200\"")
        .replace("stdDeviation=\"4\"", "stdDeviation=\"400\"");
    assert_ne!(feather_radius, feather);
    let feather_radius = doubled(&feather_radius);
    let own_blur =
        changed(&feather, r#"<feGaussianBlur in="SourceGraphic" stdDeviation="4"/>"#, r#"<feGaussianBlur in="SourceGraphic" stdDeviation="4.01"/>"#);
    let middle = changed(&feather, r#"<feGaussianBlur in="shape" stdDeviation="2"/>"#, r#"<feGaussianBlur in="shape" stdDeviation="2.002"/>"#);
    let read = |svg: &str| {
        let back = import(svg).unwrap();
        art(&back).iter().flat_map(|n| n.appearance.effects.iter().map(|e| e.id.clone())).collect::<Vec<_>>()
    };
    for svg in [&feather_radius, &own_blur, &middle] {
        assert_eq!(read(svg), ["svg.filter"], "{svg}");
    }
    // The other effects have the same largest blur.
    for (id, params) in [
        ("blur.gaussian", json!({"radius": 8.0})),
        ("stylize.dropShadow", json!({"blur": 8.0, "mode": "normal"})),
        ("stylize.dropShadow", json!({"blur": 8.0, "mode": "normal", "shade": "darkness", "darkness": 40.0})),
        ("stylize.outerGlow", json!({"blur": 8.0, "mode": "normal"})),
        ("stylize.innerGlow", json!({"blur": 8.0, "mode": "normal"})),
    ] {
        let effect = Effect { id: id.into(), params, visible: true };
        let mut d = faded_square(1.0, BlendMode::Normal, &[effect], false);
        // An Outer Glow's growth by a quarter of a raster pixel stays small enough to read when doubled.
        d.raster_effects_ppi = 300.0;
        let svg = export(&d, &ExportOptions::default());
        assert_eq!(read(&doubled(&svg)), [id], "{svg}");
        let wide = doubled(&changed(&svg, "stdDeviation=\"4\"", "stdDeviation=\"400\""));
        assert_eq!(read(&wide), ["svg.filter"], "{wide}");
    }
}

#[test]
fn an_oversized_blur_uses_the_live_limit_when_the_filter_cannot_be_kept() {
    let body = r##"<defs><filter id="b"><feGaussianBlur stdDeviation="400"/></filter></defs><rect x="50" y="30" width="60" height="40" transform="scale(2)" filter="url(#b)"/>"##;
    let (d, w) = open(body);
    assert!(w.is_empty(), "{w:?}");
    assert!(matches!(effects(&d).as_slice(), [e] if e.id == "svg.filter"));
    // A style sheet rules the SVG filter out, and so does a deviation over 500.
    for unkept in [format!("<style>feGaussianBlur {{ color: red }}</style>{body}"), body.replace("\"400\"", "\"501\"")] {
        let (d, w) = open(&unkept);
        assert!(matches!(w.as_slice(), [w] if w.contains("approximated") && vectorcraft_svg::is_loss(w)), "{w:?}");
        let fx = effects(&d);
        assert!(matches!(fx.as_slice(), [e] if e.id == "blur.gaussian"), "{fx:?}");
        assert_eq!(fx[0].params["radius"], json!(vectorcraft_effects::GAUSSIAN_BLUR_MAX_RADIUS));
    }
}

/// A shadow farther off than the canvas moves one stays an SVG filter. The nearest live effect has the
/// farthest offset.
#[test]
fn a_shadow_past_the_live_offset_stays_a_filter() {
    let body = r##"<defs><filter id="s"><feDropShadow dx="-12000" dy="5" stdDeviation="2"/></filter></defs><rect x="50" y="30" width="60" height="40" filter="url(#s)"/>"##;
    let (d, w) = open(body);
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(effect_ids(&d), ["svg.filter"]);
    let (d, w) = open(&format!("<style>feDropShadow {{ color: red }}</style>{body}"));
    assert!(matches!(w.as_slice(), [w] if w.contains("approximated")), "{w:?}");
    assert_eq!(shadow(&d).0, -vectorcraft_effects::SHADOW_MAX_OFFSET);
    let near = body.replace("-12000", "-9000");
    assert_eq!(shadow(&open(&near).0).0, -9000.0);

    let darkness = r##"<defs><filter id="s" color-interpolation-filters="sRGB">
        <feGaussianBlur in="SourceGraphic" stdDeviation="2"/><feOffset dx="4" dy="6000"/>
        <feComponentTransfer result="p"><feFuncR type="linear" slope="0"/><feFuncG type="linear" slope="0"/><feFuncB type="linear" slope="0"/></feComponentTransfer>
        <feMerge><feMergeNode in="p"/><feMergeNode in="SourceGraphic"/></feMerge>
        </filter></defs><rect x="20" y="15" width="30" height="20" transform="scale(2)" filter="url(#s)"/>"##;
    let (d, w) = open(darkness);
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(effect_ids(&d), ["svg.filter"]);
    let (d, w) = open(&format!("<style>feOffset {{ color: red }}</style>{darkness}"));
    assert!(matches!(w.as_slice(), [w] if w.contains("approximated")), "{w:?}");
    let fx = effects(&d);
    assert_eq!(fx.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["stylize.dropShadow"]);
    let p = &fx[0].params;
    assert_eq!((&p["x"], &p["y"], &p["blur"]), (&json!(8.0), &json!(vectorcraft_effects::SHADOW_MAX_OFFSET), &json!(8.0)));
    assert_eq!((&p["shade"], &p["darkness"]), (&json!("darkness"), &json!(100.0)));
}

/// A shadow that its filter's region shows farther from the art than an SVG filter draws gives a warning.
#[test]
fn a_shadow_past_the_reach_of_a_filter_gives_a_warning() {
    let wide = r#"filterUnits="userSpaceOnUse" x="-20000" y="-20000" width="40000" height="40000""#;
    // It reaches farther than a filter draws, but not to the shadow.
    let narrow = r#"filterUnits="userSpaceOnUse" x="0" y="0" width="11000" height="120""#;
    let chain = r#"<feGaussianBlur in="SourceAlpha" stdDeviation="2"/><feOffset dx="12000" dy="0" result="moved"/><feFlood flood-color="red"/>
        <feComposite in2="moved" operator="in" result="shadow"/><feMerge><feMergeNode in="shadow"/><feMergeNode in="SourceGraphic"/></feMerge>"#;
    let transfer = |alpha: &str| format!(r#"<feOffset dx="12000" dy="0"/><feComponentTransfer><feFuncA {alpha}/></feComponentTransfer>"#);
    // The art alone, as the cell that a tile repeats.
    let cell = r#"<feOffset x="50" y="30" width="60" height="40" dx="10" dy="0"/>"#;
    for (what, region, primitive, scale, warns) in [
        ("a chain that makes a far shadow", wide, chain, 1, true),
        ("art moved far in two steps", wide, r#"<feOffset dx="6000" dy="0"/><feOffset dx="6000" dy="0"/>"#, 1, true),
        ("art moved far and back", wide, r#"<feOffset dx="12000" dy="0"/><feOffset dx="-11900" dy="0"/>"#, 1, false),
        ("a far copy that nothing uses", wide, r#"<feOffset dx="12000" dy="0"/><feOffset in="SourceGraphic" dx="120" dy="0"/>"#, 1, false),
        ("a far shadow", wide, r#"<feDropShadow dx="12000" dy="0" stdDeviation="2"/>"#, 1, true),
        ("a far shadow above", wide, r#"<feDropShadow dx="0" dy="-12000" stdDeviation="2"/>"#, 1, true),
        ("art moved far", wide, r#"<feOffset dx="12000" dy="0"/>"#, 1, true),
        ("a shadow that the drawing enlarges", wide, r#"<feDropShadow dx="6000" dy="0" stdDeviation="2"/>"#, 2, true),
        ("a far shadow that the region cuts", narrow, r#"<feDropShadow dx="12000" dy="0" stdDeviation="2"/>"#, 1, false),
        ("a far shadow without opacity", wide, r#"<feDropShadow dx="12000" dy="0" stdDeviation="2" flood-opacity="0"/>"#, 1, false),
        ("art moved a little in a large region", wide, r#"<feOffset dx="120" dy="0"/>"#, 1, false),
        (
            "far art that a matrix clears",
            wide,
            r#"<feOffset dx="12000" dy="0"/><feColorMatrix values="1 0 0 0 0  0 1 0 0 0  0 0 1 0 0  0 0 0 0 0"/>"#,
            1,
            false,
        ),
        (
            "far art that a matrix fades",
            wide,
            r#"<feOffset dx="12000" dy="0"/><feColorMatrix values="1 0 0 0 0  0 1 0 0 0  0 0 1 0 0  0 0 0 0.5 0"/>"#,
            1,
            true,
        ),
        ("far art that a table clears", wide, transfer(r#"type="table" tableValues="0 0""#).as_str(), 1, false),
        ("far art that a table fades", wide, transfer(r#"type="table" tableValues="0 0.5""#).as_str(), 1, true),
        ("far art that steps clear", wide, transfer(r#"type="discrete" tableValues="0 0""#).as_str(), 1, false),
        ("far art that a line clears", wide, transfer(r#"type="linear" slope="-1" intercept="0""#).as_str(), 1, false),
        ("far art that a line turns over", wide, transfer(r#"type="linear" slope="-1" intercept="1""#).as_str(), 1, true),
        ("far art that a gamma clears", wide, transfer(r#"type="gamma" amplitude="0" exponent="2" offset="0""#).as_str(), 1, false),
        ("far art that a gamma lifts", wide, transfer(r#"type="gamma" amplitude="-1" exponent="2" offset="0.5""#).as_str(), 1, true),
        (
            "far art that arithmetic clears",
            wide,
            r#"<feOffset dx="12000" dy="0"/><feComposite in2="SourceGraphic" operator="arithmetic" k1="0" k2="-1" k3="0" k4="0"/>"#,
            1,
            false,
        ),
        (
            "far art in the alpha of a clear result",
            wide,
            r#"<feColorMatrix values="1 0 0 0 0  0 1 0 0 0  0 0 1 0 0  0 0 0 0 0" result="clear"/>
            <feOffset in="SourceGraphic" dx="12000" dy="0"/><feComposite in2="clear" operator="in"/>"#,
            1,
            false,
        ),
        (
            "far art under a clear result",
            wide,
            r#"<feColorMatrix values="1 0 0 0 0  0 1 0 0 0  0 0 1 0 0  0 0 0 0 0" result="clear"/>
            <feOffset in="SourceGraphic" dx="12000" dy="0" result="moved"/><feComposite in="clear" in2="moved" operator="xor"/>"#,
            1,
            true,
        ),
        // The cell is narrow beside the numbers that place it, so that rounding matters more.
        (
            "a narrow tile in a very wide region",
            r#"filterUnits="userSpaceOnUse" x="0" y="0" width="2000000" height="120""#,
            r#"<feOffset x="12020" y="30" width="2" height="40" dx="11960" dy="0"/><feTile/>"#,
            1,
            true,
        ),
        ("a tile repeated across a large region", wide, format!("{cell}<feTile/>").as_str(), 1, true),
        // An offset of a result keeps the cell of that result.
        (
            "a tile moved before it is repeated",
            wide,
            format!(r#"{cell}<feOffset x="-20000" y="-20000" width="40000" height="40000" dx="5" dy="0"/><feTile/>"#).as_str(),
            1,
            true,
        ),
        ("a tile repeated across a small area", wide, format!(r#"{cell}<feTile x="0" y="0" width="500" height="120"/>"#).as_str(), 1, false),
        ("a tile as large as the region", wide, r#"<feOffset dx="120" dy="0"/><feTile/>"#, 1, false),
        // The cell is 12,000 points wide, and the second copy is past the area.
        (
            "a tile whose next copy is past the area",
            wide,
            r#"<feOffset x="50" y="30" width="12000" height="40" dx="10" dy="0"/><feTile x="0" y="0" width="11000" height="120"/>"#,
            1,
            false,
        ),
    ] {
        let (d, warnings) = open(&format!(
            r#"<defs><filter id="s" {region}>{primitive}</filter></defs><rect x="50" y="30" width="60" height="40" transform="scale({scale})" filter="url(#s)"/>"#
        ));
        assert_eq!(effect_ids(&d), ["svg.filter"], "{what}");
        let told = warnings.iter().any(|w| w.contains("approximated") && vectorcraft_svg::is_loss(w));
        assert_eq!((told, warnings.len()), (warns, usize::from(warns)), "{what}: {warnings:?}");
    }
}

#[test]
fn a_nonfinite_shadow_offset_cannot_be_a_live_effect() {
    let (d, w) = open(
        r##"<style>feDropShadow { color: red }</style>
        <defs><filter id="s"><feDropShadow dx="1e40" dy="0" stdDeviation="2"/></filter></defs>
        <rect x="50" y="30" width="60" height="40" filter="url(#s)"/>"##,
    );
    assert!(matches!(w.as_slice(), [w] if w.contains("drawn without it")), "{w:?}");
    assert_eq!(effect_ids(&d), Vec::<String>::new());
}

/// A color matrix paints its constant in the color space the filter works in, linear RGB unless the
/// filter says otherwise.
#[test]
fn a_shadow_painted_by_a_matrix_has_the_color_the_filter_draws() {
    for (space, gray) in
        [("", "#bcbcbc"), (r#" color-interpolation-filters="linearRGB""#, "#bcbcbc"), (r#" color-interpolation-filters="sRGB""#, "#808080")]
    {
        let body = format!(
            r##"<defs><filter id="s" x="-1" y="-1" width="5" height="3"{space}><feOffset in="SourceAlpha" dx="60"/><feColorMatrix values="0 0 0 0 0.5  0 0 0 0 0.5  0 0 0 0 0.5  0 0 0 1 0" result="c"/><feMerge><feMergeNode in="c"/><feMergeNode in="SourceGraphic"/></feMerge></filter></defs><rect x="20" y="30" width="40" height="40" filter="url(#s)"/>"##
        );
        let (d, w) = open(&body);
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(shadow(&d).3.to_hex(), gray, "{space}");
        // The middle of the shadow, as another renderer draws it.
        let (canvas, drawn) = (render_artboard(&d).over_white(100, 50), resvg_render(&svg(&body), 200, 120).over_white(100, 50));
        let off = canvas.iter().zip(drawn).map(|(a, b)| a.abs_diff(b)).max();
        assert!(off.is_some_and(|off| off <= 2), "{space}: {canvas:?} {drawn:?}");
    }
}

/// A Feather leaves a narrow slot in the art clear. A blur listed before it fills the slot, and the
/// Feather then fades only the outer edge of the blurred art, in the file as on the canvas.
#[test]
fn a_feather_leaves_a_narrow_slot_clear_until_a_blur_before_it_fills_the_slot() {
    let slotted = |effects: &[Effect]| {
        let mut d = faded_square(1.0, BlendMode::Normal, effects, false);
        let id = art(&d)[0].id;
        let path = d.node_mut(id).unwrap().path_data_mut().unwrap();
        *path = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_svg("M50 20H99.5V100H50Z M100.5 20H150V100H100.5Z").unwrap());
        d
    };
    let scale = 4.0;
    let feather = Effect { id: "stylize.feather".into(), params: json!({"radius": 8.0}), visible: true };
    let blur = Effect { id: "blur.gaussian".into(), params: json!({"radius": 6.0}), visible: true };
    let filled = slotted(&[blur, feather.clone()]);
    let canvas = render_region(&filled, filled.artboards[0].rect, scale);
    let exported = resvg_render_at(&export(&filled, &ExportOptions::default()), canvas.width, canvas.height, scale as f32);
    let ([c, ..], [e, ..]) = (canvas.over_white(400, 240), exported.over_white(400, 240));
    assert!(c < 60 && c.abs_diff(e) <= 12, "the blurred art covers the slot: canvas {c}, file {e}");
    let d = slotted(&[feather]);
    let svg = export(&d, &ExportOptions::default());
    let canvas = render_region(&d, d.artboards[0].rect, scale);
    let draw = |s| resvg_render_at(s, canvas.width, canvas.height, scale as f32);
    let exported = draw(&svg);
    for image in [&canvas, &exported] {
        assert_eq!(image.over_white(400, 240), [255; 3], "the slot is clear");
        assert_ne!(image.over_white(360, 240), [255; 3], "the art is visible beside the slot");
    }
    let unclipped =
        svg.replace(r#" result="steps""#, r#" result="fade""#).replace(r#"<feComposite in="steps" in2="shape" operator="in" result="fade"/>"#, "");
    assert_ne!(draw(&unclipped).over_white(400, 240), [255; 3]);
    let back = import(&unclipped).unwrap();
    let read: Vec<_> = art(&back).iter().flat_map(|n| n.appearance.effects.iter()).collect();
    assert!(matches!(read.as_slice(), [e] if e.id == "svg.filter"));
}

/// A blur on a fill or member whose look isn't drawn changes nothing of the Feather around it.
#[test]
fn a_blur_that_is_not_drawn_leaves_the_feather_around_it_alone() {
    let blurred = |mut n: Node| {
        let blur = Effect { id: "blur.gaussian".into(), params: json!({"radius": 8.0}), visible: true };
        n.appearance.fill_mut().unwrap().effects.push(blur);
        n
    };
    let square = || {
        let shape = shapes::rectangle(Rect::new(70.0, 30.0, 130.0, 90.0));
        Node::path(vectorcraft_doc::NodeId(0), shape, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
    };
    let drawn = |mut n: Node| {
        let mut d = Document::new(200.0, 120.0);
        n.id = d.alloc_id();
        n.appearance.effects.push(Effect { id: "stylize.feather".into(), params: json!({"radius": 20.0}), visible: true });
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        resvg_render(&export(&d, &ExportOptions::default()), 200, 120)
    };
    let group = |members: Vec<Node>| {
        let members = members.into_iter().zip(100..).map(|(n, id)| Arc::new(Node { id: vectorcraft_doc::NodeId(id), ..n })).collect();
        Node::group(vectorcraft_doc::NodeId(0), members)
    };
    // A compound path draws its own fill along its members' shapes, and nothing of the members' look.
    let compound = |member: Node| {
        let member = Arc::new(Node { id: vectorcraft_doc::NodeId(200), ..member });
        let kind = NodeKind::Compound { children: vec![member], rule: craft_geom::FillRule::NonZero };
        let mut n = Node::new(vectorcraft_doc::NodeId(0), kind);
        n.appearance = square().appearance;
        n
    };
    let member_blurred = || {
        let mut n = blurred(square());
        n.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 8.0}), visible: true });
        n
    };
    let mut two_fills = square();
    let mut hidden = blurred(square()).appearance.items.remove(0);
    if let vectorcraft_doc::AppearanceItem::Fill(f) = &mut hidden {
        f.visible = false;
    }
    two_fills.appearance.items.push(hidden);
    let mut hidden = blurred(square());
    hidden.visible = false;
    let mut empty = Node::path(vectorcraft_doc::NodeId(300), craft_geom::PathData::default(), Appearance::default());
    empty.appearance = member_blurred().appearance;
    let zero_child = Node { id: vectorcraft_doc::NodeId(300), ..member_blurred() };
    let mut zero_member = Node::group(vectorcraft_doc::NodeId(0), vec![Arc::new(zero_child)]);
    zero_member.opacity = 0.0004;
    let mut zero_fill = blurred(square());
    zero_fill.appearance.fill_mut().unwrap().opacity = 0.0004;
    let mut zero_items = square();
    zero_items.appearance.items.extend(zero_fill.appearance.items.clone());
    let mut zero_stroke = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
    zero_stroke.opacity = 0.0004;
    zero_stroke.effects = zero_fill.appearance.items[0].effects().clone();
    let mut zero_strokes = square();
    zero_strokes.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(zero_stroke));
    for (what, plain, with) in [
        ("a hidden fill", square(), two_fills),
        ("a hidden member", group(vec![square()]), group(vec![square(), hidden])),
        ("a member without a path", group(vec![square()]), group(vec![square(), empty])),
        ("a member whose opacity rounds to zero", group(vec![square()]), group(vec![square(), zero_member])),
        ("a fill whose opacity rounds to zero", square(), zero_items),
        ("a stroke whose opacity rounds to zero", square(), zero_strokes),
        ("a member of a compound path", compound(square()), compound(member_blurred())),
        ("a compound path in a group", group(vec![compound(square())]), group(vec![compound(member_blurred())])),
    ] {
        let (plain, with) = (drawn(plain), drawn(with));
        assert!(plain.ink() > 100);
        assert_eq!(vectorcraft_testkit::raster::perceptual_diff(&plain, &with, 2.0).bad_pixels, 0, "a blur on {what}");
    }
    let differ = vectorcraft_testkit::raster::perceptual_diff(&drawn(compound(square())), &drawn(blurred(compound(square()))), 2.0).bad_pixels;
    assert!(differ > 0, "the compound path's own blur is drawn");
}

/// A Feather on a fill whose pattern has blurred art fades by raw alpha, which keeps the art's halo faint.
/// One on the whole object starts at its outline. A pattern that is written as one color has no halo, so
/// both fade a solid shape.
#[test]
fn feather_sees_blur_in_the_art_of_a_pattern() {
    let fx = |id: &str| Effect { id: id.into(), params: json!({"radius": 8.0}), visible: true };
    for on_fill in [false, true] {
        for (blurred, refused) in [(false, false), (true, false), (true, true)] {
            let mut d = Document::new(200.0, 120.0);
            let size = if refused { 12_000.0 } else { 20.0 };
            let mut tile = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, size, size)), Appearance::default_art());
            if blurred {
                tile.appearance.effects.push(fx("blur.gaussian"));
            }
            let tile_rect = Rect::new(0.0, 0.0, 20.0, 20.0);
            d.patterns.push(vectorcraft_doc::PatternDef { tile: tile_rect, ..vectorcraft_doc::PatternDef::new("Badge", vec![tile.into()]) });
            let paint = Paint::Pattern { pattern: "Badge".into(), xf: craft_geom::Affine::IDENTITY };
            let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(50.0, 30.0, 150.0, 90.0)), Appearance::basic(paint, Paint::None, 0.0));
            let effects = if on_fill { &mut n.appearance.fill_mut().unwrap().effects } else { &mut n.appearance.effects };
            effects.push(fx("stylize.feather"));
            d.insert(Some(d.layers[0].id), 0, n).unwrap();
            let (svg, warnings) = vectorcraft_svg::export_with_report(&d, &ExportOptions::default());
            let warning = "pattern fills with more tiles than a fill places are written as one color";
            assert_eq!(warnings.iter().any(|w| w == warning), refused, "{warnings:?}");
            let halo = blurred && !refused;
            // The Feather of the object starts at its outline instead.
            assert_eq!(svg.contains(r#"result="shape""#), !(halo && on_fill), "{on_fill}: {svg}");
            assert_eq!(svg.contains("data-vc-outlined"), halo && !on_fill, "{on_fill}: {svg}");
        }
    }
}

#[test]
fn feather_and_inner_glow_see_blur_in_drawn_brush_art() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    let fx = |id: &str, params| Effect { id: id.into(), params, visible: true };
    for on_stroke in [false, true] {
        for blurred in [false, true] {
            let mut d = Document::new(200.0, 120.0);
            let mut tile = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
            tile.appearance.fill_mut().unwrap().opacity = 0.4;
            if blurred {
                tile.appearance.effects.push(fx("blur.gaussian", json!({"radius": 8.0})));
            }
            let brush = Brush { name: "Stamp".into(), kind: BrushKind::Scatter(Scatter { art: tile, ..Default::default() }) };
            vectorcraft_brush::store(&mut d, &[brush]);
            let path = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_svg("M50 60H150").unwrap());
            let mut n = Node::path(d.alloc_id(), path, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0));
            n.appearance.stroke_mut().unwrap().brush = Some("Stamp".into());
            let id = n.id;
            d.insert(Some(d.layers[0].id), 0, n).unwrap();
            for effect in [fx("stylize.feather", json!({"radius": 8.0})), fx("stylize.innerGlow", json!({"blur": 8.0}))] {
                let n = d.node_mut(id).unwrap();
                let target = if on_stroke { &mut n.appearance.stroke_mut().unwrap().effects } else { &mut n.appearance.effects };
                let feather = effect.id == "stylize.feather";
                *target = vec![effect];
                let svg = export(&d, &ExportOptions::default());
                if feather {
                    assert_eq!(svg.contains(r#"result="shape""#), !blurred, "{on_stroke}: {svg}");
                } else {
                    assert_eq!(glow_gains(&svg), if blurred { &[][..] } else { &["255"][..] }, "{on_stroke}: {svg}");
                }
            }
        }
    }
}

#[test]
fn an_inner_glow_uses_only_the_drawn_brush_tiles() {
    use vectorcraft_brush::{Brush, BrushKind, PatternBrush};
    for closed in [true, false] {
        let mut d = Document::new(200.0, 120.0);
        let side = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let mut start = side.clone();
        start.id = d.alloc_id();
        start.appearance.fill_mut().unwrap().opacity = 0.4;
        let brush = Brush { name: "Tiles".into(), kind: BrushKind::Pattern(PatternBrush { side, start: Some(start), ..Default::default() }) };
        vectorcraft_brush::store(&mut d, &[brush]);
        let path = if closed { "M50 40H150V80H50Z" } else { "M50 60H150" };
        let path = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_svg(path).unwrap());
        let mut n = Node::path(d.alloc_id(), path, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0));
        n.appearance.stroke_mut().unwrap().brush = Some("Tiles".into());
        n.appearance.effects.push(Effect { id: "stylize.innerGlow".into(), params: json!({"blur": 8.0}), visible: true });
        let id = n.id;
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        for on_stroke in [false, true] {
            if on_stroke {
                let n = d.node_mut(id).unwrap();
                let effects = std::mem::take(&mut n.appearance.effects);
                n.appearance.stroke_mut().unwrap().effects = effects;
            }
            let svg = export(&d, &ExportOptions::default());
            let gains = glow_gains(&svg);
            if closed {
                assert!(gains.is_empty(), "{on_stroke}: {svg}");
            } else {
                assert_eq!(gains, ["255"], "{on_stroke}: {svg}");
            }
        }
    }
}

/// A Feather on an object with a shadow or an Outer Glow in its art starts at the outline of the object.
#[test]
fn a_feather_over_a_shadow_or_outer_glow_in_the_art_starts_at_the_outline() {
    let fx = |id: &str, params| Effect { id: id.into(), params, visible: true };
    let halos = [75.0, 0.0].into_iter().flat_map(|opacity| {
        let shadow = fx("stylize.dropShadow", json!({"blur": 4.0, "x": 8.0, "opacity": opacity}));
        [(opacity, shadow), (opacity, fx("stylize.outerGlow", json!({"blur": 4.0, "opacity": opacity})))]
    });
    for (opacity, halo) in halos {
        for where_ in ["object", "fill", "stroke", "member"] {
            let mut d = Document::new(200.0, 120.0);
            let mut n = Node::path(
                d.alloc_id(),
                shapes::rectangle(Rect::new(50.0, 30.0, 150.0, 90.0)),
                Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 2.0),
            );
            // A stroke past the path has the Feather start at the path instead.
            n.appearance.stroke_mut().unwrap().align = vectorcraft_doc::StrokeAlign::Inside;
            match where_ {
                "fill" => n.appearance.fill_mut().unwrap().effects.push(halo.clone()),
                "stroke" => n.appearance.stroke_mut().unwrap().effects.push(halo.clone()),
                "member" => {
                    n.appearance.effects.push(halo.clone());
                    n = Node::group(d.alloc_id(), vec![Arc::new(n)]);
                }
                _ => n.appearance.effects.push(halo.clone()),
            }
            n.appearance.effects.push(fx("stylize.feather", json!({"radius": 8.0})));
            d.insert(Some(d.layers[0].id), 0, n).unwrap();
            let svg = export(&d, &ExportOptions::default());
            // After the object's own shadow or glow, the Feather fades the outline of all that it painted.
            // One at zero opacity paints nothing.
            let outlined = where_ != "object" && opacity > 0.0;
            assert_eq!(svg.contains("data-vc-outlined"), outlined, "{where_}, {opacity}: {svg}");
            assert!(svg.contains(r#"result="shape""#), "{where_}, {opacity}: {svg}");
        }
    }
}

/// A blur in an inline graphic counts as one in the type that holds it: a Feather on the type starts at
/// its outline, as over any other blur in its object, and not when the graphic has none.
#[test]
fn a_feather_on_type_sees_the_blur_of_its_inline_graphics() {
    use vectorcraft_doc::{CharStyle, InlineArt, NodeId, Symbol, TextObject, TextRun};
    let written = |blur: f64| {
        let mut d = Document::new(200.0, 120.0);
        let shape = shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0));
        let mut art = Node::path(NodeId(1), shape, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        art.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({ "radius": blur }), visible: true });
        d.symbols.push(Symbol { dynamic: false, name: "Soft".into(), art: Arc::new(art) });
        let mut t = TextObject::point(Point::new(20.0, 80.0), "I", CharStyle { size: 40.0, ..Default::default() });
        t.runs.push(TextRun { text: vectorcraft_doc::text::INLINE_CHAR.to_string(), inline: Some(InlineArt::new("Soft")), ..t.runs[0].clone() });
        let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        n.appearance.effects.push(Effect { id: "stylize.feather".into(), params: json!({"radius": 8.0}), visible: true });
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        export(&d, &ExportOptions::default())
    };
    let (sharp, blurred) = (written(0.0), written(8.0));
    assert!(!sharp.contains("data-vc-outlined"), "the silhouette of the type: {sharp}");
    assert!(blurred.contains("data-vc-outlined"), "the blur's halo isn't made solid: {blurred}");
}

/// A Feather fades to nothing at the object's outline and an Inner Glow from the edge is strongest
/// there, in the file as on the canvas.
#[test]
fn exported_feathers_and_inner_glows_fade_as_the_canvas_draws_them() {
    let fx = |id: &str, p: serde_json::Value| Effect { id: id.into(), params: p, visible: true };
    let feather = |radius: f64| fx("stylize.feather", json!({ "radius": radius }));
    let glow = fx("stylize.innerGlow", json!({"blur": 20.0, "color": "#ffff00", "opacity": 100.0, "mode": "normal", "source": "edge"}));
    let blur = |radius: f64| fx("blur.gaussian", json!({ "radius": radius }));
    // The square's width, its fill's opacity and its effects.
    let cases = [
        ("a feather", 80.0, 1.0, vec![feather(20.0)]),
        ("a feather on a faint fill", 80.0, 0.3, vec![feather(20.0)]),
        ("a feather on a blurred faint fill", 80.0, 0.3, vec![blur(4.0), feather(20.0)]),
        ("a feather on a blur as wide", 80.0, 1.0, vec![blur(8.0), feather(8.0)]),
        ("a feather on a blur between two of radius 0", 80.0, 1.0, vec![blur(0.0), blur(8.0), blur(0.0), feather(8.0)]),
        ("a feather on a wider blur of narrow art", 20.0, 1.0, vec![blur(40.0), feather(5.0)]),
        ("an inner glow", 80.0, 1.0, vec![glow]),
        // Narrow art fades out more than on the canvas, but not whole.
        ("a feather as wide as its object", 10.0, 1.0, vec![feather(10.0)]),
    ];
    let far: Vec<_> = cases.into_iter().filter_map(|(what, width, opacity, effects)| far_from_canvas(what, width, opacity, effects)).collect();
    assert_eq!(far, Vec::<String>::new());
}

/// Each effect works on what the effects listed before it paint, in the file as on the canvas.
#[test]
fn exported_effects_draw_in_the_listed_order_as_on_the_canvas() {
    let fx = |id: &str, p: serde_json::Value| Effect { id: id.into(), params: p, visible: true };
    let feather = || fx("stylize.feather", json!({"radius": 8.0}));
    let blur = || fx("blur.gaussian", json!({"radius": 8.0}));
    let shadow = || fx("stylize.dropShadow", json!({"x": 12.0, "y": 0.0, "blur": 4.0, "opacity": 100.0, "color": "#ff0000", "mode": "normal"}));
    let outer = || fx("stylize.outerGlow", json!({"blur": 8.0, "opacity": 100.0, "color": "#ff0000", "mode": "normal"}));
    let inner = || fx("stylize.innerGlow", json!({"blur": 8.0, "opacity": 100.0, "color": "#ffff00", "mode": "normal", "source": "edge"}));
    let cases = [
        ("shadow, feather", vec![shadow(), feather()]),
        ("feather, shadow", vec![feather(), shadow()]),
        ("outer glow, feather", vec![outer(), feather()]),
        ("feather, outer glow", vec![feather(), outer()]),
        ("inner glow, feather", vec![inner(), feather()]),
        ("feather, inner glow", vec![feather(), inner()]),
        ("feather, feather", vec![feather(), feather()]),
        ("shadow, blur", vec![shadow(), blur()]),
        ("blur, shadow", vec![blur(), shadow()]),
        ("outer glow, blur", vec![outer(), blur()]),
        ("blur, outer glow", vec![blur(), outer()]),
        ("inner glow, blur", vec![inner(), blur()]),
        ("blur, inner glow", vec![blur(), inner()]),
        ("shadow, inner glow", vec![shadow(), inner()]),
        ("inner glow, shadow", vec![inner(), shadow()]),
        ("shadow, blur, feather", vec![shadow(), blur(), feather()]),
    ];
    let far = |(what, effects): (&str, Vec<Effect>)| {
        [1.0, 0.5].into_iter().filter_map(move |opacity| far_from_canvas(what, 80.0, opacity, effects.clone())).collect::<Vec<_>>()
    };
    assert_eq!(cases.into_iter().flat_map(far).collect::<Vec<_>>(), Vec::<String>::new());
}

/// Where a square `width` points wide, with `effects` and a fill of `opacity`, looks furthest apart on
/// the canvas and in the exported file along a line across it, when a channel is off by more than 25.
fn far_from_canvas(what: &str, width: f64, opacity: f32, effects: Vec<Effect>) -> Option<String> {
    let mut d = Document::new(200.0, 120.0);
    let mut n = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(50.0, 20.0, 50.0 + width, 100.0)),
        Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 0.5)), Paint::None, 0.0),
    );
    n.appearance.fill_mut().unwrap().opacity = opacity;
    n.appearance.effects = effects;
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    // Four pixels to a point: at one, the small blurs of a narrow fade are too coarse to compare.
    let scale = 4.0;
    let canvas = render_region(&d, d.artboards[0].rect, scale);
    let exported = resvg_render_at(&export(&d, &ExportOptions::default()), canvas.width, canvas.height, scale as f32);
    let apart = |x| {
        let (c, e) = (canvas.over_white(x, 240), exported.over_white(x, 240));
        let most = c.iter().zip(e).map(|(c, e)| c.abs_diff(e)).max().unwrap();
        (most, x, c, e)
    };
    let (most, x, c, e) = (100..640).map(apart).max_by_key(|(most, ..)| *most).unwrap();
    assert!((100..640).any(|x| canvas.over_white(x, 240) != [255; 3]), "{what}: the art is drawn");
    (most > 25).then(|| format!("{what}, fill {opacity}, {} pt: canvas {c:?}, file {e:?}", f64::from(x) / scale))
}

#[test]
fn a_drop_shadow_with_darkness_exports_as_the_canvas_draws_it() {
    let mut d = Document::new(200.0, 120.0);
    let mut n = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(40.0, 20.0, 100.0, 70.0)),
        Appearance::basic(Paint::solid(Color::rgb(0.8, 0.4, 0.2)), Paint::None, 0.0),
    );
    let shadow = json!({"x": 30.0, "y": 30.0, "blur": 0.0, "opacity": 100.0, "mode": "normal", "shade": "darkness", "darkness": 25.0});
    n.appearance.effects = vec![Effect { id: "stylize.dropShadow".into(), params: shadow, visible: true }];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let svg = export(&d, &ExportOptions::default());
    let (canvas, exported) = (render_artboard(&d), resvg_render(&svg, 200, 120));
    // An intermediate color distinguishes subtraction from proportional darkening.
    for img in [&canvas, &exported] {
        let [r, g, b] = img.over_white(115, 90);
        assert!(r.abs_diff(140) <= 2 && g.abs_diff(38) <= 2 && b <= 2, "{:?}", [r, g, b]);
    }
    assert_similar(&canvas, &exported, 40.0, 0.02);
}

#[test]
fn an_exported_outer_glow_round_faint_art_draws_as_the_canvas_does() {
    // GUARDS: the export's glow blurs a solid silhouette like the renderer, not the art's faint alpha.
    let mut d = Document::new(200.0, 120.0);
    let mut n = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(70.0, 40.0, 130.0, 80.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    n.appearance.fill_mut().unwrap().opacity = 0.2;
    n.appearance.effects = vec![Effect {
        id: "stylize.outerGlow".into(),
        params: json!({"blur": 12.0, "color": "#ff0000", "opacity": 100.0, "mode": "normal"}),
        visible: true,
    }];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let svg = export(&d, &ExportOptions::default());
    assert_similar(&render_artboard(&d), &resvg_render(&svg, 200, 120), 40.0, 0.02);
}

#[test]
fn exported_inner_glows_follow_the_shape_of_translucent_fill() {
    for (source, opacity) in [("edge", 0.5), ("center", 0.5), ("edge", 1.0), ("center", 1.0)] {
        for on_fill in [false, true] {
            let mut d = Document::new(200.0, 120.0);
            let mut n = Node::path(
                d.alloc_id(),
                shapes::rectangle(Rect::new(50.0, 20.0, 150.0, 100.0)),
                Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0),
            );
            let effect = Effect {
                id: "stylize.innerGlow".into(),
                params: json!({"blur": 12.0, "color": "#ffff00", "opacity": 100.0, "mode": "normal", "source": source}),
                visible: true,
            };
            let fill = n.appearance.fill_mut().unwrap();
            fill.opacity = opacity;
            if on_fill {
                fill.effects.push(effect.clone());
            } else {
                n.appearance.effects.push(effect.clone());
            }
            let l = d.layers[0].id;
            d.insert(Some(l), 0, n).unwrap();
            let out = export(&d, &ExportOptions::default());
            let canvas = render_artboard(&d);
            let exported = resvg_render(&out, 200, 120);
            for (name, img) in [("canvas", &canvas), ("SVG", &exported)] {
                let blue = img.over_white(100, 60)[2];
                let edge = img.over_white(51, 60)[2];
                if source == "edge" {
                    assert!(blue > 245, "{name}, {source}, fill {opacity}, row {on_fill}: glow tints the interior: {blue}");
                    assert!(edge.saturating_add(10) < blue, "{name}, {source}, fill {opacity}, row {on_fill}: no glow at the edge: {edge}");
                } else {
                    assert!(blue < 10, "{name}, {source}, fill {opacity}, row {on_fill}: weak center glow: {blue}");
                    assert!(edge > blue.saturating_add(10), "{name}, {source}, fill {opacity}, row {on_fill}: no falloff at the edge: {edge}");
                }
                assert_eq!(img.over_white(20, 60), [255; 3], "{name}, {source}, fill {opacity}: outside the shape");
            }
            if !on_fill {
                let (back, w) = import_with_report(&out).unwrap();
                assert!(w.is_empty(), "{w:?}");
                assert_eq!(vectorcraft_effects::raster_effects(&effects(&back)), vectorcraft_effects::raster_effects(&[effect]));
            }
        }
    }
}

/// An Inner Glow filter as earlier versions wrote it, and as it is written over opaque art. With a second
/// clip, which fades the soft edges of the glow once more, it stays the SVG filter it is. So does one
/// over translucent art, where the canvas's glow follows the outline.
#[test]
fn an_older_exports_inner_glow_filter_reopens_live() {
    let written = r##"<defs><filter id="f" color-interpolation-filters="sRGB"><feComponentTransfer in="SourceAlpha"><feFuncA type="table" tableValues="1 0"/></feComponentTransfer><feGaussianBlur stdDeviation="3" result="glow"/><feFlood flood-color="#ffff00" flood-opacity="0.6"/><feComposite in2="glow" operator="in"/><feComposite in2="SourceAlpha" operator="in" result="paint"/><feMerge><feMergeNode in="SourceGraphic"/><feMergeNode in="paint"/></feMerge></filter></defs><rect x="50" y="30" width="60" height="60" fill="#08f" fill-opacity="0.4" filter="url(#f)"/>"##;
    let clip = r#"<feComposite in2="SourceAlpha" operator="in" result="paint"/>"#;
    let twice = written.replace(clip, &format!(r#"<feComposite in2="SourceAlpha" operator="in"/>{clip}"#));
    assert_ne!(twice, written);
    let grown = written.replace(
        r#"<feComponentTransfer in="SourceAlpha">"#,
        r#"<feMorphology in="SourceAlpha" operator="dilate" radius="0.25"/><feComponentTransfer>"#,
    );
    assert_ne!(grown, written);
    let opaque = |body: &str| body.replace(r#" fill-opacity="0.4""#, "");
    assert_ne!(opaque(written), written);
    for (body, id) in
        [(opaque(written), "stylize.innerGlow"), (opaque(&twice), "svg.filter"), (opaque(&grown), "svg.filter"), (written.to_string(), "svg.filter")]
    {
        let (d, warnings) = open(&body);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(effect_ids(&d), [id], "{body}");
    }
    // An SVG image can't keep the filter.
    let (d, warnings) = open(&as_image(&svg(written)));
    assert!(matches!(warnings.as_slice(), [w] if w.contains("approximated")), "{warnings:?}");
    assert_eq!(effect_ids(&d), ["stylize.innerGlow"]);
}

/// An Inner Glow from the edge that follows the alpha of the art, made solid first when `solid`, and a
/// Feather that follows the raw alpha.
fn inside_effects() -> [(&'static str, String); 3] {
    let glow = |solid: &str, alpha: &str| {
        format!(
            r##"<filter id="f" color-interpolation-filters="sRGB">{solid}<feComponentTransfer in="{alpha}"><feFuncA type="table" tableValues="1 0"/></feComponentTransfer><feGaussianBlur stdDeviation="4" result="glow"/><feFlood flood-color="#ffff00"/><feComposite in2="glow" operator="in"/><feComposite in2="{alpha}" operator="in" result="paint"/><feMerge><feMergeNode in="SourceGraphic"/><feMergeNode in="paint"/></feMerge></filter>"##
        )
    };
    let solid = r#"<feComponentTransfer in="SourceAlpha" result="solid"><feFuncA type="linear" slope="255"/></feComponentTransfer>"#;
    let feather = r#"<filter id="f" color-interpolation-filters="sRGB"><feGaussianBlur in="SourceAlpha" stdDeviation="4" result="soft"/><feComposite in="SourceGraphic" in2="soft" operator="in"/><feComposite in2="SourceAlpha" operator="in"/></filter>"#;
    [("raw glow", glow("", "SourceAlpha")), ("solid glow", glow(solid, "solid")), ("raw feather", feather.to_string())]
}

/// On the canvas an Inner Glow and a Feather follow the outline of art, whatever its opacity, so a filter that
/// follows the raw alpha of a translucent fill stays a filter and draws as in the file.
#[test]
fn effects_inside_a_translucent_fill_draw_as_in_the_file() {
    for ((what, filter), ids) in inside_effects().iter().zip([
        ["stylize.innerGlow", "svg.filter"],
        ["stylize.innerGlow", "stylize.innerGlow"],
        ["stylize.feather", "svg.filter"],
    ]) {
        for (opacity, id) in [1.0, 0.5].into_iter().zip(ids) {
            let source = svg(&format!(
                r##"<defs>{filter}</defs><rect x="50" y="20" width="80" height="80" fill="#0000ff" fill-opacity="{opacity}" filter="url(#f)"/>"##
            ));
            let (d, warnings) = import_with_report(&source).unwrap();
            assert!(warnings.is_empty(), "{warnings:?}");
            assert_eq!(effect_ids(&d), [id], "{what}, fill {opacity}");
            let (canvas, reference) = (render_artboard(&d), resvg_render(&source, 200, 120));
            // The middle, which a glow from the edge of the outline and its Feather leave as it is.
            let (got, want) = (canvas.over_white(90, 60), reference.over_white(90, 60));
            assert!(largest_difference(got, want) <= 16, "{what}, fill {opacity}: {got:?}, want {want:?}");
        }
    }
}

/// Raw Inner Glow follows image alpha. Feather follows the painted edge. A gray mask can fade
/// the art even when the image in the mask is opaque.
#[test]
fn effects_inside_other_art_open_live_where_the_canvas_draws_them() {
    use image::ImageEncoder as _;

    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png).write_image(&[0, 136, 255, 128].repeat(60 * 60), 60, 60, image::ExtendedColorType::Rgba8).unwrap();
    let png = format!(r#"<image x="50" y="30" width="60" height="60" href="data:image/png;base64,{}"/>"#, vectorcraft_svg::base64_encode(&png));
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut jpeg).encode(&[128; 60 * 60], 60, 60, image::ExtendedColorType::L8).unwrap();
    let jpeg = format!(r#"<image x="50" y="30" width="60" height="60" href="data:image/jpeg;base64,{}"/>"#, vectorcraft_svg::base64_encode(&jpeg));
    let rect = r#"<rect x="50" y="30" width="60" height="60"/>"#;
    let faint = r#"<rect x="50" y="30" width="60" height="60" fill-opacity="0.5"/>"#;
    let shadow = r#"<filter id="own"><feDropShadow dx="4" dy="4" stdDeviation="2"/></filter>"#;
    let mask = |art: &str| {
        format!(
            r#"<mask id="m" mask-type="luminance" maskUnits="userSpaceOnUse" x="0" y="0" width="200" height="120"><rect width="200" height="120" fill="white"/>{art}</mask><g mask="url(#m)">{rect}</g>"#
        )
    };
    let circle = |paint: &str| format!(r#"<circle cx="80" cy="60" r="20" fill="{paint}"/>"#);
    let pattern = |opacity: f32| {
        format!(
            r#"<pattern id="p" patternUnits="userSpaceOnUse" width="10" height="10"><rect width="10" height="10" fill-opacity="{opacity}"/></pattern><rect x="50" y="30" width="60" height="60" fill="url(#p)"/>"#
        )
    };
    for (what, body, live) in [
        ("a raster image", png.clone(), [true, false, false]),
        ("a raster image in a faint group", format!(r#"<g opacity="0.5">{png}</g>"#), [false, true, false]),
        ("a raster image in a group", format!("{png}{rect}"), [true, true, false]),
        ("a member with a shadow", format!(r#"{shadow}{faint}<g filter="url(#own)">{rect}</g>"#), [true, true, true]),
        ("an opaque pattern", pattern(1.0), [true; 3]),
        ("a faint pattern", pattern(0.5), [false, true, false]),
        ("a black and white mask", mask(&circle("black")), [true; 3]),
        ("a gray mask", mask(&circle("gray")), [false, true, false]),
        (
            "a blurred gray mask",
            format!(
                r#"<filter id="b"><feGaussianBlur stdDeviation="2"/></filter>{}"#,
                mask(r#"<circle cx="80" cy="60" r="20" fill="gray" filter="url(#b)"/>"#)
            ),
            [false, true, false],
        ),
        ("a JPEG in a luminance mask", mask(&jpeg), [false, true, false]),
        ("a faint member", format!(r#"{rect}<g opacity="0.5">{rect}</g>"#), [false, true, false]),
        ("a clear member", format!(r#"{rect}<g opacity="0">{rect}</g>"#), [true; 3]),
        ("a faint member in an SVG image", format!("{rect}{}", as_image(&svg(faint))), [false, true, false]),
    ] {
        let effects = ["stylize.innerGlow", "stylize.innerGlow", "stylize.feather"];
        for (((effect, filter), id), live) in inside_effects().into_iter().zip(effects).zip(live) {
            let (d, warnings) = open(&format!(r#"<defs>{filter}</defs><g filter="url(#f)">{body}</g>"#));
            assert!(warnings.is_empty(), "{what}, {effect}: {warnings:?}");
            let ids = effect_ids(&d);
            let found = ["svg.filter", id].map(|id| ids.iter().filter(|found| *found == id).count());
            assert_eq!(found, if live { [0, 1] } else { [1, 0] }, "{what}, {effect}: {ids:?}");
        }
    }
    let [_, (_, solid), _] = inside_effects();
    for (gain, id) in
        [("NaN", "svg.filter"), ("1e100", "svg.filter"), ("2", "svg.filter"), ("255.000001", "svg.filter"), ("255", "stylize.innerGlow")]
    {
        let filter = solid.replacen("<filter ", &format!(r#"<filter data-vc-glow-gain="{gain}" "#), 1);
        let (d, warnings) = open(&format!(r#"<defs>{filter}</defs><g filter="url(#f)">{png}</g>"#));
        assert!(warnings.is_empty(), "{gain}: {warnings:?}");
        assert_eq!(effect_ids(&d), [id], "{gain}");
    }
}

/// After a blur, Inner Glow follows the painted alpha and Feather follows the painted edge.
#[test]
fn an_inner_glow_after_a_blur_opens_live_only_with_the_raw_alpha() {
    let [(_, raw), (_, solid), (_, feather)] = inside_effects();
    for (filter, expected) in
        [(raw, ["blur.gaussian", "stylize.innerGlow"]), (solid, ["svg.filter", "svg.filter"]), (feather, ["svg.filter", "svg.filter"])]
    {
        let (d, warnings) = open(&format!(
            r#"<defs><filter id="b" filterUnits="userSpaceOnUse" x="0" y="0" width="200" height="120"><feGaussianBlur stdDeviation="3"/></filter>{filter}</defs>
            <rect x="50" y="30" width="60" height="60" fill-opacity="0.5" filter="url(#b) url(#f)"/>"#
        ));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(effect_ids(&d), expected, "{filter}");
    }
}

/// A list can mix CSS functions with `url()` filters (<https://www.w3.org/TR/filter-effects-1/#FilterProperty>).
/// Where a `<filter>` has no live effect, it is kept and the functions around it are live effects, in order.
#[test]
fn css_functions_in_a_list_with_a_kept_filter_are_live() {
    let hue = r#"color-interpolation-filters="sRGB"><feColorMatrix type="hueRotate" values="120"/></filter>"#;
    let whole = r#"filterUnits="userSpaceOnUse" x="0" y="0" width="200" height="120""#;
    let defs =
        format!(r#"<defs><filter id="s" {whole} {hue}<filter id="box" {hue}<filter id="units" primitiveUnits="objectBoundingBox" {hue}</defs>"#);
    // resvg cuts a function's shadow, so the reference draws it with a filter.
    let cast = format!(
        r#"<filter id="cast" {whole} color-interpolation-filters="sRGB"><feDropShadow dx="60" dy="0" stdDeviation="1" flood-color="red"/></filter>"#
    );
    let rect = |filter: &str| format!(r#"<rect x="30" y="30" width="40" height="60" fill="red" style="filter:{filter}"/>"#);
    let nested = |first: &str, then: &str| format!(r#"<g style="filter:{then}">{}</g>"#, rect(first));
    let shadow = "drop-shadow(60px 0 1px red)";
    for (first, then, expected) in [
        (shadow, "url(#s)", ["stylize.dropShadow", "svg.filter"]),
        ("url(#s)", shadow, ["svg.filter", "stylize.dropShadow"]),
        ("blur(2px)", "url(#s)", ["blur.gaussian", "svg.filter"]),
        // The region is measured against the art, not the shadow, which it cuts off.
        (shadow, "url(#box)", ["stylize.dropShadow", "svg.filter"]),
    ] {
        let (d, warnings) = open(&format!("{defs}{}", rect(&format!("{first} {then}"))));
        assert!(warnings.is_empty(), "{warnings:?}");
        let ids: Vec<String> = effects(&d).into_iter().map(|e| e.id).collect();
        assert_eq!(ids, expected, "{first} {then}");
        // The matrix turns red to green, so the color of the shadow tells which of the two ran first.
        let reference = svg(&format!("{defs}{cast}{}", nested(first, then).replace(shadow, "url(#cast)")));
        let (canvas, reference) = (render_artboard(&d), resvg_render(&reference, 200, 120));
        for x in [50, 110] {
            let (got, want) = (canvas.over_white(x, 60), reference.over_white(x, 60));
            assert!(largest_difference(got, want) <= 16, "{first} {then} at {x}: {got:?}, want {want:?}");
        }
    }
    // A filter with a primitive like that of a function is not taken for it: the numbers, the region or the
    // color space differ.
    let as_wide = r#"x="-0.5" y="-0.5" width="2" height="2""#;
    let same = r#"<feDropShadow result="result" dx="60" dy="0" stdDeviation="1" flood-color="red"/>"#;
    for other in [
        r#"<filter id="other"><feDropShadow result="result" dx="-20" dy="0" stdDeviation="1"/></filter>"#.to_string(),
        r#"<filter id="other" primitiveUnits="objectBoundingBox"><feDropShadow result="result" dx="-0.2" dy="0" stdDeviation="0.01"/></filter>"#
            .into(),
        r#"<filter id="other"><feDropShadow class="tint" result="result" dx="-20" dy="0" stdDeviation="1"/></filter>"#.into(),
        format!(r#"<filter id="other" color-interpolation-filters="sRGB">{same}</filter>"#),
        format!(r#"<filter id="other" {as_wide}>{same}</filter>"#),
    ] {
        let (d, warnings) = open(&format!("{defs}{other}{}", rect(&format!("{shadow} url(#s)"))));
        assert!(warnings.is_empty(), "{other}: {warnings:?}");
        assert_eq!(effect_ids(&d), ["stylize.dropShadow", "svg.filter"], "{other}");
    }
    // A style of the document can give this one the numbers of the function.
    let other = format!(r#"<filter id="other" {as_wide}><feDropShadow class="tint" result="result" dx="-20" dy="0" stdDeviation="1"/></filter>"#);
    let (d, warnings) = open(&format!("{defs}{other}{}", rect(&format!("{shadow} url(#s)"))));
    assert!(matches!(warnings.as_slice(), [w] if w.contains("isn't supported")), "{warnings:?}");
    assert!(effect_ids(&d).is_empty());
    // A later filter uses the original bounds in both kinds of list.
    let moved = r#"<filter id="moved" filterUnits="userSpaceOnUse" x="0" y="0" width="200" height="120"><feOffset dx="60"/></filter>"#;
    for (list, expected) in [
        ("url(#moved) url(#box)", ["svg.filter", "svg.filter"].as_slice()),
        ("url(#moved) url(#box) blur(1px)", ["svg.filter", "svg.filter", "blur.gaussian"].as_slice()),
    ] {
        let (d, warnings) = open(&format!("{defs}{moved}{}", rect(list)));
        assert!(warnings.is_empty(), "{list}: {warnings:?}");
        assert_eq!(effects(&d).iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), expected, "{list}");
        assert_eq!(render_artboard(&d).over_white(110, 60), [255; 3], "{list} cuts off the moved art");
    }
    // An unsupported mixed list is left out with a warning.
    let masked =
        format!(r#"<mask id="m" mask-type="alpha">{}</mask><rect width="200" height="120" mask="url(#m)"/>"#, rect(&format!("{shadow} url(#s)")));
    for body in [format!(r#"<g transform="scale(2 1)">{}</g>"#, rect("blur(2px) url(#s)")), rect("blur(2px) url(#units)"), masked] {
        let (d, warnings) = open(&format!("{defs}{body}"));
        assert!(matches!(warnings.as_slice(), [w] if w.contains("isn't supported")), "{body}: {warnings:?}");
        assert_eq!(effect_ids(&d), Vec::<String>::new(), "{body}");
        assert_eq!(filters_in_masks(&d), 0, "{body}");
    }
}

/// A filter element with a namespace prefix gets its region as resolved too, the first in a list and a later one.
#[test]
fn a_kept_filter_with_a_namespace_prefix_uses_the_viewport() {
    let filter = r#"<svg:filter xmlns:svg="http://www.w3.org/2000/svg" id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="50%"><svg:feColorMatrix type="hueRotate" values="120"/></svg:filter>"#;
    for (list, expected) in [
        ("url(#f)", ["svg.filter"].as_slice()),
        ("url(#f) blur(2px)", ["svg.filter", "blur.gaussian"].as_slice()),
        ("blur(2px) url(#f)", ["blur.gaussian", "svg.filter"].as_slice()),
    ] {
        let (d, warnings) = open(&format!(r#"<defs>{filter}</defs><rect x="60" y="30" width="100" height="60" fill="red" filter="{list}"/>"#));
        assert!(warnings.is_empty(), "{list}: {warnings:?}");
        let fx = effects(&d);
        assert_eq!(fx.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), expected, "{list}");
        let kept: Vec<_> = fx.iter().filter_map(|e| e.params["xml"].as_str()).collect();
        assert!(
            matches!(kept.as_slice(), [xml] if xml.starts_with("<svg:filter ") && xml.contains(r#"width="100""#) && !xml.contains('%')),
            "{list}: {kept:?}"
        );
    }
}

/// The region of the first filter is written as resolved when a side is a percentage, has a unit or is left out.
#[test]
fn the_first_kept_filter_uses_the_viewport_for_percentages() {
    for region in [r#"x="0" y="0" width="50%" height="100%""#, r#"x="0" y="0" width="100px" height="120px""#, r#"x="0" y="0" width="100""#] {
        let filter = format!(
            r#"<filter id="f" filterUnits="userSpaceOnUse" {region} color-interpolation-filters="sRGB"><feColorMatrix type="hueRotate" values="120"/></filter>"#
        );
        for tail in ["", " blur(2px)"] {
            let (d, warnings) =
                open(&format!(r#"<defs>{filter}</defs><rect x="60" y="30" width="100" height="60" fill="red" filter="url(#f){tail}"/>"#));
            assert!(warnings.is_empty(), "{region}{tail}: {warnings:?}");
            let fx = effects(&d);
            let expected = if tail.is_empty() { ["svg.filter"].as_slice() } else { ["svg.filter", "blur.gaussian"].as_slice() };
            assert_eq!(fx.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), expected, "{region}{tail}");
            let xml = fx[0].params["xml"].as_str().unwrap();
            assert!(xml.contains(r#"width="100""#) && xml.contains(" height=\"") && !xml.contains('%'), "{xml}");
            let canvas = render_artboard(&d);
            assert!(canvas.over_white(90, 60)[0] < 200, "{region}{tail} keeps paint left of x = 100");
            let outside = if tail.is_empty() { 100 } else { 115 };
            assert_eq!(canvas.over_white(outside, 60), [255; 3], "{region}{tail} cuts the rectangle");
        }
    }
}

/// A side of a primitive's subregion that has a unit is written as resolved against the viewport of the element,
/// and the filter's region stays as written.
#[test]
fn a_kept_filter_uses_the_viewport_for_percentages_in_a_subregion() {
    let filter = r#"<filter id="f" color-interpolation-filters="sRGB"><feColorMatrix x="0" y="0%" width="50%" height="100" type="hueRotate" values="120"/></filter>"#;
    let rect = |at: &str| format!(r#"<rect {at} fill="red" filter="url(#f)"/>"#);
    let nested = format!(r#"<svg width="200" height="120" viewBox="0 0 100 60">{}</svg>"#, rect(r#"x="30" y="15" width="50" height="30""#));
    for (shape, width) in [(rect(r#"x="60" y="30" width="100" height="60""#), "100"), (nested, "50")] {
        let (d, warnings) = open(&format!("<defs>{filter}</defs>{shape}"));
        assert!(warnings.is_empty(), "{shape}: {warnings:?}");
        let fx: Vec<_> = art(&d).into_iter().flat_map(|n| &n.appearance.effects).collect();
        let [e] = fx.as_slice() else { panic!("{shape}: {fx:?}") };
        let xml = e.params["xml"].as_str().unwrap();
        assert!(xml.contains(&format!(r#"x="0" y="0" width="{width}" height="100""#)) && !xml.contains("filterUnits"), "{xml}");
        let canvas = render_artboard(&d);
        assert!(canvas.over_white(90, 60)[0] < 200, "{shape} keeps paint left of x = 100");
        assert_eq!(canvas.over_white(110, 60), [255; 3], "{shape} is cut");
    }
    // The width of this flood is lost in rounding beside its x, so it paints nothing.
    for (width, opacity) in [("0.0000000001px", "1"), ("0.0000000001px", "0"), ("0.0000000001%", "0")] {
        let thin = format!(r#"<feFlood x="100" y="0" width="{width}" height="50" flood-opacity="{opacity}" result="thin"/>"#);
        let turned = r#"<feColorMatrix in="SourceGraphic" type="hueRotate" values="120" result="art"/>"#;
        let merged = |primitives: &str, art: &str| {
            let filter = format!(r#"<filter id="f">{primitives}<feMerge><feMergeNode in="{art}"/><feMergeNode in="thin"/></feMerge></filter>"#);
            open(&format!("<defs>{filter}</defs>{}", rect(r#"x="60" y="30" width="100" height="60""#)))
        };
        let (d, warnings) = merged(&format!("{thin}{turned}"), "art");
        assert!(warnings.is_empty(), "{warnings:?}");
        let kept: Vec<_> = art(&d).into_iter().flat_map(|n| &n.appearance.effects).map(|e| e.params["xml"].as_str().unwrap()).collect();
        assert!(matches!(kept.as_slice(), [xml] if xml.contains(r#"width="0" height="50""#)), "{width}, {opacity}: {kept:?}");
        let canvas = render_artboard(&d);
        let (beside, over) = (canvas.over_white(80, 40), canvas.over_white(130, 40));
        assert!(beside == over && over[0] < 200 && over[1] > 0, "{width}, {opacity}: the flood paints nothing: {beside:?}, {over:?}");
        // Merged with the art alone, it leaves the art as it is, which opens without an effect.
        let (d, warnings) = merged(&thin, "SourceGraphic");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(effect_ids(&d).is_empty(), "{width}, {opacity}");
        assert_eq!(render_artboard(&d).over_white(130, 40), [255, 0, 0], "{width}, {opacity}");
    }
}

/// A primitive that covers the filter's region and paints nothing keeps its subregion, which the primitive
/// after it takes.
#[test]
fn a_clear_primitive_with_percentages_keeps_its_subregion() {
    let sides = r#"x="0%" y="0%" width="100%" height="100%""#;
    for clear in [
        format!(r#"<feFlood flood-opacity="0" {sides}/>"#),
        format!("<feDiffuseLighting {sides}/>"),
        format!(r#"<feFlood width="0" result="empty"/><feTile in="empty" {sides}/>"#),
    ] {
        let opaque = r#"<feComponentTransfer><feFuncA type="linear" slope="0" intercept="1"/></feComponentTransfer>"#;
        let filter = format!(r#"<filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="200" height="120">{clear}{opaque}</filter>"#);
        let (d, warnings) = open(&format!(r#"<defs>{filter}</defs><rect x="60" y="30" width="100" height="60" fill="red" filter="url(#f)"/>"#));
        assert!(warnings.is_empty(), "{clear}: {warnings:?}");
        let kept: Vec<_> = art(&d).into_iter().flat_map(|n| &n.appearance.effects).map(|e| e.params["xml"].as_str().unwrap()).collect();
        let written = clear.replace(sides, r#"x="0" y="0" width="200" height="120""#);
        assert!(matches!(kept.as_slice(), [xml] if xml.contains(&written)), "{clear}: {kept:?}");
        let canvas = render_artboard(&d);
        assert_eq!([canvas.over_white(30, 60), canvas.over_white(110, 60)], [[0; 3]; 2], "{clear} is made opaque in the whole region");
    }
}

#[test]
fn a_translucent_inner_glow_keeps_fractional_edge_coverage() {
    for source in ["center", "edge"] {
        let mut exported = Vec::new();
        let mut translucent = String::new();
        for opacity in [1.0, 0.5, 0.33333] {
            let mut d = Document::new(200.0, 120.0);
            let mut n = Node::path(
                d.alloc_id(),
                shapes::rectangle(Rect::new(50.75, 20.0, 150.75, 100.0)),
                Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0),
            );
            n.appearance.fill_mut().unwrap().opacity = opacity;
            n.appearance.effects.push(Effect {
                id: "stylize.innerGlow".into(),
                params: json!({"blur": 12.0, "color": "#ffff00", "opacity": 100.0, "mode": "normal", "source": source}),
                visible: true,
            });
            let l = d.layers[0].id;
            d.insert(Some(l), 0, n).unwrap();
            let out = export(&d, &ExportOptions::default());
            let image = resvg_render(&out, 200, 120);
            // White and blue both have a full blue channel, so blue lost here measures only
            // yellow glow coverage, which should not depend on opacity of the blue fill.
            exported.push(image.over_white(50, 60)[2]);
            assert_eq!(image.over_white(49, 60), [255; 3]);
            if opacity == 0.5 {
                translucent = out;
            }
        }
        assert!(
            exported[0] < 255 && exported[1..].iter().all(|&v| exported[0].abs_diff(v) <= 12),
            "{source}: blue at the fractionally covered pixel, opaque vs. translucent: {exported:?}"
        );
        let (back, w) = import_with_report(&translucent).unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert!(effects(&back).iter().any(|e| e.id == "stylize.innerGlow"));
        // A second clip multiplies fractional coverage again, so it is not a native Inner Glow.
        let repeated = translucent.replace(
            r#"<feComposite in2="silhouette" operator="in" result="paint"/>"#,
            r#"<feComposite in2="silhouette" operator="in" result="once"/><feComposite in="once" in2="silhouette" operator="in" result="paint"/>"#,
        );
        assert_ne!(repeated, translucent);
        assert!(resvg_render(&repeated, 200, 120).over_white(50, 60)[2] > exported[1]);
        // Missing or mismatched gains and altered clips keep their SVG filter.
        let unmarked = translucent.replace(r#" data-vc-glow-gain="2""#, "");
        let strengthened = |svg: &str| {
            let changed = svg.replace(
                r##"<feFlood flood-color="#ffff00" flood-opacity="1"/><feComposite in2="glow" operator="in"/>"##,
                r#"<feColorMatrix in="glow" values="0 0 0 0 1  0 0 0 0 1  0 0 0 0 0  0 0 0 2 0"/>"#,
            );
            assert_ne!(changed, svg);
            changed
        };
        for other in [
            unmarked.clone(),
            translucent.replace("data-vc-glow-gain=\"2\"", "data-vc-glow-gain=\"two\""),
            translucent.replace("data-vc-glow-gain=\"2\"", "data-vc-glow-gain=\"NaN\""),
            translucent.replace("slope=\"2\"", "slope=\"3\""),
            translucent.replacen("<feComponentTransfer", r#"<feFlood flood-opacity="0"/><feComponentTransfer"#, 1),
            translucent.replace("in2=\"silhouette\" operator=\"in\" result=\"paint\"", "in2=\"SourceAlpha\" operator=\"in\" result=\"paint\""),
            repeated,
            // Unclipped and below the art, as an Outer Glow is.
            translucent
                .replace(
                    r#"<feComposite in2="glow" operator="in"/><feComposite in2="silhouette" operator="in" result="paint"/>"#,
                    r#"<feComposite in2="glow" operator="in" result="paint"/>"#,
                )
                .replace(
                    r#"<feMergeNode in="SourceGraphic"/><feMergeNode in="paint"/>"#,
                    r#"<feMergeNode in="paint"/><feMergeNode in="SourceGraphic"/>"#,
                ),
            // Twice as strong as the silhouette: opacity can't say that.
            strengthened(&translucent),
            strengthened(&unmarked.replace(r#"slope="2""#, r#"slope="255""#)),
        ] {
            assert_ne!(other, translucent);
            let (back, w) = import_with_report(&other).unwrap();
            assert!(w.is_empty(), "{w:?}");
            assert!(art(&back).iter().any(|n| n.appearance.effects.iter().any(|e| e.id == "svg.filter")));
            assert!(!art(&back).iter().any(|n| n.appearance.effects.iter().any(|e| e.id == "stylize.innerGlow")));
        }
        for gain in [255, 256] {
            let solid = unmarked.replace(r#"slope="2""#, &format!(r#"slope="{gain}""#));
            let (back, warnings) = import_with_report(&solid).unwrap();
            assert!(warnings.is_empty(), "{warnings:?}");
            assert_eq!(effects(&back).iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["stylize.innerGlow"]);
            let raw_clip = solid.replace(r#"in2="silhouette" operator="in" result="paint""#, r#"in2="SourceAlpha" operator="in" result="paint""#);
            let (back, warnings) = import_with_report(&raw_clip).unwrap();
            assert!(warnings.is_empty(), "{warnings:?}");
            let read: Vec<_> = art(&back).iter().flat_map(|n| n.appearance.effects.iter()).collect();
            assert!(matches!(read.as_slice(), [e] if e.id == "svg.filter"), "{raw_clip}");
            let clear = raw_clip.replace(r#"flood-opacity="1""#, r#"flood-opacity="0""#);
            assert_ne!(clear, raw_clip);
            let (back, warnings) = import_with_report(&clear).unwrap();
            assert!(warnings.is_empty(), "{warnings:?}");
            assert!(matches!(effects(&back).as_slice(), [e] if e.id == "stylize.innerGlow"), "{clear}");
        }
    }
}

/// What each Inner Glow filter in `svg` multiplies the object's alpha by, the outermost filter first.
fn glow_gains(svg: &str) -> Vec<&str> {
    let step = r#"<feComponentTransfer in="SourceAlpha" result="silhouette"><feFuncA type="linear" slope=""#;
    svg.split(step).skip(1).filter_map(|rest| rest.split('"').next()).collect()
}

/// An `<image>` that shows `svg` over the whole drawing.
fn as_image(svg: &str) -> String {
    format!(r#"<image width="200" height="120" href="data:image/svg+xml;base64,{}"/>"#, vectorcraft_svg::base64_encode(svg.as_bytes()))
}

/// Every effect in `d`, by id.
fn effect_ids(d: &Document) -> Vec<String> {
    let mut ids: Vec<String> = art(d).iter().flat_map(|n| n.appearance.effects.iter().map(|e| e.id.clone())).collect();
    ids.sort_unstable();
    ids
}

/// The gain and the blend mode recorded on the filters of an SVG image are those of its own filters, and
/// those of the SVG around it are read again after it.
#[test]
fn an_exported_inner_glow_in_an_svg_image_stays_live() {
    let glow = Effect {
        id: "stylize.innerGlow".into(),
        params: json!({"blur": 12.0, "color": "#ffff00", "opacity": 100.0, "mode": "screen", "source": "edge"}),
        visible: true,
    };
    let mut d = faded_square(1.0, BlendMode::Normal, std::slice::from_ref(&glow), false);
    let id = art(&d)[0].id;
    d.node_mut(id).unwrap().appearance.fill_mut().unwrap().opacity = 0.5;
    let inner = export(&d, &ExportOptions::default());
    assert_eq!(glow_gains(&inner), ["2"], "{inner}");
    let shadow = r##"<filter id="s" data-vc-blend="multiply"><feDropShadow dx="5" dy="0" stdDeviation="2"/></filter><rect x="10" y="10" width="20" height="20" filter="url(#s)"/>"##;
    let (back, warnings) = open(&format!("{}{shadow}", as_image(&inner)));
    assert!(warnings.is_empty(), "{warnings:?}");
    let all: Vec<RasterFx> = art(&back).iter().flat_map(|n| vectorcraft_effects::raster_effects(&n.appearance.effects)).collect();
    let glows: Vec<&RasterFx> = all.iter().filter(|f| matches!(f, RasterFx::InnerGlow { .. })).collect();
    assert_eq!(glows, vectorcraft_effects::raster_effects(&[glow]).iter().collect::<Vec<_>>());
    let shadows: Vec<BlendMode> = all.iter().filter_map(|f| if let RasterFx::DropShadow { mode, .. } = f { Some(*mode) } else { None }).collect();
    assert_eq!(shadows, [BlendMode::Multiply]);
}

/// usvg gives a filter in units of its object's box another id for each further object that uses it. The
/// recorded gain still counts for all of them, in an SVG image too.
#[test]
fn an_inner_glow_filter_in_box_units_reopens_live_on_each_object() {
    let body = r##"<defs><filter id="f" data-vc-glow-gain="2" color-interpolation-filters="sRGB"><feComponentTransfer in="SourceAlpha" result="silhouette"><feFuncA type="linear" slope="2"/></feComponentTransfer><feGaussianBlur in="silhouette" stdDeviation="3" result="glow"/><feFlood flood-color="#ffff00"/><feComposite in2="glow" operator="in"/><feComposite in2="silhouette" operator="in" result="paint"/><feMerge><feMergeNode in="SourceGraphic"/><feMergeNode in="paint"/></feMerge></filter></defs>
        <rect x="10" y="30" width="60" height="60" fill-opacity="0.5" filter="url(#f)"/><rect x="110" y="30" width="60" height="60" fill-opacity="0.5" filter="url(#f)"/>"##;
    for body in [body.to_string(), as_image(&svg(body))] {
        let (d, warnings) = open(&body);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(effect_ids(&d), ["stylize.innerGlow", "stylize.innerGlow"], "{body}");
    }
    // In each copy of a pattern that holds the image too, which usvg fits to the box of each object.
    let patterned = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="120">
        <pattern id="p" width="1" height="1">{}</pattern>
        <rect width="200" height="120" fill="url(#p)"/><rect x="200" width="200" height="120" fill="url(#p)"/></svg>"##,
        as_image(&svg(body))
    );
    let (d, warnings) = import_with_report(&patterned).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(d.patterns.len(), 2);
    for pattern in &d.patterns {
        let mut ids = vec![];
        for art in &pattern.art {
            art.walk(&mut |n: &Node| ids.extend(n.appearance.effects.iter().map(|e| e.id.clone())));
        }
        assert_eq!(ids, ["stylize.innerGlow", "stylize.innerGlow"]);
    }
    // A shadow of a style isn't of the only `<filter>` with a shadow, not even one with the same numbers.
    let (d, warnings) = open(
        r##"<filter id="s" data-vc-blend="multiply"><feDropShadow dx="5" dy="0" stdDeviation="2"/></filter><rect x="10" y="10" width="20" height="20" filter="url(#s)"/><rect x="60" y="10" width="20" height="20" style="filter:drop-shadow(8px 0 3px red)"/><rect x="110" y="10" width="20" height="20" style="filter:drop-shadow(5px 0 2px black)"/>"##,
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    let mut shadows: Vec<(i64, BlendMode)> = art(&d)
        .iter()
        .flat_map(|n| vectorcraft_effects::raster_effects(&n.appearance.effects))
        .filter_map(|f| if let RasterFx::DropShadow { dx, mode, .. } = f { Some((dx.round() as i64, mode)) } else { None })
        .collect();
    shadows.sort_by_key(|(dx, mode)| (*dx, *mode == BlendMode::Multiply));
    assert_eq!(shadows, [(5, BlendMode::Normal), (5, BlendMode::Multiply), (8, BlendMode::Normal)]);
}

/// A step of a filter with a region of its own cuts what it paints, which a live effect doesn't.
#[test]
fn a_filter_with_a_step_that_cuts_the_art_stays_a_filter() {
    let half = r#" x="70" y="30" width="30" height="60""#;
    let (clip, merge) = (r#"<feComposite in2="silhouette""#, "<feMerge");
    for (id, params, step) in [
        ("stylize.innerGlow", json!({"blur": 8.0, "mode": "normal"}), clip),
        ("stylize.innerGlow", json!({"blur": 8.0, "mode": "normal"}), merge),
        ("stylize.outerGlow", json!({"blur": 8.0, "mode": "normal"}), merge),
        ("stylize.dropShadow", json!({"blur": 8.0, "mode": "normal"}), merge),
        ("blur.gaussian", json!({"radius": 8.0}), r#"<feGaussianBlur in="SourceGraphic""#),
    ] {
        let mut d = faded_square(1.0, BlendMode::Normal, &[Effect { id: id.into(), params, visible: true }], false);
        // An Outer Glow's growth by a quarter of a raster pixel stays small enough to read.
        d.raster_effects_ppi = 300.0;
        let square = art(&d)[0].id;
        d.node_mut(square).unwrap().appearance.fill_mut().unwrap().opacity = 0.5;
        let whole = export(&d, &ExportOptions::default());
        assert_eq!(effect_ids(&import(&whole).unwrap()), [id], "{whole}");
        let cut = whole.replacen(step, &format!("{step}{half}"), 1);
        assert_ne!(cut, whole, "{step}");
        assert_eq!(effect_ids(&import(&cut).unwrap()), ["svg.filter"], "{cut}");
        // An SVG image keeps no filters: this one becomes the live effect without the cut, with a warning.
        let (d, w) = open(&as_image(&cut));
        assert_eq!(effect_ids(&d), [id], "{cut}");
        assert!(matches!(w.as_slice(), [w] if w.contains("approximated")), "{w:?}: {cut}");
    }
}

/// A clear flood cuts nothing even when it has a region of its own.
#[test]
fn a_clear_flood_with_its_own_region_cuts_nothing() {
    let filtered = |steps: &str| {
        format!(
            r##"<defs><filter id="f" x="-0.5" y="-0.5" width="2" height="2" color-interpolation-filters="sRGB">{steps}</filter></defs>
            <rect x="20" y="40" width="40" height="40" filter="url(#f)"/>"##
        )
    };
    let flood = |opacity, result| format!(r#"<feFlood flood-opacity="{opacity}" x="20" y="40" width="40" height="40" result="{result}"/>"#);
    let clear = flood(0, "clear");
    let blur = filtered(&format!(r#"{clear}<feBlend in="SourceGraphic" in2="clear"/><feGaussianBlur stdDeviation="2"/>"#));
    assert_eq!(effect_ids(&open(&blur).0), ["blur.gaussian"], "{blur}");

    let opaque = flood(1, "paint");
    let shadow = filtered(&format!(
        r#"<feGaussianBlur in="SourceAlpha" stdDeviation="2"/><feOffset dx="4" dy="4" result="moved"/>{opaque}
        <feComposite in="paint" in2="moved" operator="in" result="shadow"/><feMerge><feMergeNode in="shadow"/><feMergeNode in="SourceGraphic"/></feMerge>"#
    ));
    assert_eq!(effect_ids(&open(&shadow).0), ["svg.filter"], "{shadow}");
}

/// The second object gets a filter with a new id, and the importer finds its source by its primitives.
/// A description in the filter is skipped when matching the primitives.
#[test]
fn shared_box_unit_shadows_with_a_cut_flood_stay_svg_filters() {
    let body = r##"<defs><filter id="f" x="-0.5" y="-0.5" width="2" height="2" primitiveUnits="objectBoundingBox" color-interpolation-filters="sRGB">
        <desc>Shadow cut to the object box</desc>
        <feGaussianBlur in="SourceAlpha" stdDeviation="0.05"/><feOffset dx="0.1" dy="0.1" result="moved"/>
        <feFlood flood-color="#ff0000" x="0" y="0" width="1" height="1"/><feComposite in2="moved" operator="in" result="paint"/>
        <feMerge><feMergeNode in="paint"/><feMergeNode in="SourceGraphic"/></feMerge>
        </filter></defs><rect x="20" y="40" width="40" height="40" filter="url(#f)"/>
        <rect x="110" y="30" width="60" height="60" filter="url(#f)"/>"##;
    let (d, warnings) = open(body);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(effect_ids(&d), ["svg.filter", "svg.filter"], "{body}");
}

/// A primitive without a size is read as a clear flood. The filter copied for the second object still
/// finds its source, also beside a filter that has a flood in that place.
#[test]
fn shared_box_unit_filters_with_a_primitive_without_a_size_stay_svg_filters() {
    let filter = |id: &str, first: &str| {
        format!(
            r##"<filter id="{id}" primitiveUnits="objectBoundingBox">{first}<feFlood flood-color="#ff0000" x="0" y="0" width="0.5" height="1"/></filter>"##
        )
    };
    let tile = filter("f", r#"<feTile x="0" y="0" width="0" height="1"/>"#);
    let squares = r##"<rect x="20" y="40" width="40" height="40" filter="url(#f)"/><rect x="110" y="30" width="60" height="60" filter="url(#f)"/>"##;
    let flood = filter("g", r##"<feFlood flood-color="#00ff00"/>"##);
    for (filters, more) in [(tile.clone(), ""), (format!("{flood}{tile}"), r##"<rect x="20" y="100" width="40" height="40" filter="url(#g)"/>"##)] {
        let body = format!("<defs>{filters}</defs>{squares}{more}");
        let (d, warnings) = open(&body);
        assert!(warnings.is_empty(), "{warnings:?}");
        let mut tiles = vec![];
        d.visit_stored(|n, _| tiles.extend(n.appearance.effects.iter().filter_map(|e| Some(e.params["xml"].as_str()?.contains("feTile")))));
        tiles.sort_unstable();
        let expected = if more.is_empty() { vec![true, true] } else { vec![false, true, true] };
        assert_eq!(tiles, expected, "{body}");
    }
}

/// The names of the SVG filters that the objects of `d` have, in order.
fn kept_names(d: &Document) -> Vec<&str> {
    art(d).into_iter().flat_map(|n| &n.appearance.effects).filter(|e| e.id == "svg.filter").map(|e| e.params["name"].as_str().unwrap()).collect()
}

/// The filter of a second object is told from others with the same primitives by what it does to that object.
/// It is left out only when it can be one of two that draw differently.
#[test]
fn a_box_unit_filter_copy_is_found_by_its_lengths_on_the_object() {
    let filter = |id: &str, primitives: &str| format!(r#"<filter id="{id}" primitiveUnits="objectBoundingBox">{primitives}</filter>"#);
    let squares = r##"<rect x="20" y="40" width="40" height="40" filter="url(#f)"/><rect id="second" x="110" y="30" width="40" height="60" filter="url(#f)"/>
        <rect x="20" y="85" width="40" height="30" filter="url(#g)"/>"##;
    let moved = |by: &str| format!(r#"<feOffset in="SourceGraphic" dx="{by}"/>"#);
    for (f, g) in [
        // On a box 40 wide the first is as long as the second on one 10 wide.
        (moved("0.25"), moved("1")),
        (format!(r#"<feTile width="0" height="1"/>{}"#, moved("0.1")), format!(r##"<feFlood flood-color="#00ff00"/>{}"##, moved("0.1"))),
    ] {
        let (d, warnings) = open(&format!("<defs>{}{}</defs>{squares}", filter("f", &f), filter("g", &g)));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(kept_names(&d), ["f", "f", "g"], "{f} {g}");
    }
    // Lengths in user units and in the box that are the same on this object: either filter draws it.
    let user = r#"<filter id="g"><feOffset in="SourceGraphic" dx="10"/></filter>"#;
    let (d, warnings) = open(&format!("<defs>{}{user}</defs>{squares}", filter("f", &moved("0.25"))));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(kept_names(&d), ["f", "f", "g"]);
    // The canvas measures the box with the strokes, so on stroked objects only the one in user units moves by 10.
    let line = r#"fill="red" stroke="black" stroke-width="8" filter="url(#g)""#;
    let stroked = format!(r#"<rect x="20" y="40" width="40" height="40" {line}/><rect x="110" y="30" width="40" height="60" {line}/>"#);
    let (d, warnings) = open(&format!("<defs>{}{user}</defs>{stroked}", filter("f", &moved("0.25"))));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(kept_names(&d), ["g", "g"]);
    // The primitives of these two are cut to different subregions, in units of the box as the region is.
    let cut = |width: &str| format!(r#"<feOffset in="SourceGraphic" dx="0.1" width="{width}"/>"#);
    let cut_filters = format!("{}{}", filter("f", &cut("0.5")), filter("g", &cut("0.25")));
    let (d, warnings) = open(&format!("<defs>{cut_filters}</defs>{squares}"));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(kept_names(&d), ["f", "f", "g"]);
    // The first of these two is not cut, and two of the squares use the second one.
    let uncut = r#"<feOffset in="SourceGraphic" dx="0.1"/>"#;
    let (d, warnings) = open(&format!("<defs>{}{}</defs>{squares}", filter("g", uncut), filter("f", &cut("0.5"))));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(kept_names(&d), ["f", "f", "g"]);
    // The last primitive of these two reads the flood of another color.
    let floods = |red: &str, blue: &str| {
        filter(
            red,
            &format!(r#"<feFlood flood-color="red" result="{red}"/><feFlood flood-color="blue" result="{blue}"/><feOffset in="f" dx="0.1"/>"#),
        )
    };
    let (d, warnings) = open(&format!("<defs>{}{}</defs>{squares}", floods("g", "f"), floods("f", "g")));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(kept_names(&d), ["f", "f", "g"]);
    // With the region in user units, the sides that are left out are not measured against the box.
    let page = r#"primitiveUnits="objectBoundingBox" filterUnits="userSpaceOnUse" x="0" y="0" width="200" height="120""#;
    let (d, warnings) = open(&format!("<defs>{}</defs>{squares}", cut_filters.replace(r#"primitiveUnits="objectBoundingBox""#, page)));
    assert!(matches!(warnings.as_slice(), [w] if w.contains("'second'") && w.ends_with("drawn without it")), "{warnings:?}");
    assert_eq!(kept_names(&d), ["f", "g"]);
}

/// The blend mode that export recorded on a filter in box units counts for objects of any size.
#[test]
fn a_recorded_blend_mode_counts_on_objects_of_other_sizes() {
    let filter = |id: &str, mode: &str, by: &str| {
        format!(
            r#"<filter id="{id}" data-vc-blend="{mode}" x="-1" y="-1" width="3" height="3" primitiveUnits="objectBoundingBox"><feDropShadow dx="{by}" dy="{by}" stdDeviation="0.05"/></filter>"#
        )
    };
    let body = format!(
        r##"<defs>{}{}</defs><rect x="20" y="40" width="40" height="40" filter="url(#f)"/><rect x="100" y="20" width="60" height="60" filter="url(#f)"/><rect x="20" y="5" width="20" height="20" filter="url(#g)"/>"##,
        filter("f", "multiply", "0.1"),
        filter("g", "screen", "0.6"),
    );
    let (d, warnings) = open(&body);
    assert!(warnings.is_empty(), "{warnings:?}");
    let modes: Vec<_> =
        art(&d).into_iter().flat_map(|n| &n.appearance.effects).map(|e| (e.id.as_str(), e.params["mode"].as_str().unwrap())).collect();
    assert_eq!(modes, [("stylize.dropShadow", "multiply"), ("stylize.dropShadow", "multiply"), ("stylize.dropShadow", "screen")]);
}

/// The steps of a Feather are its shares as export rounds them, down to its smallest radius. Steps that
/// are only as close as that rounding, but not rounded, are of another filter.
#[test]
fn a_feather_filter_with_small_steps_must_have_its_shares() {
    let written = |radius: f64| {
        let feather = Effect { id: "stylize.feather".into(), params: json!({ "radius": radius }), visible: true };
        export(&faded_square(1.0, BlendMode::Normal, &[feather], false), &ExportOptions::default())
    };
    for radius in [0.002, 0.3, 4.0, 33.333] {
        let svg = written(radius);
        assert_eq!(effect_ids(&import(&svg).unwrap()), ["stylize.feather"], "{radius}: {svg}");
    }
    let svg = written(4.0);
    let unblurred = svg
        .replace(r#"stdDeviation="0.5""#, r#"stdDeviation="0""#)
        .replace(r#"stdDeviation="1""#, r#"stdDeviation="0""#)
        .replace(r#"stdDeviation="2""#, r#"stdDeviation="0.0004""#);
    assert_eq!(unblurred.matches(r#"stdDeviation="0""#).count(), 2, "{unblurred}");
    assert_eq!(unblurred.matches(r#"stdDeviation="0.0004""#).count(), 2, "{unblurred}");
    assert_eq!(effect_ids(&import(&unblurred).unwrap()), ["svg.filter"], "{unblurred}");
}

/// A document with patterns, a brush and symbols whose art is opaque, translucent or blurred, for
/// [`filters_follow_only_the_art_that_is_drawn`].
fn shared_art() -> Document {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    use vectorcraft_doc::{NodeId, PatternDef, Symbol};
    let mut d = Document::new(200.0, 120.0);
    let tile = |paint: Paint, opacity: f32| {
        let mut n = Node::path(NodeId(500), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(paint, Paint::None, 0.0));
        n.appearance.fill_mut().unwrap().opacity = opacity;
        n
    };
    let black = || Paint::solid(Color::BLACK);
    let mut soft = tile(black(), 1.0);
    soft.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 8.0}), visible: true });
    let mut clear_fill = tile(black(), 1.0);
    clear_fill.appearance.items.extend(tile(black(), 0.0).appearance.items.clone());
    for (name, art) in [
        ("Plain", tile(black(), 1.0)),
        ("Soft", soft),
        ("Soft outer", tile(pattern("Soft"), 1.0)),
        ("Faint", tile(black(), 0.5)),
        ("Faint outer", tile(pattern("Faint"), 1.0)),
    ] {
        d.patterns.push(PatternDef::new(name, vec![art.into()]));
    }
    for (name, art) in [("Clear fill", clear_fill), ("Faint", tile(black(), 0.5))] {
        d.symbols.push(Symbol { dynamic: false, name: name.into(), art: art.into() });
    }
    let brush = Brush { name: "Stamp".into(), kind: BrushKind::Scatter(Scatter { art: tile(black(), 1.0), ..Default::default() }) };
    vectorcraft_brush::store(&mut d, &[brush]);
    d
}

fn pattern(name: &str) -> Paint {
    Paint::Pattern { pattern: name.into(), xf: craft_geom::Affine::IDENTITY }
}

/// A linear gradient whose stops all have `opacity`.
fn even_gradient(opacity: f32) -> Paint {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let stops = [0.0, 1.0].map(|at| GradientStop { opacity, ..GradientStop::new(at, Color::BLACK) }).to_vec();
    Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))))
}

/// A Feather and an Inner Glow choose their filters by what the art really draws: the art of patterns in
/// patterns, of masks and of live SVG filters counts, and a paint, an effect or a gradient that isn't
/// drawn doesn't.
#[test]
fn filters_follow_only_the_art_that_is_drawn() {
    use vectorcraft_doc::{NodeId, OpacityMask};
    let fx = |id: &str, params| Effect { id: id.into(), params, visible: true };
    let blur = || fx("blur.gaussian", json!({"radius": 8.0}));
    let square = |id: u64, paint: Paint, opacity: f32| {
        let mut n = Node::path(NodeId(id), shapes::rectangle(Rect::new(50.0, 20.0, 150.0, 100.0)), Appearance::basic(paint, Paint::None, 0.0));
        n.appearance.fill_mut().unwrap().opacity = opacity;
        n
    };
    let black = || Paint::solid(Color::BLACK);
    let with = |mut n: Node, effect: Effect| {
        n.appearance.effects.push(effect);
        n
    };
    let brushed = |paint: Paint, opacity: f32| {
        let mut n = square(100, Paint::None, 1.0);
        n.appearance = Shared::new(Appearance::basic(Paint::None, paint, 2.0));
        let stroke = n.appearance.stroke_mut().unwrap();
        (stroke.brush, stroke.opacity) = (Some("Stamp".into()), opacity);
        n
    };
    let clipped = |fill: Paint| {
        let mut clip = with(square(100, fill, 1.0), blur());
        clip.set_clipping_path(true);
        Node::new(NodeId(99), NodeKind::Group { children: vec![clip.into(), square(101, black(), 1.0).into()], clip: true })
    };
    let masked = |effect: Option<Effect>| {
        let mut n = square(100, black(), 1.0);
        let mut mask = square(200, Paint::solid(Color::WHITE), 1.0);
        mask.appearance.effects.extend(effect);
        n.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
        Node::group(NodeId(99), vec![n.into()])
    };
    let instance = |name: &str| Node::new(NodeId(100), NodeKind::SymbolInstance { symbol: name.into(), xf: craft_geom::Affine::IDENTITY });
    let mut two_fills = square(100, black(), 0.5);
    two_fills.appearance.items.extend(square(100, even_gradient(0.0004), 1.0).appearance.items.clone());
    let svg_blur = fx("svg.filter", json!({"xml": r#"<filter id="soft"><feGaussianBlur stdDeviation="4 8"/></filter>"#}));
    let svg_move = fx("svg.filter", json!({"xml": r#"<filter id="moved"><feOffset dx="4"/></filter>"#}));
    let shadow = fx("stylize.dropShadow", json!({"blur": 4.0, "color": "#000000", "opacity": 60.0, "mode": "normal"}));
    let member = |effect: Effect| Node::group(NodeId(99), vec![with(square(100, black(), 1.0), effect).into()]);
    let own_mask = {
        let mut n = masked(Some(blur()));
        let mask = n.children().unwrap()[0].extras().mask.clone();
        n = Node::group(NodeId(99), vec![square(100, black(), 0.5).into()]);
        n.extras_mut().mask = mask;
        n
    };
    // Whether both start at the outline of the object, and the gain of the Inner Glow.
    for (what, n, outlined, gain) in [
        ("an opaque pattern", square(100, pattern("Plain"), 1.0), false, None),
        ("a translucent pattern", square(100, pattern("Faint"), 1.0), false, Some("255")),
        ("a translucent pattern in a pattern", square(100, pattern("Faint outer"), 1.0), false, Some("255")),
        ("a blurred pattern in a pattern", square(100, pattern("Soft outer"), 1.0), true, None),
        // Brush art paints past the path, so its opacity and what it leaves out don't count.
        ("a blurred pattern that brush art leaves out", brushed(pattern("Soft"), 1.0), true, None),
        ("a translucent gradient that brush art leaves out", brushed(even_gradient(0.5), 1.0), true, None),
        ("translucent brush art", brushed(even_gradient(1.0), 0.5), true, None),
        ("a blurred clipping path that paints nothing", clipped(Paint::None), false, None),
        ("a blurred clipping path with a fill", clipped(black()), true, None),
        ("a masked member", masked(None), false, Some("255")),
        ("a member with a blurred mask", masked(Some(blur())), true, None),
        ("a member whose mask has a black shadow", masked(Some(shadow)), false, Some("255")),
        ("a blurred mask on the object itself", own_mask, false, Some("2")),
        ("a member with an SVG filter that blurs", member(svg_blur), true, None),
        ("a member with an SVG filter that moves it", member(svg_move), true, None),
        ("a symbol with a fill at no opacity", instance("Clear fill"), false, None),
        ("a translucent symbol", instance("Faint"), false, Some("255")),
        ("a gradient whose opacity rounds to zero", two_fills, false, Some("2")),
    ] {
        let written = |effect: Effect| {
            let mut d = shared_art();
            let mut n = n.clone();
            n.appearance.effects.push(effect);
            d.insert(Some(d.layers[0].id), 0, n).unwrap();
            export(&d, &ExportOptions::default())
        };
        let feather = written(fx("stylize.feather", json!({"radius": 8.0})));
        assert_eq!(feather.contains("data-vc-outlined"), outlined, "{what}: {feather}");
        let glow = written(fx("stylize.innerGlow", json!({"blur": 8.0})));
        assert_eq!(glow.contains("data-vc-outlined"), outlined, "{what}: {glow}");
        assert_eq!(glow_gains(&glow), gain.into_iter().collect::<Vec<_>>(), "{what}: {glow}");
    }
}

/// Beside opaque art, a blur has the Feather and the Inner Glow of their group start at its outline only
/// when the file draws something blurred: not a path whose gradient is clear all over, nor art that a
/// clipping path without an area hides. Translucent art hidden like that doesn't change them either.
#[test]
fn a_blur_that_draws_nothing_leaves_the_feather_and_the_glow_alone() {
    use vectorcraft_doc::NodeId;
    let fx = |id: &str, params| Effect { id: id.into(), params, visible: true };
    let blur = || fx("blur.gaussian", json!({"radius": 8.0}));
    let filter = |primitives: &str| fx("svg.filter", json!({"xml": format!(r#"<filter id="f">{primitives}</filter>"#)}));
    let area = Rect::new(50.0, 20.0, 150.0, 100.0);
    let shape = |id: u64, area: Rect, fill: Paint| Node::path(NodeId(id), shapes::rectangle(area), Appearance::basic(fill, Paint::None, 0.0));
    let black = || Paint::solid(Color::BLACK);
    let on_path = |fill: Paint, effect: Effect| {
        let mut n = shape(100, area, fill);
        n.appearance.effects.push(effect);
        n
    };
    let on_fill = |fill: Paint| {
        let mut n = shape(100, area, fill);
        n.appearance.items[0].effects_mut().push(blur());
        n
    };
    let brushed = || {
        let mut n = shape(100, area, Paint::None);
        n.appearance = Shared::new(Appearance::basic(Paint::None, even_gradient(0.0), 2.0));
        n.appearance.stroke_mut().unwrap().brush = Some("Stamp".into());
        n.appearance.effects.push(blur());
        n
    };
    let clipped = |clip: Rect, opacity: f32| {
        let mut clip = shape(101, clip, Paint::None);
        clip.set_clipping_path(true);
        let mut member = on_path(black(), blur());
        member.appearance.fill_mut().unwrap().opacity = opacity;
        Node::new(NodeId(98), NodeKind::Group { children: vec![clip.into(), member.into()], clip: true })
    };
    let line = Rect::new(50.0, 20.0, 50.0, 100.0);
    // Whether both start at the outline of the group.
    for (what, n, outlined) in [
        ("a blurred path", on_path(black(), blur()), true),
        ("a blurred path with a clear gradient", on_path(even_gradient(0.0), blur()), false),
        ("a blurred path without paint", on_path(Paint::None, blur()), false),
        ("a blurred fill", on_fill(black()), true),
        ("a blurred fill with a clear gradient", on_fill(even_gradient(0.0)), false),
        ("blurred brush art of a stroke with a clear gradient", brushed(), true),
        ("a filter that paints a clear path", on_path(even_gradient(0.0), filter(r#"<feFlood/><feGaussianBlur stdDeviation="4"/>"#)), true),
        ("a filter that only blurs a clear path", on_path(even_gradient(0.0), filter(r#"<feGaussianBlur stdDeviation="4 8"/>"#)), false),
        ("blurred art in a clipping path", clipped(area, 1.0), true),
        ("blurred art in a clipping path without an area", clipped(line, 1.0), false),
        ("translucent art in a clipping path without an area", clipped(line, 0.5), false),
    ] {
        let written = |effect: Effect| {
            let mut d = shared_art();
            let mut group = Node::group(NodeId(99), vec![shape(102, area, black()).into(), n.clone().into()]);
            group.appearance.effects.push(effect);
            d.insert(Some(d.layers[0].id), 0, group).unwrap();
            export(&d, &ExportOptions::default())
        };
        let feather = written(fx("stylize.feather", json!({"radius": 8.0})));
        assert_eq!(feather.contains("data-vc-outlined"), outlined, "{what}: {feather}");
        let glow = written(fx("stylize.innerGlow", json!({"blur": 8.0})));
        assert_eq!(glow.contains("data-vc-outlined"), outlined, "{what}: {glow}");
        assert_eq!(glow_gains(&glow), Vec::<&str>::new(), "{what}: {glow}");
    }
}

/// An inline graphic and characters past the end of their type's frame aren't drawn: a blur in the
/// graphic or in the pattern of the characters changes nothing of the Feather on the type.
#[test]
fn a_feather_on_type_leaves_out_what_is_past_its_frame() {
    use vectorcraft_doc::{CharStyle, InlineArt, NodeId, PatternDef, Symbol, TextKind, TextObject, TextRun};
    for (height, drawn) in [(60.0, true), (14.0, false)] {
        for graphic in [true, false] {
            let mut d = Document::new(200.0, 120.0);
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let mut art = Node::path(NodeId(500), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), look);
            art.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 4.0}), visible: true });
            d.symbols.push(Symbol { dynamic: false, name: "Soft".into(), art: Arc::new(art.clone()) });
            d.patterns.push(PatternDef::new("Soft", vec![art.into()]));
            let style = CharStyle { size: 10.0, ..CharStyle::default() };
            let mut text = TextObject::point(Point::ZERO, "First\n", style.clone());
            text.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 60.0, height)) };
            text.runs.push(if graphic {
                TextRun::inline(InlineArt::new("Soft"), style)
            } else {
                TextRun::new("Last", CharStyle { fill: pattern("Soft"), ..style })
            });
            let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
            n.appearance.effects.push(Effect { id: "stylize.feather".into(), params: json!({"radius": 8.0}), visible: true });
            d.insert(Some(d.layers[0].id), 0, n).unwrap();
            let svg = export(&d, &ExportOptions::default());
            assert_eq!(svg.contains("data-vc-outlined"), drawn, "a frame {height} pt tall, a graphic: {graphic}: {svg}");
        }
    }
}

/// An Inner Glow follows the outline of groups, strokes and gradients that aren't opaque too, in the
/// file as on the canvas, and the file reopens with the live effect.
#[test]
fn exported_inner_glows_follow_the_shape_of_other_faint_art() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    use vectorcraft_doc::NodeId;
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let square = |opacity: f32| {
        let look = Appearance::basic(Paint::solid(blue), Paint::None, 0.0);
        let mut n = Node::path(NodeId(100), shapes::rectangle(Rect::new(50.0, 20.0, 150.0, 100.0)), look);
        n.appearance.fill_mut().unwrap().opacity = opacity;
        n
    };
    let mut member = square(0.5);
    member.opacity = 0.5;
    let faint_group = Node::group(NodeId(0), vec![Arc::new(member)]);
    let mut stroked = square(0.5);
    let mut stroke = vectorcraft_doc::StrokeLayer::new(Paint::solid(blue), 2.0);
    stroke.opacity = 0.25;
    stroked.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(stroke));
    let mut outside = stroked.clone();
    if let Some(vectorcraft_doc::AppearanceItem::Stroke(s)) = outside.appearance.items.last_mut() {
        s.align = vectorcraft_doc::StrokeAlign::Outside;
    }
    let faded = |least: f32| {
        let mut n = square(1.0);
        let stops = vec![GradientStop::new(0.0, blue), GradientStop { opacity: least, ..GradientStop::new(1.0, blue) }];
        let gradient = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
        n.appearance.fill_mut().unwrap().paint = Paint::Gradient(Box::new(gradient));
        n
    };
    let mut dithered = faded(0.5);
    if let Paint::Gradient(g) = &mut dithered.appearance.fill_mut().unwrap().paint {
        g.gradient.dither = true;
    }
    let clear = GradientPaint::new(Gradient::new(
        GradientKind::Linear,
        [0.0, 1.0].map(|offset| GradientStop { opacity: 0.0, ..GradientStop::new(offset, blue) }).to_vec(),
    ));
    let mut clear_fill = square(0.5);
    let mut fill = clear_fill.appearance.fill_mut().unwrap().clone();
    fill.paint = Paint::Gradient(Box::new(clear.clone()));
    clear_fill.appearance.items.push(vectorcraft_doc::AppearanceItem::Fill(fill));
    let mut clear_stroke = square(0.5);
    let stroke = vectorcraft_doc::StrokeLayer::new(Paint::Gradient(Box::new(clear)), 2.0);
    clear_stroke.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(stroke));
    // The gain of the glow, or `None` for one that starts at the path.
    for (what, n, gain) in [
        ("a gradient drawn as an image", dithered, Some("255")),
        ("a group", faint_group, Some("4")),
        ("a fill and a stroke", stroked, None),
        ("a stroke outside its path", outside, None),
        ("a gradient", faded(0.5), Some("2")),
        ("a gradient that fades out", faded(0.0), Some("255")),
        ("a transparent gradient fill", clear_fill, Some("2")),
        ("a transparent gradient stroke", clear_stroke, Some("2")),
    ] {
        for source in ["edge", "center"] {
            let glow = Effect {
                id: "stylize.innerGlow".into(),
                params: json!({"blur": 12.0, "color": "#ffff00", "opacity": 100.0, "mode": "normal", "source": source}),
                visible: true,
            };
            let mut d = Document::new(200.0, 120.0);
            let mut n = n.clone();
            n.id = d.alloc_id();
            n.appearance.effects = vec![glow.clone()];
            d.insert(Some(d.layers[0].id), 0, n).unwrap();
            let svg = export(&d, &ExportOptions::default());
            assert_eq!(glow_gains(&svg), gain.into_iter().collect::<Vec<_>>(), "{what}: {svg}");
            let (canvas, exported) = (render_artboard(&d), resvg_render(&svg, 200, 120));
            for x in 60..140 {
                let (c, e) = (canvas.over_white(x, 60), exported.over_white(x, 60));
                let most = (0..3).map(|i| c[i].abs_diff(e[i])).max().unwrap();
                assert!(most <= 25, "{what}, {source}, {x} pt: canvas {c:?}, file {e:?}");
            }
            let (back, w) = import_with_report(&svg).unwrap();
            assert!(w.is_empty(), "{what}: {w:?}");
            let read: Vec<Effect> = art(&back).iter().flat_map(|n| n.appearance.effects.clone()).collect();
            assert_eq!(vectorcraft_effects::raster_effects(&read), vectorcraft_effects::raster_effects(&[glow]), "{what}: {svg}");
        }
    }
    let glow = Effect { id: "stylize.innerGlow".into(), params: json!({"blur": 12.0}), visible: true };
    let mut d = Document::new(200.0, 120.0);
    let mut n = faded(0.0);
    n.id = d.alloc_id();
    n.appearance.effects = vec![Effect { id: "stylize.feather".into(), params: json!({"radius": 8.0}), visible: true }, glow];
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    let svg = export(&d, &ExportOptions::default());
    assert!(glow_gains(&svg).is_empty(), "{svg}");
    let (back, warnings) = import_with_report(&svg).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let read: Vec<_> = art(&back).into_iter().rev().flat_map(|n| n.appearance.effects.iter().map(|e| e.id.as_str())).collect();
    assert_eq!(read, ["stylize.feather", "stylize.innerGlow"]);
}

/// The opacity of characters without a fill changes nothing of the Inner Glow on their type.
#[test]
fn an_inner_glow_on_type_ignores_the_opacity_of_a_missing_fill() {
    use vectorcraft_doc::{CharStyle, NodeId, TextObject, TextRun};
    let black = || Paint::solid(Color::BLACK);
    for (what, fill, fill_opacity, gain) in [
        ("no fill", Paint::None, 1.0, None),
        ("no fill at half opacity", Paint::None, 0.5, None),
        ("a fill at half opacity", black(), 0.5, Some("255")),
    ] {
        let style = CharStyle { size: 40.0, fill: black(), ..CharStyle::default() };
        let mut text = TextObject::point(Point::new(20.0, 60.0), "A", style.clone());
        text.runs.push(TextRun::new("B", CharStyle { fill, fill_opacity, ..style }));
        let mut n = Node::new(NodeId(100), NodeKind::Text(Box::new(text)));
        n.appearance.effects.push(Effect { id: "stylize.innerGlow".into(), params: json!({"blur": 8.0}), visible: true });
        let mut d = Document::new(200.0, 120.0);
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        let svg = export(&d, &ExportOptions::default());
        assert_eq!(svg.matches("<feFlood").count(), 1, "{what}: the glow is written: {svg}");
        assert_eq!(glow_gains(&svg), gain.into_iter().collect::<Vec<_>>(), "{what}: {svg}");
    }
}

/// A Feather that export writes from the outline of art with a see-through fill and stroke reopens live.
#[test]
fn an_exported_feather_from_the_outline_of_faint_art_reopens_live() {
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let mut d = Document::new(200.0, 120.0);
    let look = Appearance::basic(Paint::solid(blue), Paint::solid(blue), 2.0);
    let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(50.0, 20.0, 150.0, 100.0)), look);
    n.appearance.items.iter_mut().for_each(|item| match item {
        vectorcraft_doc::AppearanceItem::Fill(fill) => fill.opacity = 0.5,
        vectorcraft_doc::AppearanceItem::Stroke(stroke) => stroke.opacity = 0.25,
    });
    let feather = Effect { id: "stylize.feather".into(), params: json!({"radius": 8.0}), visible: true };
    n.appearance.effects = vec![feather.clone()];
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    let svg = export(&d, &ExportOptions::default());
    assert!(svg.contains("data-vc-from-outline"), "{svg}");
    let (back, warnings) = import_with_report(&svg).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let read: Vec<Effect> = art(&back).iter().flat_map(|n| n.appearance.effects.clone()).collect();
    assert_eq!(vectorcraft_effects::raster_effects(&read), vectorcraft_effects::raster_effects(&[feather]), "{svg}");
}

/// Exported Inner Glows reopen as live effects and follow the exported silhouette where it can be
/// recovered from the alpha.
#[test]
fn exported_inner_glows_reopen_and_follow_recoverable_silhouettes() {
    use vectorcraft_doc::{CharStyle, Knockout, NodeId, OpacityMask, Symbol, TextObject};
    let fx = |id: &str, p: serde_json::Value| Effect { id: id.into(), params: p, visible: true };
    let glow = || fx("stylize.innerGlow", json!({"blur": 6.0, "color": "#ffff00", "mode": "normal", "source": "edge"}));
    let blur = || fx("blur.gaussian", json!({"radius": 4.0}));
    let shadow = || fx("stylize.dropShadow", json!({"x": 5.0, "y": 5.0, "blur": 4.0, "color": "#000000", "opacity": 60.0, "mode": "normal"}));
    let square = |opacity: f32, effects: Vec<Effect>| {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut n = Node::path(NodeId(100), shapes::rectangle(Rect::new(70.75, 30.0, 130.0, 90.0)), look);
        n.appearance.fill_mut().unwrap().opacity = opacity;
        n.appearance.effects = effects;
        n
    };
    let group = |members: Vec<Node>| {
        let members = members.into_iter().zip(100..).map(|(n, id)| Arc::new(Node { id: NodeId(id), ..n })).collect();
        let mut g = Node::group(NodeId(0), members);
        g.appearance.effects = vec![glow()];
        g
    };
    let mut clear_shadow = shadow();
    clear_shadow.params["opacity"] = json!(0.0);
    let hidden = Node { visible: false, ..square(0.1, vec![]) };
    let mut empty = Node::path(NodeId(100), craft_geom::PathData::default(), Appearance::default());
    empty.appearance = square(0.1, vec![]).appearance;
    let mut masked = square(1.0, vec![]);
    let mut mask_art = square(0.5, vec![]);
    mask_art.appearance.fill_mut().unwrap().paint = Paint::solid(Color::WHITE);
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(mask_art, true)));
    let mut type_ = Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 80.0), "I", CharStyle::default()))));
    type_.appearance = square(0.5, vec![glow()]).appearance;
    let mut instance = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Faint".into(), xf: craft_geom::Affine::IDENTITY });
    instance.appearance.effects = vec![glow()];
    let mut upper = Node::path(NodeId(100), shapes::rectangle(Rect::new(90.75, 30.0, 150.0, 90.0)), square(1.0, vec![]).appearance.into_inner());
    upper.opacity = 0.4;
    let mut knockout = group(vec![square(1.0, vec![]), upper]);
    knockout.knockout = Knockout::On;
    let mut faint_edge = 0;
    for (what, n) in [
        ("an opaque fill", square(1.0, vec![glow()])),
        ("a faint fill", square(0.4, vec![glow()])),
        ("a fill whose opacity rounds down at a tie", square(0.0625, vec![glow()])),
        ("a fill too faint for a gain of its own", square(0.002, vec![glow()])),
        ("a second glow", square(0.5, vec![glow(), glow()])),
        ("a glow after a blur", square(0.5, vec![blur(), glow()])),
        ("a blurred member", group(vec![square(0.5, vec![blur()])])),
        ("a glow after a shadow", square(0.5, vec![shadow(), glow()])),
        ("a member with a shadow at zero opacity", group(vec![square(0.4, vec![clear_shadow])])),
        ("a hidden member", group(vec![square(0.4, vec![]), hidden])),
        ("a member without a path", group(vec![square(0.4, vec![]), empty])),
        ("a masked member", group(vec![masked])),
        ("a knockout group", knockout),
        ("type", type_),
        ("a symbol", instance),
    ] {
        let mut d = Document::new(200.0, 120.0);
        d.symbols.push(Symbol { dynamic: false, name: "Faint".into(), art: Arc::new(square(0.5, vec![])) });
        let n = Node { id: d.alloc_id(), ..n };
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        let svg = export(&d, &ExportOptions::default());
        // Read member effects before their group's effects, as when import folds the group into its member.
        let live = |doc: &Document| {
            let effects: Vec<_> = art(doc).into_iter().rev().flat_map(|n| n.appearance.effects.clone()).collect();
            let raster = vectorcraft_effects::raster_effects(&effects);
            assert_eq!(raster.len(), effects.len(), "{what}: {effects:?}");
            raster
        };
        let (back, warnings) = import_with_report(&svg).unwrap();
        assert!(warnings.is_empty(), "{what}: {warnings:?}");
        assert_eq!(live(&back), live(&d), "{what}: {svg}");

        if matches!(what, "type" | "a symbol" | "a glow after a shadow") {
            continue;
        }
        let image = resvg_render(&svg, 200, 120);
        let pixel = |x| image.over_white(x, 60);
        let middle = pixel(110);
        if what == "a glow after a blur" {
            // The glow follows the alpha of the blurred fill, so it colors the middle too.
            assert!(glow_gains(&svg).is_empty(), "{svg}");
            let canvas = render_artboard(&d).over_white(110, 60);
            assert!(middle[0] > middle[2] + 20, "{what}: the glow tints the middle: {middle:?}");
            assert!(middle.iter().zip(canvas).all(|(e, c)| e.abs_diff(c) <= 12), "{what}: canvas {canvas:?}, file {middle:?}");
            continue;
        }
        assert!(middle[0].abs_diff(middle[2]) <= 2, "{what}: the glow tints the middle: {middle:?}");
        match what {
            "a faint fill" => {
                assert!(pixel(72)[0] > pixel(72)[2], "{what}: the glow should tint the edge");
                faint_edge = pixel(70)[2];
            }
            "a member with a shadow at zero opacity" | "a hidden member" | "a member without a path" => {
                assert!(pixel(70)[2].abs_diff(faint_edge) <= 2, "{what}: the edge coverage changed");
            }
            "a blurred member" => {
                let (outside, rim, inside) = (pixel(66)[2], pixel(68)[2], pixel(72)[2]);
                assert!(outside > rim && rim > inside, "{what}: the edge should fade gradually: {:?}", [outside, rim, inside]);
            }
            "a masked member" => {
                assert!(0 < middle[2] && middle[2] < 255, "{what}: the mask should leave the fill partly visible");
                assert!(pixel(72)[0] > pixel(72)[2], "{what}: the glow should tint the edge");
            }
            "a knockout group" => {
                assert!(pixel(80)[2] < middle[2] && middle[2].abs_diff(pixel(140)[2]) <= 2, "{what}: the lower square shows through");
            }
            _ => {}
        }
    }
}

/// A blue square of `opacity` and `blend` with `effects`, over a yellow square as large as it when
/// `backdrop`.
fn faded_square(opacity: f32, blend: BlendMode, effects: &[Effect], backdrop: bool) -> Document {
    let mut d = Document::new(200.0, 120.0);
    let l = d.layers[0].id;
    let mut square = |color: Color| {
        let shape = shapes::rectangle(Rect::new(70.0, 30.0, 130.0, 90.0));
        Node::path(d.alloc_id(), shape, Appearance::basic(Paint::solid(color), Paint::None, 0.0))
    };
    let mut nodes = vec![];
    if backdrop {
        nodes.push(square(Color::rgb(1.0, 1.0, 0.0)));
    }
    let mut n = square(Color::rgb(0.0, 0.0, 1.0));
    n.opacity = opacity;
    n.blend = blend;
    n.appearance.effects = effects.to_vec();
    nodes.push(n);
    for (i, n) in nodes.into_iter().enumerate() {
        d.insert(Some(l), i, n).unwrap();
    }
    d
}

/// The filter of a Feather with the wide fade draws it as the canvas does, corners and a translucent
/// fill included. Its region leaves room for its wider blur, and it reopens as the live effect.
#[test]
fn a_wide_feather_exports_as_the_canvas_draws_it() {
    let feather = Effect { id: "stylize.feather".into(), params: json!({"radius": 8.0, "wide": true}), visible: true };
    let clear_fill = |mut d: Document| {
        let id = art(&d)[0].id;
        d.node_mut(id).unwrap().appearance.fill_mut().unwrap().opacity = 0.4;
        d
    };
    let faint = clear_fill(faded_square(1.0, BlendMode::Normal, std::slice::from_ref(&feather), false));
    let (canvas, exported) = (render_artboard(&faint), resvg_render(&export(&faint, &ExportOptions::default()), 200, 120));
    assert!(canvas.over_white(100, 60)[0] < 170, "the middle of the faint square shows: {:?}", canvas.over_white(100, 60));
    assert_similar(&canvas, &exported, 24.0, 0.002);
    let d = faded_square(1.0, BlendMode::Normal, std::slice::from_ref(&feather), false);
    let out = export(&d, &ExportOptions::default());
    let canvas = render_artboard(&d);
    assert_similar(&canvas, &resvg_render(&out, 200, 120), 24.0, 0.002);
    // A blur reaches three σ.
    let area = art(&d)[0].geometric_bounds().unwrap();
    let blur = out.split("stdDeviation=\"").skip(1).map(|s| s.split('"').next().unwrap().parse::<f64>().unwrap()).fold(0.0, f64::max);
    let (x, width) = (number_attr(&out, "filter", "x"), number_attr(&out, "filter", "width"));
    assert!(blur > 0.0 && x <= area.x0 - 3.0 * blur && x + width >= area.x1 + 3.0 * blur, "{out}");
    let (back, w) = import_with_report(&out).unwrap();
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(effects(&back), [feather], "{out}");
    assert_similar(&canvas, &render_artboard(&back), 24.0, 0.002);
}

/// A wide Feather reopens as a live effect in an SVG document or image within the live radius limit.
/// The importer keeps the SVG filter in an opened document when the graph changes the fade, moves or
/// softens the silhouette, alters a color channel, cuts a step, or exceeds the live radius limit.
#[test]
fn a_wide_feather_filter_reopens_live_unless_it_is_changed() {
    let written = |radius: f64| {
        let feather = Effect { id: "stylize.feather".into(), params: json!({"radius": radius, "wide": true}), visible: true };
        export(&faded_square(1.0, BlendMode::Normal, &[feather], false), &ExportOptions::default())
    };
    for radius in [0.05, 0.333, 7.123, 100.0, 800.0] {
        let out = written(radius);
        for file in [out.clone(), svg(&as_image(&out))] {
            let (back, w) = import_with_report(&file).unwrap();
            assert!(w.is_empty(), "{radius}: {w:?}");
            let read: Vec<RasterFx> = art(&back).iter().flat_map(|n| vectorcraft_effects::raster_effects(&n.appearance.effects)).collect();
            assert!(
                matches!(read.as_slice(), [RasterFx::Feather { radius: r, wide: true }] if (r - radius).abs() <= 0.0011),
                "{radius}: {read:?} from {file}"
            );
        }
    }
    let out = written(8.0);
    // A filter region that ends near the middle of the square cuts the live effect too.
    let half = out.replacen(&format!("width=\"{}\"", number_attr(&out, "filter", "width")), r#"width="60""#, 1);
    assert_ne!(half, out);
    let back = import(&half).unwrap();
    assert_eq!(effect_ids(&back), ["stylize.feather"], "{half}");
    let (cut, whole) = (render_artboard(&back), render_artboard(&import(&out).unwrap()));
    assert_eq!((cut.over_white(90, 60), cut.over_white(110, 60)), (whole.over_white(90, 60), [255; 3]), "{half}");
    assert!(whole.over_white(110, 60)[0] < 50, "{:?}", whole.over_white(110, 60));
    for (from, to) in [
        (r#"stdDeviation="3.2""#, r#"stdDeviation="3.3""#),
        (r#"slope="2""#, r#"slope="2.5""#),
        (r#"slope="2""#, r#"slope="2.00004""#),
        (r#"intercept="-0.507""#, r#"intercept="-0.5""#),
        (r#"type="linear" slope="2" intercept="-1""#, r#"type="gamma" amplitude="2" exponent="1" offset="-1""#),
        (r#"slope="255""#, r#"slope="0.5""#),
        (
            r#"result="solid"><feFuncA type="linear" slope="255"/></feComponentTransfer>"#,
            r#"result="silhouette"><feFuncA type="linear" slope="255"/></feComponentTransfer><feOffset in="silhouette" dx="5" result="solid"/>"#,
        ),
        (r#"result="edge"><feFuncA"#, r#"result="edge"><feFuncR type="linear" slope="0" intercept="1"/><feFuncA"#),
        (r#"<feComposite in2="soft""#, r#"<feComposite in2="soft" x="70" y="30" width="30" height="60""#),
    ] {
        let changed = out.replacen(from, to, 1);
        assert_ne!(changed, out, "{from}");
        assert_eq!(effect_ids(&import(&changed).unwrap()), ["svg.filter"], "{changed}");
        // An SVG image keeps no filters: the changed one is left out with a warning.
        let (d, warnings) = open(&as_image(&changed));
        assert_eq!(effect_ids(&d), Vec::<String>::new(), "{changed}");
        assert!(warnings.iter().any(|w| w.ends_with("isn't supported; drawn without it")), "{warnings:?}: {changed}");
    }
    // The blur sizes still match in filter space, but the live radius would be 1100 in the document.
    let unscaled = written(100.0);
    assert!(unscaled.contains("</defs>"), "{unscaled}");
    let scaled = unscaled.replacen("</defs>", r#"</defs><g transform="scale(11)">"#, 1).replacen("</svg>", "</g></svg>", 1);
    assert_eq!(effect_ids(&import(&scaled).unwrap()), ["svg.filter"], "{scaled}");
}

/// An object's opacity and blend mode apply to it together with its shadows, glows, blurs and
/// feathers: the outermost filter's group has them, not the art inside it.
#[test]
fn exported_effects_fade_and_blend_with_their_object() {
    let fx = |id: &str, p: serde_json::Value| Effect { id: id.into(), params: p, visible: true };
    let glow = fx("stylize.outerGlow", json!({"blur": 8.0, "color": "#ffff00", "opacity": 100.0, "mode": "normal"}));
    let shadow = fx("stylize.dropShadow", json!({"x": 5.0, "y": 5.0, "blur": 2.0, "color": "#ff0000", "opacity": 100.0, "mode": "normal"}));
    let blur = fx("blur.gaussian", json!({"radius": 2.0}));
    let feather = fx("stylize.feather", json!({"radius": 4.0}));
    // A full turn of hue keeps the color.
    let turn = r#"<filter id="m" x="-1" y="-1" width="3" height="3"><feOffset dx="10"/><feColorMatrix type="hueRotate" values="360"/></filter>"#;
    let own = fx("svg.filter", json!({ "xml": turn }));
    // Half the square's blue over white: neither the glow nor the shadow shows through the square.
    for effects in [vec![glow.clone()], vec![shadow.clone()], vec![blur, glow], vec![feather], vec![own]] {
        let d = faded_square(0.5, BlendMode::Normal, &effects, false);
        let out = export(&d, &ExportOptions::default());
        assert_eq!(out.matches(" opacity=\"0.5\"").count(), 1, "{effects:?}: {out}");
        assert_eq!(out.matches("<g filter=\"url(#").count(), effects.len(), "{effects:?}: {out}");
        let first = out.lines().find(|l| l.contains("<g filter=\"url(#")).unwrap();
        assert!(first.contains(" opacity=\"0.5\""), "{effects:?}: {out}");
        let (canvas, exported) = (render_artboard(&d), resvg_render(&out, 200, 120));
        for img in [&canvas, &exported] {
            let [r, g, b] = img.over_white(100, 60);
            assert!(r.abs_diff(128) <= 3 && g.abs_diff(128) <= 3 && b >= 252, "{effects:?}: {:?}", [r, g, b]);
        }
        assert_similar(&canvas, &exported, 40.0, 0.02);
        let (back, w) = import_with_report(&out).unwrap();
        assert!(w.is_empty(), "{effects:?}: {w:?}");
        let a = art(&back);
        assert_eq!(a.len(), 1, "{effects:?}: {a:?}");
        assert_eq!((a[0].opacity, a[0].blend, a[0].appearance.effects.len()), (0.5, BlendMode::Normal, effects.len()), "{effects:?}");
    }
    // Blue multiplied by the yellow behind it is black, although the filter is a group of its own.
    let d = faded_square(1.0, BlendMode::Multiply, std::slice::from_ref(&shadow), true);
    let out = export(&d, &ExportOptions::default());
    for img in [&render_artboard(&d), &resvg_render(&out, 200, 120)] {
        let c = img.over_white(100, 60);
        assert!(c.iter().all(|v| *v <= 3), "{c:?}: {out}");
    }
    let (back, _) = import_with_report(&out).unwrap();
    let a = art(&back);
    assert_eq!(a.len(), 2, "{a:?}");
    let blended: Vec<_> = a.iter().filter(|n| n.blend == BlendMode::Multiply).collect();
    assert!(matches!(blended.as_slice(), [n] if n.appearance.effects.len() == 1), "{a:?}");
    // SVG Tiny has no filters: the object keeps its opacity.
    let tiny = ExportOptions { profile: vectorcraft_svg::Profile::Tiny12, ..Default::default() };
    let out = export(&faded_square(0.5, BlendMode::Normal, &[shadow], false), &tiny);
    assert!(!out.contains("<g filter") && out.matches(" opacity=\"0.5\"").count() == 1, "{out}");
}

/// A document with one red rectangle whose only effect is the SVG filter `xml`.
fn filtered_rect(xml: &str) -> Document {
    let mut d = Document::new(200.0, 120.0);
    let mut n = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(40.0, 20.0, 100.0, 70.0)),
        Appearance::basic(Paint::solid(Color::rgb(0.9, 0.1, 0.1)), Paint::None, 0.0),
    );
    n.appearance.effects = vec![Effect { id: "svg.filter".into(), params: json!({ "xml": xml }), visible: true }];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d
}

/// The shadow of a filter whose lengths are fractions of the object's box is written as a filter, and
/// its flood covers the shadow outside that box as on the canvas.
#[test]
fn an_exported_shadow_in_box_units_draws_as_on_the_canvas() {
    let shadow = r##"<filter id="s" x="-0.5" y="-0.5" width="2" height="2" primitiveUnits="objectBoundingBox" color-interpolation-filters="sRGB"><feDropShadow dx="0.25" dy="0.4" stdDeviation="0.01" flood-color="#0000ff"/></filter>"##;
    let d = filtered_rect(shadow);
    let out = export(&d, &ExportOptions::default());
    assert!(out.contains("<feFlood") && !out.contains("<image"), "{out}");
    let (canvas, exported) = (render_artboard(&d), resvg_render(&out, 200, 120));
    // Below the rectangle and beside its right side, both in the shadow alone.
    for (x, y) in [(80, 80), (108, 60)] {
        let (got, want) = (exported.over_white(x, y), canvas.over_white(x, y));
        assert!(want[2] > want[0].saturating_add(200), "the canvas has the shadow at {x}, {y}: {want:?}");
        assert!(largest_difference(got, want) <= 16, "at {x}, {y}: {got:?}, want {want:?}");
    }
    // The box of a level line has no height without its stroke, which the canvas counts.
    let mut line = filtered_rect(&shadow.replace(r#"dy="0.4""#, r#"dy="1""#));
    let id = art(&line)[0].id;
    let n = line.node_mut(id).unwrap();
    n.kind = Node::path(id, craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_svg("M40 40H120").unwrap()), Appearance::default()).kind;
    let effects = std::mem::take(&mut n.appearance.effects);
    n.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 20.0).into();
    n.appearance.effects = effects;
    let out = export(&line, &ExportOptions::default());
    assert!(out.contains("<feFlood") && !out.contains("<image"), "{out}");
    let (canvas, exported) = (render_artboard(&line), resvg_render(&out, 200, 120));
    let (got, want) = (exported.over_white(100, 55), canvas.over_white(100, 55));
    assert!(want[2] > want[0].saturating_add(200), "the canvas has the shadow of the line: {want:?}");
    assert!(largest_difference(got, want) <= 16, "{got:?}, want {want:?}");
    // A blur of 8 boxes is more than the 500 units that import reads, and is still written for the canvas's box.
    let xml = shadow.replace(r#"stdDeviation="0.01""#, r#"stdDeviation="8 0.01""#);
    line.node_mut(id).unwrap().appearance.effects = vec![Effect { id: "svg.filter".into(), params: json!({ "xml": xml }), visible: true }];
    let out = export(&line, &ExportOptions::default());
    let blur = out.split_once("stdDeviation=\"").and_then(|(_, rest)| rest.split_once(' ')?.0.parse::<f64>().ok());
    assert!(out.contains(r#"primitiveUnits="userSpaceOnUse""#) && blur.is_some_and(|b| b > 500.0), "{out}");
}

/// An SVG filter in a scaled, turned or skewed user space is written live: the filter's user space
/// is a group's transform, and the art is written in document coordinates in a group inside the
/// filter that maps it back, so its stroke keeps its width. Opened again, it is the same effect
/// and draws as the canvas drew it.
#[test]
fn an_exported_turned_filter_opens_as_the_same_effect() {
    let xml = r#"<filter id="m" x="-1" y="-1" width="3" height="3"><feOffset dx="10"/><feColorMatrix type="hueRotate" values="90"/></filter>"#;
    for (scale, axes) in [(2.0, json!([0.8, 0.6, -0.6, 0.8])), (1.0, json!([1.0, 0.0, 0.5, 1.0])), (0.5, serde_json::Value::Null)] {
        let mut d = Document::new(200.0, 120.0);
        let mut n = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(40.0, 20.0, 100.0, 70.0)),
            Appearance::basic(Paint::solid(Color::rgb(0.9, 0.1, 0.1)), Paint::solid(Color::BLACK), 4.0),
        );
        let mut params = json!({ "xml": xml, "scale": scale, "origin": [30.0, 10.0] });
        if !axes.is_null() {
            params["axes"] = axes.clone();
        }
        n.appearance.effects = vec![Effect { id: "svg.filter".into(), params, visible: true }];
        let l = d.layers[0].id;
        d.insert(Some(l), 0, n).unwrap();
        let out = export(&d, &ExportOptions::default());
        assert!(out.contains("<g filter=\"url(#") && !out.contains("<image"), "{out}");
        assert!(out.contains("stroke-width=\"4\""), "the stroke keeps its width: {out}");
        let (back, w) = import_with_report(&out).unwrap();
        assert!(w.is_empty(), "{w:?}");
        let fx = effects(&back);
        assert_eq!(fx.len(), 1, "{out}");
        let num = |v: &serde_json::Value| v.as_f64().unwrap();
        assert!((num(&fx[0].params["scale"]) - scale).abs() < 1e-6, "{:?}", fx[0].params);
        let origin: Vec<f64> = fx[0].params["origin"].as_array().unwrap().iter().map(num).collect();
        assert!((origin[0] - 30.0).abs() < 1e-6 && (origin[1] - 10.0).abs() < 1e-6, "{origin:?}");
        match fx[0].params.get("axes") {
            Some(got) => {
                let got: Vec<f64> = got.as_array().unwrap().iter().map(num).collect();
                let want: Vec<f64> = axes.as_array().unwrap().iter().map(num).collect();
                assert_eq!((got.len(), want.len()), (4, 4), "{got:?}");
                assert!(got.iter().zip(&want).all(|(a, b)| (a - b).abs() < 1e-6), "{got:?}");
            }
            None => assert!(axes.is_null(), "{:?}", fx[0].params),
        }
        assert_similar(&render_artboard(&d), &render_artboard(&back), 40.0, 0.02);
    }
    // A user space stretched 10,000 times along x: the inverse transform holds 0.0001, which the
    // export's three decimals would round to 0, and the art still opens at its place.
    let mut d = Document::new(200.0, 120.0);
    let mut n = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(40.0, 20.0, 100.0, 70.0)),
        Appearance::basic(Paint::solid(Color::rgb(0.9, 0.1, 0.1)), Paint::None, 0.0),
    );
    let xml = r#"<filter id="k"><feColorMatrix type="hueRotate" values="90"/></filter>"#;
    let params = json!({ "xml": xml, "scale": 10.0, "axes": [1000.0, 0.0, 0.0, 1.0] });
    n.appearance.effects = vec![Effect { id: "svg.filter".into(), params, visible: true }];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let out = export(&d, &ExportOptions::default());
    let (back, w) = import_with_report(&out).unwrap();
    assert!(w.is_empty(), "{w:?}");
    let bounds = |d: &Document| art(d).iter().find_map(|n| n.path_data().and_then(|p| p.bounds())).unwrap();
    let (a, b) = (bounds(&d), bounds(&back));
    assert!((a.x0 - b.x0).abs() < 1e-3 && (a.x1 - b.x1).abs() < 1e-3 && (a.y1 - b.y1).abs() < 1e-3, "{a:?} {b:?}: {out}");
}

/// SVG 1.1 export writes an SVG filter's image reference as `xlink:href`, and it imports back.
#[test]
fn an_exported_filter_image_has_an_xlink_reference() {
    let data = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==";
    let xml = format!(r#"<filter id="i"><feImage href="{data}"/><feComposite in2="SourceGraphic" operator="in"/></filter>"#);
    let d = filtered_rect(&xml);
    let svg = export(&d, &ExportOptions::default());
    assert!(svg.contains(&format!(r#"<feImage xlink:href="{data}"/>"#)), "{svg}");
    assert!(!svg.contains(" href="), "{svg}");
    let (back, w) = import_with_report(&svg).unwrap();
    assert!(w.is_empty(), "{w:?}");
    match vectorcraft_effects::raster_effects(&effects(&back)).as_slice() {
        [RasterFx::Pixel(vectorcraft_effects::PixelFx::Svg(f))] => {
            assert!(f.xml().contains(&format!(r#"<feImage href="{data}"/>"#)), "the filter as it is drawn: {}", f.xml())
        }
        other => panic!("{other:?}"),
    }
}

/// An SVG filter whose image's URL has a tab or a line break in its scheme or its data stays an
/// effect, its URL read without them.
#[test]
fn a_filter_image_with_a_tab_in_its_scheme_is_kept() {
    let data = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==";
    let xml = format!(r#"<filter id="i"><feImage href="{data}"/><feComposite in2="SourceGraphic" operator="in"/></filter>"#);
    let svg = export(&filtered_rect(&xml), &ExportOptions::default());
    for scheme in ["da&#9;ta", "da&#13;&#10;ta"] {
        let spelled = svg.replacen("\"data:image/png;base64,iVBOR", &format!("\"{scheme}:image/png;base64,iV&#10;BOR"), 1);
        assert_ne!(spelled, svg);
        let (back, _) = import_with_report(&spelled).unwrap();
        match vectorcraft_effects::raster_effects(&effects(&back)).as_slice() {
            [RasterFx::Pixel(vectorcraft_effects::PixelFx::Svg(f))] => {
                assert!(f.xml().contains(&format!(r#"<feImage href="{data}"/>"#)), "{scheme}: {}", f.xml())
            }
            other => panic!("{scheme}: {other:?}"),
        }
    }
}

#[test]
fn a_kept_list_rewrites_a_region_only_within_the_xml_limit() {
    let moved = r#"<filter id="moved" filterUnits="userSpaceOnUse" x="0" y="0" width="200" height="120"><feOffset dx="60"/></filter>"#;
    let start = r#"<filter id="large"><feColorMatrix type="hueRotate" values="120" result=""#;
    let end = r#""/></filter>"#;
    let padding = "a".repeat(vectorcraft_doc::SvgFilter::MAX_XML - 16 - start.len() - end.len());
    let large = format!("{start}{padding}{end}");
    assert_eq!(vectorcraft_effects::svg_filter::check(&large).unwrap(), "large");
    let open_list = |list| open(&format!(r#"<defs>{moved}{large}</defs><rect x="30" y="30" width="40" height="60" filter="{list}"/>"#));
    let (d, warnings) = open_list("url(#moved) url(#large)");
    assert!(warnings.is_empty(), "{warnings:?}");
    let fx = effects(&d);
    assert_eq!(fx.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["svg.filter", "svg.filter"]);
    assert_eq!(fx[0].params["xml"].as_str(), Some(moved));
    assert!(fx[1].params["xml"].as_str() == Some(large.as_str()), "the large filter keeps its XML");

    let (d, warnings) = open_list("blur(2px) url(#large)");
    assert!(matches!(warnings.as_slice(), [w] if w.contains("isn't supported")), "{warnings:?}");
    assert!(effect_ids(&d).is_empty());
}

/// SVG export writes a filter only in a form SVG import reads back. A filter at the size limit,
/// whose id or region written out would make it longer, is left out of the SVG with the other pixel
/// effects (exports that turn pixel effects into images draw it as an image), and the SVG opens
/// without a filter that import can't read.
#[test]
fn an_exported_filter_is_one_import_reads_back() {
    let max = vectorcraft_doc::SvgFilter::MAX_XML;
    let close = r#""/><feComposite in2="SourceGraphic" operator="in"/></filter>"#;
    let short_id = r##"<filter id="r"><feFlood flood-color="#ff0000" result=""##;
    let measured =
        r##"<filter id="r" filterUnits="userSpaceOnUse" x="-10%" y="-10%" width="120%" height="120%"><feFlood flood-color="#ff0000" result=""##;
    for open in [short_id, measured] {
        let xml = format!("{open}{}{close}", "a".repeat(max - open.len() - close.len()));
        let d = filtered_rect(&xml);
        assert_eq!(effects(&d).len(), 1);
        let svg = export(&d, &ExportOptions::default());
        assert!(!svg.contains("<filter"), "{open}");
        let (_, w) = import_with_report(&svg).unwrap();
        assert!(w.is_empty(), "{open}: {w:?}");
    }
    // A shorter one is written and read back.
    let xml = format!("{short_id}{}{close}", "a".repeat(max - 64 - short_id.len() - close.len()));
    let svg = export(&filtered_rect(&xml), &ExportOptions::default());
    let (back, w) = import_with_report(&svg).unwrap();
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(effects(&back).iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["svg.filter"]);
}

/// With the Latin-1 encoding, export writes each character past U+00FF as a character reference,
/// which import counts as text. A filter is measured with those references in either encoding: one
/// that passes the limit with them is left out of both, and one that fits with them is written live
/// in Latin-1 and read back.
#[test]
fn an_exported_filter_counts_the_references_latin1_writes() {
    let open = r##"<filter id="r"><feFlood flood-color="#ff0000" result=""##;
    let close = r#""/><feComposite in2="SourceGraphic" operator="in"/></filter>"#;
    let max = vectorcraft_doc::SvgFilter::MAX_XML;
    let latin1 = ExportOptions { encoding: vectorcraft_svg::Encoding::Latin1, ..ExportOptions::default() };
    // `国` takes three bytes as UTF-8 and eight as `&#x56FD;`.
    let xml = format!("{open}{}{close}", "\u{56FD}".repeat((max / 2 - open.len() - close.len()) / 3));
    let d = filtered_rect(&xml);
    assert_eq!(effects(&d).len(), 1);
    assert!(!export(&d, &ExportOptions::default()).contains("<filter"), "its references pass the limit");
    let svg = export(&d, &latin1);
    assert!(!svg.contains("<filter"), "its references pass the limit");
    let (_, w) = import_with_report(&svg).unwrap();
    assert!(w.is_empty(), "{w:?}");
    // One that fits with its references.
    let xml = format!("{open}{}{close}", "\u{56FD}".repeat((max - 64 - open.len() - close.len()) / 8));
    let svg = export(&filtered_rect(&xml), &latin1);
    assert!(svg.contains("&#x56FD;"), "the references are written");
    let (back, w) = import_with_report(&svg).unwrap();
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(effects(&back).iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["svg.filter"]);
}

/// SVG 1.1 has no `feDropShadow`: export writes the SVG 1.1 primitives it stands for, which draw
/// as the canvas draws the shadow and import back as a filter that draws the same.
#[test]
fn an_exported_svg_drop_shadow_is_svg_1_1_and_draws_as_the_canvas_does() {
    let xml = r##"<filter id="s" filterUnits="userSpaceOnUse" x="0" y="0" width="200" height="120"><feDropShadow dx="12" dy="9" stdDeviation="3" flood-color="#0040ff" flood-opacity="0.7"/></filter>"##;
    let d = filtered_rect(xml);
    let svg = export(&d, &ExportOptions::default());
    assert!(!svg.contains("feDropShadow") && svg.contains("<feGaussianBlur") && svg.contains("<feMerge"), "{svg}");
    let canvas = render_artboard(&d);
    // The shadow, beside the art.
    let [r, g, b] = canvas.over_white(105, 75);
    assert!(b > 150 && r < 200 && g < 200, "{:?}", [r, g, b]);
    assert_similar(&canvas, &resvg_render(&svg, 200, 120), 40.0, 0.02);
    let (back, w) = import_with_report(&svg).unwrap();
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(effects(&back).iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["svg.filter"]);
    assert_similar(&canvas, &render_artboard(&back), 40.0, 0.02);
}

#[test]
fn a_group_filter_paints_at_full_opacity_over_its_translucent_child() {
    let source = svg(r##"<defs><filter id="f"><feFlood flood-color="#0040ff"/></filter></defs>
        <g filter="url(#f)"><rect x="40" y="20" width="60" height="50" opacity="0.5"/></g>"##);
    let (doc, warnings) = import_with_report(&source).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let actual = render_artboard(&doc).over_white(65, 45);
    let expected = resvg_render(&source, 200, 120).over_white(65, 45);
    let [red, green, blue] = actual;
    let [expected_red, expected_green, expected_blue] = expected;
    assert!(red.abs_diff(expected_red) < 8, "red: {actual:?} != {expected:?}");
    assert!(green.abs_diff(expected_green) < 8, "green: {actual:?} != {expected:?}");
    assert!(blue.abs_diff(expected_blue) < 8, "blue: {actual:?} != {expected:?}");
}

#[test]
fn an_outer_filter_region_clips_effects_inside_its_translucent_child() {
    let body = r##"<defs>
        <filter id="inner" filterUnits="userSpaceOnUse" x="-100" y="-100" width="400" height="320">
          <feDropShadow dx="50" dy="0" stdDeviation="2" flood-color="blue"/>
        </filter>
        <filter id="outer" filterUnits="userSpaceOnUse" OUTER_REGION>
          <feGaussianBlur stdDeviation="1"/>
        </filter>
        </defs>
        <g filter="url(#outer)"><g id="Faded" opacity="0.5">
          <rect x="40" y="40" width="20" height="20" filter="url(#inner)"/>
        </g></g>"##;
    let (doc, warnings) = open(&body.replace("OUTER_REGION", r#"x="10" y="0" width="90" height="120""#));
    assert!(warnings.is_empty(), "{warnings:?}");
    let image = render_artboard(&doc);
    let [r, g, b] = image.over_white(95, 50);
    assert!(r < 220 && g < 220 && b > 240, "shadow inside the region: {r}, {g}, {b}");
    assert_eq!(image.over_white(105, 50), [255, 255, 255], "shadow outside the region");

    // The region has room for the rightward shadow, with less room to the left.
    let (doc, warnings) = open(&body.replace("OUTER_REGION", r#"x="20" y="0" width="110" height="120""#));
    assert!(warnings.is_empty(), "{warnings:?}");
    let id = art(&doc)[0].id;
    assert_eq!(
        doc.bounds_of(&[id], false),
        Some(Rect::new(40.0, 40.0, 60.0, 60.0)),
        "a region that contains the paint leaves tight selection bounds"
    );
}

/// The region of a filter cuts the shadow of an opaque object that the filter stays around, and that of one
/// of several objects or of an object in a symbol.
#[test]
fn an_outer_filter_region_clips_the_shadows_of_opaque_objects() {
    let shadowed = r##"<rect x="40" y="40" width="20" height="20" filter="url(#inner)"/>"##;
    for (case, marker, objects) in [
        ("one object", r#"data-vc-from-outline="true""#, shadowed.to_string()),
        ("two objects", "", format!(r#"{shadowed}<rect x="20" y="5" width="10" height="10"/>"#)),
        ("an object in a symbol", "", format!(r##"<symbol id="S" overflow="visible">{shadowed}</symbol><use href="#S"/>"##)),
    ] {
        let (doc, warnings) = open(&format!(
            r##"<defs>
            <filter id="inner" filterUnits="userSpaceOnUse" x="-100" y="-100" width="400" height="320">
              <feDropShadow dx="50" dy="0" stdDeviation="2" flood-color="blue"/>
            </filter>
            <filter id="outer" filterUnits="userSpaceOnUse" x="10" y="0" width="90" height="120" {marker}>
              <feGaussianBlur stdDeviation="1"/>
            </filter>
            </defs>
            <g filter="url(#outer)">{objects}</g>"##
        ));
        assert!(warnings.is_empty(), "{case}: {warnings:?}");
        let image = render_artboard(&doc);
        let [r, g, b] = image.over_white(95, 50);
        assert!(r < 220 && g < 220 && b > 240, "{case}: the shadow inside the region: {r}, {g}, {b}");
        assert_eq!(image.over_white(105, 50), [255, 255, 255], "{case}: the shadow outside the region");
    }
}

#[test]
fn an_opacity_mask_region_clips_a_retained_childs_shadow() {
    // The filters' own regions have room for all they paint, so only the mask's region cuts.
    let (doc, warnings) = open(
        r##"<defs>
        <filter id="inner" filterUnits="userSpaceOnUse" x="-100" y="-100" width="400" height="320">
          <feDropShadow dx="50" dy="0" stdDeviation="2"/>
        </filter>
        <filter id="outer" filterUnits="userSpaceOnUse" x="-100" y="-100" width="400" height="320">
          <feGaussianBlur stdDeviation="1"/>
        </filter>
        <mask id="m" mask-type="alpha" maskUnits="userSpaceOnUse" x="0" y="0" width="100" height="120">
          <rect x="5" y="5" width="10" height="10"/>
          <g filter="url(#outer)"><g id="Faded" opacity="0.5">
            <rect x="40" y="40" width="20" height="20" filter="url(#inner)"/>
          </g></g>
        </mask></defs>
        <rect width="200" height="120" mask="url(#m)"/>"##,
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    let image = render_artboard(&doc);
    assert!(image.over_white(95, 50)[0] < 230, "the shadow shows inside the mask region");
    assert_eq!(image.over_white(105, 50), [255, 255, 255], "the mask region cuts the shadow");
}

fn mask_effect_ids(doc: &Document) -> Vec<String> {
    let mut ids = vec![];
    let mask = art(doc)[0].extras().mask.as_ref().expect("a mask");
    mask.art.walk(&mut |n| ids.extend(n.appearance.effects.iter().map(|e| e.id.clone())));
    ids
}

const BOOSTED_BLACK_SHADOW: &str = r#"<feOffset in="SourceAlpha" dx="50"/><feGaussianBlur stdDeviation="2"/><feColorMatrix values="0 0 0 0 0  0 0 0 0 0  0 0 0 0 0  0 0 0 2 0" result="p"/><feMerge><feMergeNode in="p"/><feMergeNode in="SourceGraphic"/></feMerge>"#;

/// Only the alpha of an alpha mask's art counts (<https://www.w3.org/TR/css-masking-1/#the-mask-type>),
/// so its black shadows and glows show the masked object as white ones would, whatever their blend mode.
#[test]
fn shadows_and_glows_in_an_alpha_mask_count_by_their_alpha() {
    let shadow = r#"<feDropShadow dx="50" dy="0" stdDeviation="2"/>"#;
    // The object's own colors with all of them taken away.
    let darkness = r#"<feGaussianBlur in="SourceGraphic" stdDeviation="2"/><feOffset dx="50"/><feComponentTransfer result="p"><feFuncR type="linear" slope="0"/><feFuncG type="linear" slope="0"/><feFuncB type="linear" slope="0"/></feComponentTransfer><feMerge><feMergeNode in="p"/><feMergeNode in="SourceGraphic"/></feMerge>"#;
    let outer = r#"<feGaussianBlur in="SourceAlpha" stdDeviation="4" result="b"/><feFlood flood-color="black"/><feComposite in2="b" operator="in" result="p"/><feMerge><feMergeNode in="p"/><feMergeNode in="SourceGraphic"/></feMerge>"#;
    let inner = r#"<feComponentTransfer in="SourceAlpha" result="s"><feFuncA type="linear" slope="255"/></feComponentTransfer><feGaussianBlur in="s" stdDeviation="2" result="b"/><feFlood flood-color="black"/><feComposite in2="b" operator="in"/><feComposite in2="s" operator="in" result="p"/><feMerge><feMergeNode in="SourceGraphic"/><feMergeNode in="p"/></feMerge>"#;
    // The shadow lies at x 90 to 110, its left half over a rectangle of the mask.
    for (id, blend, filter, points) in [
        ("stylize.dropShadow", "normal", BOOSTED_BLACK_SHADOW, [(95, 50), (105, 50)]),
        ("stylize.dropShadow", "normal", shadow, [(95, 50), (105, 50)]),
        ("stylize.dropShadow", "difference", shadow, [(95, 50), (105, 50)]),
        ("stylize.dropShadow", "normal", darkness, [(95, 50), (105, 50)]),
        ("stylize.outerGlow", "normal", outer, [(38, 50), (62, 50)]),
        ("stylize.innerGlow", "normal", inner, [(50, 50), (55, 50)]),
    ] {
        // Over opaque art an Inner Glow adds no alpha. Over this it doubles it.
        let opacity = if id == "stylize.innerGlow" { 0.5 } else { 1.0 };
        let body = format!(
            r##"<defs><filter id="f" data-vc-blend="{blend}" filterUnits="userSpaceOnUse" x="-100" y="-100" width="400" height="320" color-interpolation-filters="sRGB">{filter}</filter>
            <mask id="m" mask-type="alpha" maskUnits="userSpaceOnUse" x="0" y="0" width="200" height="120">
              <rect x="90" y="40" width="10" height="20"/><rect x="40" y="40" width="20" height="20" fill-opacity="{opacity}" filter="url(#f)"/>
            </mask></defs><rect width="200" height="120" mask="url(#m)"/>"##
        );
        let (doc, warnings) = open(&body);
        let approximated = warnings.iter().filter(|w| w.contains("approximated")).count();
        assert_eq!((warnings.len(), approximated), if filter == BOOSTED_BLACK_SHADOW { (1, 1) } else { (0, 0) }, "{id} {blend}: {warnings:?}");
        assert_eq!(mask_effect_ids(&doc), [id], "{blend}");
        let (canvas, reference) = (render_artboard(&doc), resvg_render(&svg(&body), 200, 120));
        for (x, y) in points {
            let (got, want) = (canvas.over_white(x, y)[0], reference.over_white(x, y)[0]);
            assert!(want < 200, "{id} {blend} shows at {x}, {y}: {want}");
            assert!(got.abs_diff(want) <= 16, "{id} {blend} at {x}, {y}: {got}, want {want}");
        }
    }
}

#[test]
fn uneven_shadows_in_an_alpha_mask_use_live_effects_only_when_they_paint_nonwhite() {
    let zero_darkness = r#"<feGaussianBlur in="SourceGraphic" stdDeviation="2 20"/>
        <feOffset dx="50" result="p"/>
        <feMerge><feMergeNode in="p"/><feMergeNode in="SourceGraphic"/></feMerge>"#;
    let darkness = r#"<feGaussianBlur in="SourceGraphic" stdDeviation="2 20"/>
        <feOffset dx="50"/>
        <feComponentTransfer result="p">
          <feFuncR type="linear" slope="0"/>
          <feFuncG type="linear" slope="0"/>
          <feFuncB type="linear" slope="0"/>
        </feComponentTransfer>
        <feMerge><feMergeNode in="p"/><feMergeNode in="SourceGraphic"/></feMerge>"#;
    for (case, filter, id) in [
        ("white", r#"<feDropShadow dx="50" dy="0" stdDeviation="2 20" flood-color="white"/>"#, "svg.filter"),
        ("black", r#"<feDropShadow dx="50" dy="0" stdDeviation="2 20" flood-color="black"/>"#, "stylize.dropShadow"),
        ("transparent black", r#"<feDropShadow dx="50" dy="0" stdDeviation="2 20" flood-color="black" flood-opacity="0"/>"#, "svg.filter"),
        ("Darkness", darkness, "stylize.dropShadow"),
        ("zero Darkness", zero_darkness, "svg.filter"),
    ] {
        let (doc, warnings) = open(&format!(
            r##"<defs>
            <filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="200" height="120" color-interpolation-filters="sRGB">
              {filter}
            </filter>
            <mask id="m" mask-type="alpha" maskUnits="userSpaceOnUse" x="0" y="0" width="200" height="120">
              <rect x="40" y="40" width="20" height="20" fill="white" filter="url(#f)"/>
            </mask></defs><rect width="200" height="120" mask="url(#m)"/>"##
        ));
        assert_eq!(mask_effect_ids(&doc), [id], "{case}");
        if id == "svg.filter" {
            assert!(warnings.is_empty(), "{case}: {warnings:?}");
        } else {
            assert!(matches!(warnings.as_slice(), [w] if w.contains("approximated")), "{case}: {warnings:?}");
        }
    }
}

#[test]
fn the_filter_region_clips_an_approximated_shadow_in_an_alpha_mask() {
    let body = format!(
        r##"<defs>
        <filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="100" height="120">{BOOSTED_BLACK_SHADOW}</filter>
        <mask id="m" mask-type="alpha" maskUnits="userSpaceOnUse" x="0" y="0" width="200" height="120">
          <rect x="40" y="40" width="20" height="20" fill="white" filter="url(#f)"/>
        </mask></defs><rect width="200" height="120" mask="url(#m)"/>"##
    );
    let (doc, warnings) = open(&body);
    assert_eq!(mask_effect_ids(&doc), ["stylize.dropShadow"]);
    assert!(matches!(warnings.as_slice(), [w] if w.contains("approximated")), "{warnings:?}");
    let image = render_artboard(&doc);
    assert!(image.over_white(95, 50)[0] < 200, "the shadow shows inside the filter region");
    assert_eq!(image.over_white(105, 50), [255, 255, 255], "the filter region cuts the shadow");

    let (doc, warnings) = open(&body.replace(r#"mask-type="alpha""#, r#"mask-type="luminance""#));
    assert_eq!(mask_effect_ids(&doc), ["svg.filter"]);
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn symbols_and_effects_export_import_export_is_stable() {
    // A doc with a symbol instance carrying a shadow: export → import → export is stable.
    let mut d = Document::new(200.0, 120.0);
    let dot = Node::path(
        d.alloc_id(),
        shapes::ellipse(Rect::new(0.0, 0.0, 20.0, 20.0)),
        Appearance::basic(Paint::solid(Color::rgb8(200, 30, 30)), Paint::None, 0.0),
    );
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Dot".into(), art: Arc::new(dot) });
    let l = d.layers[0].id;
    for x in [10.0, 60.0] {
        let id = d.alloc_id();
        d.insert(Some(l), usize::MAX, Node::new(id, NodeKind::SymbolInstance { symbol: "Dot".into(), xf: craft_geom::Affine::translate((x, 40.0)) }))
            .unwrap();
    }
    let mut blurred = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(120.0, 30.0, 180.0, 90.0)), Appearance::default_art());
    blurred.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({"x": 3.0, "y": 3.0, "blur": 2.0}), visible: true });
    d.insert(Some(l), usize::MAX, blurred).unwrap();
    let opts = ExportOptions { object_ids: vectorcraft_svg::ObjectIds::Minimal, ..Default::default() };
    let first = export(&d, &opts);
    let second = export(&import(&first).unwrap(), &opts);
    let strip = |s: &str| s.lines().filter(|l| !l.contains("<title>")).collect::<Vec<_>>().join("\n");
    assert_eq!(strip(&first), strip(&second));
}
