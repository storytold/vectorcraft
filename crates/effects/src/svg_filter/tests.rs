use craft_geom::{Affine, Point, Rect};
use serde_json::json;
use vectorcraft_doc::Effect;

use super::*;
use crate::pixel::Channels;
use crate::{PixelFx, RasterFx, raster_effects};

/// A `w` × `h` raster whose pixels are `px` points wide (origin top-left), at a raster effects
/// resolution whose pixels are `line` points wide.
fn space(w: usize, h: usize, px: f64, line: f64) -> PixelSpace {
    let (wd, hd) = (w as f64 * px, h as f64 * px);
    PixelSpace {
        to_doc: Affine::scale(px),
        px,
        center: Point::new(wd / 2.0, hd / 2.0),
        size: craft_geom::Vec2::new(wd, hd),
        painted: None,
        channels: Channels::Rgb,
        line,
        extent: 0.5 * wd.hypot(hd),
    }
}

/// `w` × `h` premultiplied pixels: `f(x, y)` each.
fn image(w: usize, h: usize, f: impl Fn(usize, usize) -> [u8; 4]) -> Vec<u8> {
    (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).flat_map(|(x, y)| f(x, y)).collect()
}

fn at(d: &[u8], w: usize, x: usize, y: usize) -> [u8; 4] {
    let i = (y * w + x) * 4;
    [d[i], d[i + 1], d[i + 2], d[i + 3]]
}

/// The effect `svg.filter` with `params`, as the renderer reads it.
fn filter(params: serde_json::Value) -> SvgFilterFx {
    let e = Effect { id: SVG_FILTER.into(), params, visible: true };
    match raster_effects(&[e]).first() {
        Some(RasterFx::Pixel(PixelFx::Svg(f))) => f.clone(),
        other => panic!("{other:?}"),
    }
}

/// A blue square of `size` pixels inset by `inset` in a transparent raster `w` wide.
fn blue_square(w: usize, inset: usize) -> Vec<u8> {
    image(w, w, |x, y| if (inset..w - inset).contains(&x) && (inset..w - inset).contains(&y) { [0, 0, 255, 255] } else { [0; 4] })
}

const RED_FLOOD: &str = r##"<filter id="Red"><feFlood flood-color="#ff0000"/><feComposite in2="SourceGraphic" operator="in"/></filter>"##;

/// Only a blur that the last primitive reads, directly or through others, blurs the filter's result.
#[test]
fn a_filter_blurs_when_a_blur_reaches_its_result() {
    for (primitives, blurs) in [
        (r#"<feGaussianBlur stdDeviation="4 8"/>"#, true),
        (r#"<feGaussianBlur stdDeviation="0"/>"#, false),
        ("<feGaussianBlur/>", false),
        (r#"<feGaussianBlur stdDeviation="4 4 4"/>"#, false),
        (r#"<feGaussianBlur stdDeviation="-4"/>"#, false),
        (r#"<feDropShadow dx="2"/>"#, true),
        (r#"<feDropShadow dx="2" stdDeviation="0"/>"#, false),
        (r#"<feGaussianBlur stdDeviation="4"/><feOffset dx="2"/>"#, true),
        (r#"<feGaussianBlur stdDeviation="4"/><feOffset in="SourceGraphic" dx="2"/>"#, false),
        (r#"<feGaussianBlur stdDeviation="4"/><feFlood/>"#, false),
        (r#"<feGaussianBlur stdDeviation="4" result="b"/><feFlood/><feComposite in2="b" operator="in"/>"#, true),
        (r#"<feGaussianBlur stdDeviation="4" result="b"/><feMerge><feMergeNode in="SourceGraphic"/><feMergeNode in="b"/></feMerge>"#, true),
        (r#"<feGaussianBlur stdDeviation="4" result="b"/><feMerge><feMergeNode in="SourceGraphic"/></feMerge>"#, false),
        // A primitive whose subregion has no size is clear, and the ones after it still run.
        (r#"<feFlood/><feOffset width="0"/><feGaussianBlur stdDeviation="4"/>"#, true),
        (r#"<feFlood/><feMergeNode height="0%"/><feGaussianBlur stdDeviation="4"/>"#, true),
        (r#"<feFlood/><feGaussianBlur x="1" width="-2" stdDeviation="4"/>"#, false),
        (r#"<feGaussianBlur stdDeviation="4"/><feOffset width="0"/><feOffset/>"#, false),
        (r#"<feGaussianBlur stdDeviation="4"/><feFlood width="0"/>"#, false),
        (r#"<feFlood/><feOffset width="50%"/><feGaussianBlur stdDeviation="4"/>"#, true),
        (r#"<feFlood/><feOffset x="1000" width="0.001%"/><feGaussianBlur stdDeviation="4"/>"#, true),
    ] {
        let f = filter(json!({ "xml": format!(r#"<filter id="f">{primitives}</filter>"#) }));
        assert_eq!(f.blurs(), blurs, "{primitives}");
    }
}

/// The widest blur of a filter, which makes its canvas coarser at high zoom, can be a shadow's default one.
#[test]
fn a_filters_blur_includes_the_default_shadow_deviation() {
    for (primitive, expected) in [
        ("<feDropShadow/>", 2.0),
        (r#"<feDropShadow stdDeviation="2"/>"#, 2.0),
        ("<feGaussianBlur/>", 0.0),
        (r#"<feGaussianBlur stdDeviation="3 5"/>"#, 5.0),
        (r#"<feGaussianBlur stdDeviation="3 5 9"/>"#, 0.0),
    ] {
        let xml = format!(r#"<filter id="f">{primitive}</filter>"#);
        assert_eq!(filter(json!({ "xml": xml })).blur, expected, "{primitive}");
    }
}

#[test]
fn check_names_a_filter_by_its_id() {
    assert_eq!(check(RED_FLOOD), Ok("Red".into()));
    assert_eq!(check(&format!("  {RED_FLOOD}\n")), Ok("Red".into()), "spaces around the element");
    let linked = r#"<filter id=" Shadow 1 "><feImage xlink:href="data:image/png;base64,AAAA"/></filter>"#;
    assert_eq!(check(linked), Ok("Shadow 1".into()), "the xlink prefix is declared for it");
}

#[test]
fn check_refuses_what_is_not_one_drawable_filter() {
    for (xml, why) in [
        ("", "give one <filter> element"),
        ("<filter id=\"a\">", "isn't valid XML"),
        ("<g id=\"a\"><feFlood/></g>", "give one <filter> element"),
        ("<filter id=\"a\"><feFlood/></filter><filter id=\"b\"><feFlood/></filter>", "give one <filter> element"),
        ("text<filter id=\"a\"><feFlood/></filter>", "give one <filter> element"),
        ("<filter><feFlood/></filter>", "needs an id"),
        ("<filter id=\"  \"><feFlood/></filter>", "needs an id"),
        ("<filter id=\"a\"></filter>", "no primitives"),
        ("<filter id=\"a\"><feTurbulence numOctaves=\"11\"/></filter>", "numOctaves is at most 10"),
        ("<filter id=\"a\"><feConvolveMatrix order=\"3 12\" kernelMatrix=\"1\"/></filter>", "order is at most 9"),
        ("<filter id=\"a\"><feConvolveMatrix order=\"65536+65536\" kernelMatrix=\"1\"/></filter>", "order is at most 9"),
        ("<filter id=\"a\"><feConvolveMatrix order=\"3 x\" kernelMatrix=\"1\"/></filter>", "order is at most 9"),
        ("<filter id=\"a\"><notAPrimitive/></filter>", "<notAPrimitive> isn't an element of an SVG filter"),
        ("<filter id=\"a\"><feOffset/><script>alert(1)</script></filter>", "<script> isn't an element"),
        ("<filter id=\"a\"><feMerge><feMergeNode/><a/></feMerge></filter>", "<a> isn't an element"),
        ("<filter id=\"a\" onload=\"x()\"><feOffset/></filter>", "no event attributes such as onload"),
        ("<filter id=\"a\"><feOffset ONCLICK=\"x()\"/></filter>", "no event attributes such as ONCLICK"),
        ("<filter id=\"a\"><feImage xlink:href=\"javascript:x()\"/></filter>", "WebP data: URLs"),
        ("<filter id=\"a\"><feImage href=\"photo.png\"/></filter>", "WebP data: URLs"),
        ("<filter id=\"a\"><feImage href=\"data:image/svg+xml;base64,PHN2Zy8+\"/></filter>", "WebP data: URLs"),
        ("<filter id=\"a\"><feImage href=\"data:application/gzip;base64,H4sI\"/></filter>", "WebP data: URLs"),
        ("<filter id=\"a\"><feImage href=\"data:;base64,AAAA\"/></filter>", "WebP data: URLs"),
        ("<filter id=\"a\" width=\"0\"><feOffset/></filter>", "can't be drawn"),
    ] {
        let e = check(xml).expect_err(xml);
        assert!(e.contains(why), "{xml}: {e}");
    }
    let many = format!("<filter id=\"a\">{}</filter>", "<feOffset/>".repeat(MAX_PRIMITIVES + 1));
    assert!(check(&many).is_err_and(|e| e.contains("at most 64 primitives")));
    let titled = format!("<filter id=\"a\"><title>T</title><desc>D</desc>{}</filter>", "<feOffset/>".repeat(MAX_PRIMITIVES));
    assert_eq!(check(&titled), Ok("a".into()), "a title and a description aren't primitives");
    assert!(check("<filter id=\"a\"><title>T</title></filter>").is_err_and(|e| e.contains("no primitives")));
    let long = format!("<filter id=\"{}\"><feOffset/></filter>", "x".repeat(MAX_NAME + 1));
    assert!(check(&long).is_err_and(|e| e.contains("at most 255 characters")));
    let big = format!("<filter id=\"a\"><feOffset/><!--{}--></filter>", " ".repeat(SvgFilter::MAX_XML));
    assert!(check(&big).is_err_and(|e| e.contains("at most 64 KB")));
}

#[test]
fn with_id_renames_only_the_filter() {
    let xml = r#"<filter id="Old" x="0"><feOffset result="Old"/></filter>"#;
    assert_eq!(with_id(xml, "New").as_deref(), Some(r#"<filter id="New" x="0"><feOffset result="Old"/></filter>"#));
    assert_eq!(around_id(xml), Some((r#"<filter id=""#, r#"" x="0"><feOffset result="Old"/></filter>"#)));
    assert_eq!(with_id("<filter><feOffset/></filter>", "New"), None);
}

#[test]
fn filters_in_lists_the_documents_filters_it_takes() {
    let svg = format!(
        "<?xml version=\"1.0\"?><!DOCTYPE svg PUBLIC \"-//W3C//DTD SVG 1.1//EN\" \"http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd\"><svg xmlns=\"http://www.w3.org/2000/svg\"><defs>{RED_FLOOD}<filter id=\"Empty\"/><filter id=\"Off\"><feOffset dx=\"2\"/></filter></defs></svg>"
    );
    let (found, skipped) = filters_in(&svg);
    assert_eq!(found.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["Red", "Off"]);
    assert_eq!(found[0].1, RED_FLOOD, "each filter's XML as it is written");
    assert_eq!(skipped, 1, "the filter without primitives");
}

/// [`filters_of`] on `svg` read as SVG import reads it (with DTDs).
fn filters_in(svg: &str) -> (Vec<(String, String)>, usize) {
    let doc = roxmltree::Document::parse_with_options(svg, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).unwrap();
    filters_of(&doc, svg, usize::MAX, |_| false)
}

#[test]
fn filters_of_stops_at_the_room_left_and_skips_taken_and_styled_filters() {
    let many = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\">{}</svg>",
        (0..200).map(|i| format!("<filter id=\"f{i}\"><feOffset/></filter>")).collect::<String>()
    );
    let doc = roxmltree::Document::parse(&many).unwrap();
    let (found, skipped) = filters_of(&doc, &many, 3, |name| name == "f1");
    assert_eq!(found.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["f0", "f2", "f3"]);
    assert_eq!(skipped, 197);
    // A filter whose look comes from the document's styles isn't taken.
    for styled in [
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><style>.r{flood-color:red}</style><filter id=\"a\"><feFlood class=\"r\"/></filter></svg>",
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><filter id=\"a\"><feFlood flood-color=\"currentColor\"/></filter></svg>",
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><filter id=\"a\"><feFlood flood-color=\"CURRENTcolor\"/></filter></svg>",
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><defs color-interpolation-filters=\"sRGB\"><filter id=\"a\"><feGaussianBlur stdDeviation=\"2\"/></filter></defs></svg>",
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><style>@media screen { feFlood { flood-color: red } }</style><filter id=\"a\"><feFlood/></filter></svg>",
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><style>#a feOffset{dx:2}</style><filter id=\"a\"><feOffset/></filter></svg>",
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><style>.s { content: \"{ /*\" } feFlood { flood-color: red }</style><filter id=\"a\"><feFlood/></filter></svg>",
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><style>.outer { fill: blue; &amp; #a { color: red } }</style><filter id=\"a\"><feFlood/></filter></svg>",
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><style>@scope (#a) { :scope { color: red } }</style><filter id=\"a\"><feFlood/></filter></svg>",
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><style>svg { color-interpolation-filters: sRGB }</style><filter id=\"a\"><feGaussianBlur stdDeviation=\"2\"/></filter></svg>",
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><style>feFlood[data-t=\\;] { flood-color: red }</style><filter id=\"a\"><feFlood/></filter></svg>",
        // The quote is in the comment, so it starts no string.
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><style>/*/ \" */ feFlood { flood-color: red }</style><filter id=\"a\"><feFlood/></filter></svg>",
        // A comment and a string that a sheet leaves open end with that sheet.
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><style>/* open</style><style>feFlood { flood-color: red }</style><filter id=\"a\"><feFlood/></filter></svg>",
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><style>.s { content: 'open</style><style>feFlood { flood-color: red }</style><filter id=\"a\"><feFlood/></filter></svg>",
    ] {
        let doc = roxmltree::Document::parse(styled).unwrap();
        assert_eq!(filters_of(&doc, styled, usize::MAX, |_| false), (vec![], 1), "{styled}");
    }
    // A style sheet for the shapes alone (as CSS export writes), applying the filter to them
    // included, doesn't reach the filter.
    for shapes in [
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><style>.cls-1{fill:#f00}</style><filter id=\"a\"><feOffset/></filter></svg>",
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><style>/* #a */ .shape { filter: url(#a) }</style><filter id=\"a\"><feOffset/></filter></svg>",
        // An identifier named currentColor takes no color.
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><filter id=\"currentColor\"><feOffset result=\"currentColor\"/></filter></svg>",
    ] {
        let doc = roxmltree::Document::parse(shapes).unwrap();
        assert_eq!(filters_of(&doc, shapes, usize::MAX, |_| false).0.len(), 1, "{shapes}");
    }
}

#[test]
fn deeply_nested_filters_are_refused_before_they_are_parsed() {
    let deep = format!("<filter id=\"a\"><feMerge>{}<feMergeNode/>{}</feMerge></filter>", "<g>".repeat(20), "</g>".repeat(20));
    assert!(check(&deep).is_err_and(|e| e.contains("nest at most 16 deep")));
    assert_eq!(with_id(&deep, "b"), None);
    let e = Effect { id: SVG_FILTER.into(), params: json!({ "xml": deep }), visible: true };
    assert!(raster_effects(&[e]).is_empty(), "drawn without it");
    // Markup in comments, CDATA and attribute values doesn't count.
    let quoted =
        format!("<filter id=\"a\" x=\"{}\"><!--{}--><feOffset/><![CDATA[{}]]></filter>", "&lt;g>".repeat(20), "<g>".repeat(20), "<g>".repeat(20));
    assert_eq!(check(&quoted), Ok("a".into()));
    let gt = format!("<filter id=\"a\" title='{}'>{}<feOffset/></filter>", "x>".repeat(20), "<!-- > -->".repeat(3));
    assert_eq!(check(&gt), Ok("a".into()));
}

/// Tags in a comment or an instruction are its text, wherever the first `>` in it is.
#[test]
fn the_nesting_limit_skips_comments_and_instructions_whole() {
    for (open, close) in [("<!-->", "-->"), ("<?a >", "?>")] {
        let end = format!("{open}</feMerge>{close}");
        let deep = format!("<filter id=\"a\">{}{}</filter>", format!("<feMerge>{end}").repeat(MAX_DEPTH), "</feMerge>".repeat(MAX_DEPTH));
        // The parser finds the filter and every feMerge in it, one in another.
        let (wrapped, _) = wrap(&deep);
        let doc = roxmltree::Document::parse(&wrapped).unwrap();
        let depth =
            doc.descendants().filter(|n| n.has_tag_name((SVG_NS, "feMerge"))).map(|n| n.ancestors().filter(|a| a.is_element()).count() - 1).max();
        assert_eq!(depth, Some(MAX_DEPTH + 1), "{open}");
        assert!(check(&deep).is_err_and(|e| e.contains("nest at most 16 deep")), "{open}");
        assert_eq!(with_id(&deep, "b"), None, "{open}");
        // Start tags there add no depth.
        let flat = format!("<filter id=\"a\">{open}{}{close}<feOffset/></filter>", "<g>".repeat(MAX_DEPTH));
        assert_eq!(check(&flat), Ok("a".into()), "{open}");
    }
}

#[test]
fn a_filter_replaces_the_pixels_with_its_result() {
    let w = 20;
    let mut data = blue_square(w, 5);
    filter(json!({ "xml": RED_FLOOD })).apply(&mut data, w, w, &space(w, w, 1.0, 1.0));
    assert_eq!(at(&data, w, 10, 10), [255, 0, 0, 255], "inside: the flood, cut to the source");
    assert_eq!(at(&data, w, 1, 1), [0; 4], "outside the source");
}

#[test]
fn lengths_are_in_points_times_scale() {
    let w = 40;
    let shift = r#"<filter id="Shift" x="-1" y="-1" width="3" height="3"><feOffset dx="4"/></filter>"#;
    let run = |px: f64, scale: f64| {
        let n = (w as f64 / px) as usize;
        let mut data = image(n, n, |x, y| {
            let (x, y) = (x as f64 * px, y as f64 * px);
            if (10.0..20.0).contains(&x) && (10.0..20.0).contains(&y) { [0, 0, 255, 255] } else { [0; 4] }
        });
        filter(json!({ "xml": shift, "scale": scale })).apply(&mut data, n, n, &space(n, n, px, px));
        let column = |x: f64| at(&data, n, (x / px) as usize, (15.0 / px) as usize)[3];
        (column(9.5), column(21.0), column(23.5), column(25.0))
    };
    // The square spans 10..20 pt: moved by 4 pt, 14..24.
    assert_eq!(run(1.0, 1.0), (0, 255, 255, 0));
    assert_eq!(run(0.5, 1.0), (0, 255, 255, 0), "the same in points at another zoom");
    // One unit of the filter is half a point: moved by 2 pt, 12..22.
    assert_eq!(run(1.0, 0.5), (0, 255, 0, 0));
}

/// A user-space region is placed from the effect's origin.
#[test]
fn user_space_starts_at_the_origin() {
    let w = 40;
    // Flood the square, cut to the region x 0..20 of the filter's user space.
    let half = r##"<filter id="Half" filterUnits="userSpaceOnUse" x="0" y="0" width="20" height="40"><feFlood flood-color="#ff0000"/><feComposite in2="SourceGraphic" operator="in"/></filter>"##;
    let run = |origin: [f64; 2]| {
        let mut data = image(w, w, |_, _| [0, 0, 255, 255]);
        filter(json!({ "xml": half, "origin": origin })).apply(&mut data, w, w, &space(w, w, 1.0, 1.0));
        (at(&data, w, 5, 20)[3], at(&data, w, 25, 20)[3])
    };
    assert_eq!(run([0.0, 0.0]), (255, 0));
    assert_eq!(run([20.0, 0.0]), (0, 255), "the region 20 pt to the right");
    let b = Rect::new(0.0, 0.0, 40.0, 40.0);
    assert!((filter(json!({ "xml": half, "origin": [-10.0, 0.0] })).outset(b) - 10.0).abs() < 1e-9);
}

/// The opacity of `data` (`w` wide) after the filter `xml` with `params` runs on a blue square
/// over 10..20 pt of a 40 pt raster one point a pixel, at each of `points`.
fn turned_run(xml: &str, params: serde_json::Value, points: &[(usize, usize)]) -> Vec<u8> {
    let w = 40;
    let mut data = image(w, w, |x, y| if (10..20).contains(&x) && (10..20).contains(&y) { [0, 0, 255, 255] } else { [0; 4] });
    let mut p = params;
    p["xml"] = json!(xml);
    filter(p).apply(&mut data, w, w, &space(w, w, 1.0, 1.0));
    points.iter().map(|&(x, y)| at(&data, w, x, y)[3]).collect()
}

const SHIFT_X: &str = r#"<filter id="Shift" x="-1" y="-1" width="3" height="3"><feOffset dx="4"/></filter>"#;

/// With `axes`, the filter runs in its turned or skewed user space: an offset along its x axis
/// moves the art along that axis in the document (SVG 1.1 measures a primitive's lengths in the
/// user space of the element the filter is on).
#[test]
fn a_turned_user_space_moves_the_art_along_its_own_axes() {
    // The square spans 10..20 pt; moved 4 pt along x it covers 14..24 across.
    let points = [(22, 15), (15, 22), (12, 11)];
    assert_eq!(turned_run(SHIFT_X, json!({}), &points), [255, 0, 0], "the document's axes: to the right");
    // Turned a quarter turn: the filter's x axis points down the page.
    let down = turned_run(SHIFT_X, json!({ "axes": [0.0, 1.0, -1.0, 0.0] }), &points);
    assert_eq!(down, [0, 255, 0], "moved down, not to the right");
    // Skewed: one unit along y is one across and one down, so dy 4 moves the art 4 pt each way.
    let shift_y = r#"<filter id="Shift" x="-1" y="-1" width="3" height="3"><feOffset dy="4"/></filter>"#;
    let skewed = turned_run(shift_y, json!({ "axes": [1.0, 0.0, 1.0, 1.0] }), &[(22, 22), (11, 22), (11, 11)]);
    assert!(skewed[0] > 200 && skewed[1] < 60 && skewed[2] < 60, "moved across and down: {skewed:?}");
}

#[test]
fn axes_the_effect_cannot_measure_are_not_drawn() {
    for axes in [json!([0, 0, 0, 0]), json!([1, 2]), json!([1, 0, 0, "1"]), json!([2000, 0, 0, 1]), json!([0.01, 0, 0, 0.01]), json!("turned")] {
        let e = Effect { id: SVG_FILTER.into(), params: json!({ "xml": SHIFT_X, "axes": axes }), visible: true };
        assert!(raster_effects(&[e]).is_empty(), "{axes}: drawn without it");
        assert!(valid_axes(&axes).is_none(), "{axes}");
    }
    assert_eq!(valid_axes(&json!([0, 1, -1, 0])), Some(Affine::new([0.0, 1.0, -1.0, 0.0, 0.0, 0.0])));
}

/// The middle of the opacity of `data` (`w` wide), in pixels, and all of it, in opaque pixels.
fn middle(data: &[u8], w: usize) -> (Point, f64) {
    let (mut x, mut y, mut sum) = (0.0, 0.0, 0.0);
    for (i, p) in data.as_chunks::<4>().0.iter().enumerate() {
        let a = f64::from(p[3]) / 255.0;
        (x, y, sum) = (x + a * ((i % w) as f64 + 0.5), y + a * ((i / w) as f64 + 0.5), sum + a);
    }
    (Point::new(x / sum, y / sum), sum)
}

/// #14051: in a user space that is turned, skewed or scaled unevenly, a filter that runs on pixels
/// ten times as coarse as the view's moves the art by its offset, no further, and leaves it as large
/// as it was, wherever the art's edges fall between them.
#[test]
fn a_coarse_filter_in_a_stretched_user_space_draws_the_art_in_its_place() {
    let w = 200;
    let shift = r#"<filter id="Shift" x="-1" y="-1" width="3" height="3"><feOffset dx="2"/></filter>"#;
    let (sin, cos) = 0.5f64.sin_cos();
    for axes in [[1.0, 0.0, 0.0, 1.25], [0.5, 0.0, 0.0, 1.0], [cos, sin, -sin, cos], [1.0, 0.0, 0.4, 1.0]] {
        for at in 60..70 {
            let mut data = image(w, w, |x, y| if (at..at + 40).contains(&x) && (at + 3..at + 53).contains(&y) { [0, 0, 255, 255] } else { [0; 4] });
            let (before, area) = middle(&data, w);
            filter(json!({ "xml": shift, "axes": axes })).apply(&mut data, w, w, &space(w, w, 0.1, 1.0));
            let (after, drawn) = middle(&data, w);
            // Two units along the x axis, ten pixels a point. A coarse pixel is ten of these too.
            let place = before + craft_geom::Vec2::new(axes[0], axes[1]) * 20.0;
            assert!(after.distance(place) < 1.0, "{axes:?}, edge at {at}: drawn at {after:?}, not {place:?}");
            assert!((drawn / area - 1.0).abs() < 0.05, "{axes:?}, edge at {at}: {area} pixels drawn as {drawn}");
        }
    }
}

/// #14051: a blur that runs on pixels five or ten times as coarse as the view's leaves the art in
/// its place wherever the art's edges fall between them, whether its standard deviations are equal
/// or not, and whether its region has room for the blur or cuts it.
#[test]
fn a_coarse_blur_keeps_the_art_in_its_place() {
    let wide = r#" x="-2" y="-1" width="5" height="3""#;
    for (k, deviation, region) in [5, 10].into_iter().flat_map(|k| [".6", ".6 .8"].into_iter().flat_map(move |d| [(k, d, wide), (k, d, "")])) {
        let xml = format!(r#"<filter id="Blur"{region}><feGaussianBlur stdDeviation="{deviation}"/></filter>"#);
        let w = 42 * k;
        for from in 10 * k..11 * k {
            let bar = |x: usize, y: usize| (from..from + 4 * k).contains(&x) && (from..from + 20 * k).contains(&y);
            let mut data = image(w, w, |x, y| if bar(x, y) { [0, 0, 255, 255] } else { [0; 4] });
            let (before, area) = middle(&data, w);
            filter(json!({ "xml": xml })).apply(&mut data, w, w, &space(w, w, 1.0 / k as f64, 1.0));
            let (after, drawn) = middle(&data, w);
            assert!(after.distance(before) < 0.06 * k as f64, "{xml}, {k} pixels to one, edge at {from}: moved by {:?}", after - before);
            // The default region cuts a part of the blur off.
            let least = if region.is_empty() { 0.85 } else { 0.97 };
            assert!((least..1.03).contains(&(drawn / area)), "{xml}, {k} pixels to one, edge at {from}: {area} pixels drawn as {drawn}");
        }
    }
}

/// #14051: on pixels four times as coarse as the view's, a flood fills the view's columns that its
/// region covers and no others: with the region in the object's box (columns 5 to 11 here), in user
/// space, in a user space stretched twice across, and with its edges between two coarse pixels.
#[test]
fn a_coarse_filter_is_cut_at_its_region() {
    let w = 32;
    let flood = |region: &str| format!(r##"<filter id="F" {region}><feFlood flood-color="#ff0000"/></filter>"##);
    for (xml, axes, (from, to)) in [
        (flood(r#"x="1" y="0" width="1" height="1""#), json!(null), (11, 17)),
        (flood(r#"filterUnits="userSpaceOnUse" x="2.75" y="0" width="1.5" height="8""#), json!(null), (11, 17)),
        (flood(r#"filterUnits="userSpaceOnUse" x="1.375" y="0" width="0.75" height="8""#), json!([2, 0, 0, 1]), (11, 17)),
        (flood(r#"filterUnits="userSpaceOnUse" x="2" y="0" width="2" height="8""#), json!(null), (8, 16)),
    ] {
        let mut data = image(w, w, |x, _| if (5..11).contains(&x) { [0, 0, 255, 255] } else { [0; 4] });
        filter(json!({ "xml": xml, "axes": axes })).apply(&mut data, w, w, &space(w, w, 0.25, 1.0));
        let alpha = |x: usize| at(&data, w, x, 16)[3];
        let (first, last) = (alpha(from), alpha(to - 1));
        assert!(first > 250 && last > 250, "{xml}: the first and the last column of the region ({first}, {last})");
        let (before, after) = (alpha(from - 1), alpha(to));
        assert!(before < 5 && after < 5, "{xml}: the columns beside it ({before}, {after})");
    }
}

/// In a view turned an eighth of a turn, a flood on coarser pixels fills the turned square of its
/// region, not the upright box around that.
#[test]
fn a_coarse_filter_in_a_turned_view_is_cut_at_its_region() {
    let w = 56;
    let turned = Affine::rotate(std::f64::consts::FRAC_PI_4) * Affine::scale(0.25) * Affine::translate((-28.0, -28.0));
    for (region, center, pixels) in [
        // Four units at four pixels each way, around the user space's origin.
        (r#"filterUnits="userSpaceOnUse" x="-2" y="-2" width="4" height="4""#, Point::new(28.0, 28.0), 256.0),
        // The box around the turned art, twice as large as the art and as far right of it as it is
        // wide: up and to the right in the view. The art's edges fall inside coarse pixels.
        (r#"x="1" y="0" width="1" height="1""#, Point::new(33.0, 17.0), 512.0),
    ] {
        let xml = format!(r##"<filter id="F" {region}><feFlood flood-color="#ff0000"/></filter>"##);
        let mut data = image(w, w, |x, y| if (9..25).contains(&x) && (25..41).contains(&y) { [0, 0, 255, 255] } else { [0; 4] });
        filter(json!({ "xml": xml })).apply(&mut data, w, w, &PixelSpace { to_doc: turned, ..space(w, w, 0.25, 1.0) });
        let (after, drawn) = middle(&data, w);
        assert!(after.distance(center) < 0.5, "{xml}: drawn around {after:?}");
        assert!((drawn / pixels - 1.0).abs() < 0.05, "{xml}: {drawn} pixels");
    }
}

/// In a view turned by one degree, a flood on coarser pixels fills all of its square, whether the
/// square is the filter's region or the flood's own subregion.
#[test]
fn a_coarse_filter_in_a_slightly_turned_view_reaches_its_far_edges() {
    let w = 56;
    let turned = Affine::rotate(1f64.to_radians()) * Affine::scale(0.25) * Affine::translate((-28.0, -28.0));
    // Its box in the view is just under four coarse pixels wide and starts near the end of one, so
    // it ends in the fifth.
    let (from, size) = (-2.06, 3.9);
    let square = format!(r#"x="{from}" y="{from}" width="{size}" height="{size}""#);
    let center = turned.inverse() * Point::new(from + 0.5 * size, from + 0.5 * size);
    for (region, own) in [(square.as_str(), ""), (r#"x="-6" y="-6" width="12" height="12""#, square.as_str())] {
        let xml = format!(r##"<filter id="F" filterUnits="userSpaceOnUse" {region}><feFlood flood-color="#ff0000" {own}/></filter>"##);
        let mut data = image(w, w, |_, _| [0, 0, 255, 255]);
        filter(json!({ "xml": xml })).apply(&mut data, w, w, &PixelSpace { to_doc: turned, ..space(w, w, 0.25, 1.0) });
        let (after, drawn) = middle(&data, w);
        assert!(after.distance(center) < 0.2, "{xml}: drawn around {after:?}, not {center:?}");
        // Four view pixels a unit.
        let pixels = 16.0 * size * size;
        assert!((drawn / pixels - 1.0).abs() < 0.03, "{xml}: {drawn} pixels, not {pixels}");
    }
}

/// The subregion of the last primitive cuts the result at the view's pixels, as the filter's region
/// does: on pixels four times as coarse, a flood over 11 to 17 fills those columns and no others.
/// One that lies past the region leaves nothing.
#[test]
fn a_coarse_filter_is_cut_at_its_last_primitives_subregion() {
    let w = 32;
    let run = |region: &str, own: &str, axes: serde_json::Value| {
        let xml = format!(
            r##"<filter id="F" filterUnits="userSpaceOnUse" y="0" height="8" {region}><feFlood flood-color="#ff0000" y="0" height="8" {own}/></filter>"##
        );
        let mut data = image(w, w, |_, _| [0, 0, 255, 255]);
        filter(json!({ "xml": xml, "axes": axes })).apply(&mut data, w, w, &space(w, w, 0.25, 1.0));
        [10, 11, 16, 17].map(|x| at(&data, w, x, 16)[3])
    };
    let whole = r#"x="0" width="8""#;
    for (region, own, axes) in [
        (whole, r#"x="2.75" width="1.5""#, json!(null)),
        (whole, r#"x="1.375" width="0.75""#, json!([2, 0, 0, 1])),
        (r#"x="2.75" width="4""#, r#"x="1" width="3.25""#, json!(null)),
    ] {
        let [before, first, last, after] = run(region, own, axes);
        assert!(first > 250 && last > 250, "{region}, {own}: the first and the last column ({first}, {last})");
        assert!(before < 5 && after < 5, "{region}, {own}: the columns beside it ({before}, {after})");
    }
    assert_eq!(run(r#"x="0" width="2""#, r#"x="3" width="2""#, json!(null)), [0; 4]);
}

/// The subregion of the last primitive cuts the result, whatever the ones before it have; one that
/// can't be read here or has no size cuts nothing.
#[test]
fn only_the_last_primitives_subregion_cuts_the_result() {
    let cut = |primitives: &str| filter(json!({ "xml": format!(r#"<filter id="F">{primitives}</filter>"#) })).cut;
    let own = r#"<feFlood x="1" width="2"/>"#;
    assert_eq!(cut(&format!("<feFlood/>{own}")), [Some((1.0, 3.0)), None]);
    assert_eq!(cut(&format!(r#"<feFlood/><feFlood x="1" width="0"/>{own}"#)), [Some((1.0, 3.0)), None]);
    assert_eq!(cut(&format!(r#"<feFlood x="1" width="50%"/>{own}"#)), [Some((1.0, 3.0)), None]);
    assert_eq!(cut(r#"<feFlood/><feFlood x="1" width="0" y="1" height="2"/>"#), [None; 2]);
    assert_eq!(cut(r#"<feFlood/><feFlood x="1" width="50%" y="1" height="2"/>"#), [None; 2]);
    assert_eq!(cut(r#"<feOffset x="1" width="2"/>"#), [None; 2], "resvg doesn't cut an offset");
    assert_eq!(cut(&format!(r#"{own}<feMergeNode x="4" width="2"/>"#)), [Some((1.0, 3.0)), None], "usvg skips what is no primitive");
}

/// The primitives whose subregion an `feTile` repeats: by the name of a result, its own or the one
/// usvg gives it, by the order of the primitives, and through an offset. Others are none.
#[test]
fn a_tile_repeats_the_subregion_of_its_input() {
    let of = |primitives: &str| {
        let xml = format!(r#"<filter id="F">{primitives}</filter>"#);
        let doc = roxmltree::Document::parse(&xml).unwrap();
        tiled(&primitives_of(doc.root_element()))
    };
    assert_eq!(of(r#"<feFlood result="a"/><feFlood/><feTile in="a"/>"#), [true, false, false]);
    assert_eq!(of(r#"<feFlood/><feFlood/><feTile in="result1"/>"#), [true, false, false]);
    assert_eq!(of("<feFlood/><feFlood/><feTile/>"), [false, true, false]);
    assert_eq!(of(r#"<feFlood/><feFlood/><feTile in="unknown"/>"#), [false, true, false], "read as the one before it");
    assert_eq!(of("<feFlood/><feOffset/><feTile/>"), [true, true, false]);
    assert_eq!(of(r#"<feFlood/><feTile in="SourceGraphic"/>"#), [false, false]);
}

/// A primitive without sides of its own along an axis has the union of its inputs' there, and the
/// filter's region when it reads the source or nothing.
#[test]
fn a_subregion_that_is_not_set_comes_from_the_results_read() {
    let last = |primitives: &str| {
        let xml = format!(
            r#"<filter id="F"><feFlood x="1" width="2" y="0" height="4" result="a"/><feFlood x="5" width="1" result="b"/>{primitives}</filter>"#
        );
        let doc = roxmltree::Document::parse(&xml).unwrap();
        let primitives = primitives_of(doc.root_element());
        [("x", "width"), ("y", "height")].map(|(from, size)| *subregions(&primitives, from, size).last().unwrap())
    };
    let nodes = |inputs: &[&str]| inputs.iter().map(|i| format!(r#"<feMergeNode in="{i}"/>"#)).collect::<String>();
    assert_eq!(last(&format!("<feMerge>{}</feMerge>", nodes(&["a", "b"]))), [Some((1.0, 6.0)), None]);
    assert_eq!(last(&format!(r#"<feMerge y="1" height="2">{}</feMerge>"#, nodes(&["a", "b"]))), [Some((1.0, 6.0)), Some((1.0, 3.0))]);
    assert_eq!(last(&format!("<feMerge>{}</feMerge><feGaussianBlur/>", nodes(&["a"]))), [Some((1.0, 3.0)), Some((0.0, 4.0))]);
    assert_eq!(last(&format!("<feMerge>{}</feMerge>", nodes(&["a", "SourceGraphic"]))), [None; 2]);
    assert_eq!(last(r#"<feTile in="a"/>"#), [None; 2]);
    assert_eq!(last("<feFlood/>"), [None; 2]);
    assert_eq!(last(r#"<feOffset in="a" x="1"/>"#), [None, Some((0.0, 4.0))], "one side alone isn't read here");
}

/// A tile made of two floods has the size of both together, in whole coarse pixels: 2.58 units, three
/// of them, though the floods alone go to one and two.
#[test]
fn a_coarse_tile_of_several_results_repeats_at_their_size_together() {
    let w = 128;
    let xml = r##"<filter id="T" filterUnits="userSpaceOnUse" x="0" y="0" width="32" height="32"><feFlood flood-color="#ff0000" x="0.4" y="0" width="1" height="32" result="a"/><feFlood flood-color="#0000ff" x="1.49" y="0" width="1.49" height="32" result="b"/><feMerge><feMergeNode in="a"/><feMergeNode in="b"/></feMerge><feTile/></filter>"##;
    let mut data = image(w, w, |_, _| [0, 255, 0, 255]);
    filter(json!({ "xml": xml })).apply(&mut data, w, w, &space(w, w, 0.25, 1.0));
    for period in [0, 1, 4, 9] {
        let [first, second] = [2, 8].map(|x| at(&data, w, x + 12 * period, 64));
        assert!(first[0] > first[2] && second[2] > second[0], "period {period}: {first:?}, {second:?}");
    }
}

/// On coarser pixels, the subregion of a primitive before the last one is drawn within half of one
/// of them of its place, wherever its sides fall.
#[test]
fn a_coarse_primitive_is_drawn_within_half_a_pixel_of_its_subregion() {
    let w = 32;
    for from in [2.0, 2.125, 2.375, 2.625, 2.75, 2.875] {
        let xml = format!(
            r##"<filter id="F" filterUnits="userSpaceOnUse" x="0" y="0" width="8" height="8"><feFlood flood-color="#ff0000" x="{from}" y="0" width="1.5" height="8" result="f"/><feMerge><feMergeNode in="f"/></feMerge></filter>"##
        );
        let mut data = image(w, w, |_, _| [0, 0, 255, 255]);
        filter(json!({ "xml": xml })).apply(&mut data, w, w, &space(w, w, 0.25, 1.0));
        // Four view pixels a unit: half a coarse pixel is two of them.
        let (after, place) = (middle(&data, w).0.x, 4.0 * (from + 0.75));
        assert!((after - place).abs() < 2.1, "from {from}: drawn around {after}, not {place}");
    }
}

/// A primitive as wide as what the result is cut to fills it, whether the filter's region or the
/// last primitive's subregion cuts it: its sides there are not moved to the nearest coarse pixel,
/// which would leave the edges clear.
#[test]
fn a_coarse_primitive_as_large_as_the_result_fills_it() {
    let w = 32;
    let (sides, whole) = (r#"x="2.75" y="0" width="1.5" height="8""#, r#"x="0" y="0" width="8" height="8""#);
    for (region, own) in [(sides, ""), (whole, sides)] {
        let xml = format!(
            r##"<filter id="F" filterUnits="userSpaceOnUse" {region}><feFlood flood-color="#ff0000" {sides} result="f"/><feMerge {own}><feMergeNode in="f"/></feMerge></filter>"##
        );
        let mut data = image(w, w, |_, _| [0, 0, 255, 255]);
        filter(json!({ "xml": xml })).apply(&mut data, w, w, &space(w, w, 0.25, 1.0));
        let [first, last] = [11, 16].map(|x| at(&data, w, x, 16)[3]);
        assert!(first > 250 && last > 250, "{xml}: the first and the last column ({first}, {last})");
    }
}

/// When the last primitive has a length in em, which is not read here, the result is not cut to its
/// subregion at the view's pixels. In a turned view that subregion then stays as it is: 4 units
/// wide, not grown by the coarse pixels that such a cut would take off again.
#[test]
fn a_coarse_subregion_that_does_not_cut_the_result_is_not_grown() {
    let w = 56;
    let turned = Affine::rotate(1f64.to_radians()) * Affine::scale(0.25) * Affine::translate((-28.0, -28.0));
    let run = |width: &str| {
        let xml = format!(
            r##"<filter id="F" filterUnits="userSpaceOnUse" x="-6" y="-6" width="12" height="12"><feFlood flood-color="#ff0000" x="-6" y="-6" width="12" height="12" result="f"/><feMerge x="-2" y="-2" width="{width}" height="4"><feMergeNode in="f"/></feMerge></filter>"##
        );
        let mut data = image(w, w, |_, _| [0, 0, 255, 255]);
        filter(json!({ "xml": xml })).apply(&mut data, w, w, &PixelSpace { to_doc: turned, ..space(w, w, 0.25, 1.0) });
        middle(&data, w).1
    };
    // 16 view pixels a side. The upright box around it takes at most a coarse pixel more, 20.
    // An em is 12 units here.
    let (cut, uncut) = (run("4"), run("0.33333333em"));
    assert!((cut / 256.0 - 1.0).abs() < 0.03, "cut at the view's pixels: {cut}");
    assert!((256.0 * 0.9..=400.0 * 1.05).contains(&uncut), "cut at the coarse pixels: {uncut}");
}

/// A view `w` pixels wide, four pixels to a unit, turned or mirrored `by` about its middle, which is
/// the document's origin, at a raster effects resolution whose pixels are `line` units wide.
fn turned_space(w: usize, by: Affine, line: f64) -> PixelSpace {
    let middle = 0.5 * w as f64;
    PixelSpace { to_doc: by * Affine::scale(0.25) * Affine::translate((-middle, -middle)), ..space(w, w, 0.25, line) }
}

/// A blue square of 16 pixels in the middle of a transparent raster `w` wide.
fn middle_square(w: usize) -> Vec<u8> {
    blue_square(w, (w - 16) / 2)
}

const QUARTER: f64 = std::f64::consts::FRAC_PI_2;
const EIGHTH: f64 = std::f64::consts::FRAC_PI_4;

/// In a turned or mirrored view, offsets move the art along the filter's own axes: 4 units to the
/// right and 1 down in the document, at the view's resolution and on pixels four times as coarse.
/// The first and the last filter run along the view's rows and columns, the second along its own axes.
#[test]
fn offsets_follow_a_turned_or_mirrored_view() {
    let w = 120;
    for (by, (x, y)) in [
        (Affine::rotate(QUARTER), (4.0, -16.0)),
        (Affine::rotate(2.0 * QUARTER), (-16.0, -4.0)),
        (Affine::scale_non_uniform(-1.0, 1.0), (-16.0, 4.0)),
        (Affine::rotate(EIGHTH), (14.14, -8.49)),
    ] {
        for (primitives, share) in [
            (r#"<feOffset dx="4" dy="1"/>"#, 1.0),
            (r#"<feColorMatrix type="saturate" values="1" result="m"/><feOffset in="m" dx="4" dy="1"/>"#, 1.0),
            // The object stays and its shadow moves, so the middle of both moves half as far.
            (r##"<feDropShadow stdDeviation="0" flood-color="#ff0000" dx="4" dy="1"/>"##, 0.5),
        ] {
            let xml = format!(r#"<filter id="O" x="-4" y="-4" width="9" height="9">{primitives}</filter>"#);
            for line in [0.25, 1.0] {
                let mut data = middle_square(w);
                let before = middle(&data, w).0;
                filter(json!({ "xml": xml })).apply(&mut data, w, w, &turned_space(w, by, line));
                let (moved, wanted) = (middle(&data, w).0 - before, craft_geom::Vec2::new(x, y) * share);
                // Half a pixel of the filter's own each way, which is `4.0 * line` of the view's.
                let most = share * 2.0 * line * std::f64::consts::SQRT_2 + 0.3;
                assert!((moved - wanted).hypot() < most, "{by:?}, {primitives}, pixels of {line} units: moved by {moved:?}, not {wanted:?}");
            }
        }
    }
}

/// Offsets in units of the object's box follow a turned view too: one and a quarter of a box of 16
/// pixels, in a view turned a quarter turn. On pixels four times as coarse the box is still the object's,
/// 6 pixels wide, and not that of the two coarse pixels it touches.
#[test]
fn offsets_in_the_objects_box_follow_a_turned_view() {
    let w = 120;
    let xml = r#"<filter id="O" primitiveUnits="objectBoundingBox" x="-4" y="-4" width="9" height="9"><feOffset dx="1" dy="0.25"/></filter>"#;
    let mut data = middle_square(w);
    let before = middle(&data, w).0;
    filter(json!({ "xml": xml })).apply(&mut data, w, w, &turned_space(w, Affine::rotate(QUARTER), 0.25));
    let moved = middle(&data, w).0 - before;
    assert!((moved - craft_geom::Vec2::new(4.0, -16.0)).hypot() < 0.3, "moved by {moved:?}");

    let xml = r#"<filter id="O" primitiveUnits="objectBoundingBox" x="-4" y="-4" width="11" height="9"><feOffset dx="5"/></filter>"#;
    let mirror = Affine::scale_non_uniform(-1.0, 1.0);
    let mut data = image(w, w, |x, y| if (58..64).contains(&x) && (58..64).contains(&y) { [0, 0, 255, 255] } else { [0; 4] });
    let before = middle(&data, w).0;
    filter(json!({ "xml": xml })).apply(&mut data, w, w, &turned_space(w, mirror, 1.0));
    let moved = middle(&data, w).0 - before;
    assert!((moved - craft_geom::Vec2::new(-30.0, 0.0)).hypot() < 3.0, "moved by {moved:?} on the coarse canvas");
}

/// A blur along x alone keeps that axis in a view turned a quarter turn, as a shadow's does: it
/// spreads the art up and down in the view and not to its sides.
#[test]
fn an_uneven_blur_follows_a_turned_view() {
    let w = 120;
    for primitive in [r#"<feGaussianBlur stdDeviation="2 0"/>"#, r#"<feDropShadow dx="0" dy="0" stdDeviation="2 0"/>"#] {
        let xml = format!(r#"<filter id="B" x="-4" y="-4" width="9" height="9">{primitive}</filter>"#);
        let mut data = middle_square(w);
        filter(json!({ "xml": xml })).apply(&mut data, w, w, &turned_space(w, Affine::rotate(QUARTER), 0.25));
        // The ninth pixel past each edge: one standard deviation is eight.
        let [above, below, left, right] = [(60, 43), (60, 76), (43, 60), (76, 60)].map(|(x, y)| at(&data, w, x, y)[3]);
        assert!(above > 20 && below > 20, "{primitive}: {above} above, {below} below");
        assert_eq!((left, right), (0, 0), "{primitive}: beside the art");
    }
}

/// An even blur of a filter in a view that is scaled unevenly and turned spreads the art twice as far along
/// one diagonal of the view as along the other.
#[test]
fn a_blur_follows_a_view_turned_and_scaled_unevenly() {
    let w = 120;
    // One unit along x is 4 pixels up and to the right, and one along y 8 pixels down and to the right.
    let to_doc = Affine::scale_non_uniform(0.25, 0.125) * Affine::rotate(EIGHTH) * Affine::translate((-60.0, -60.0));
    for primitive in [r#"<feGaussianBlur stdDeviation="1"/>"#, r#"<feDropShadow dx="0" dy="0" stdDeviation="1"/>"#] {
        let xml = format!(r#"<filter id="B" x="-4" y="-4" width="9" height="9">{primitive}</filter>"#);
        let mut data = middle_square(w);
        filter(json!({ "xml": xml })).apply(&mut data, w, w, &PixelSpace { to_doc, ..space(w, w, 0.25, 0.125) });
        // Past the corners of the square, where a Gaussian blur leaves an alpha of 42 along y and 5 along x.
        // Spread alike along both, it would leave 21 past each corner.
        let [down, up, right, left] = [(71, 71), (48, 48), (71, 48), (48, 71)].map(|(x, y)| at(&data, w, x, y)[3]);
        assert!(down.min(up) > 30, "{primitive}: {down} and {up} along y");
        assert!(right.max(left) < 12, "{primitive}: {right} and {left} along x");
    }
}

/// In a view turned an eighth of a turn, the subregion of a flood that another primitive reads is
/// its square of 4 units, turned, and not the upright box around that.
#[test]
fn a_subregion_turns_with_the_view() {
    let w = 56;
    let xml = r##"<filter id="F" filterUnits="userSpaceOnUse" x="-6" y="-6" width="12" height="12"><feFlood flood-color="#ff0000" x="-2" y="-2" width="4" height="4" result="f"/><feMerge><feMergeNode in="f"/></feMerge></filter>"##;
    for line in [0.25, 1.0] {
        let mut data = image(w, w, |_, _| [0, 0, 255, 255]);
        filter(json!({ "xml": xml })).apply(&mut data, w, w, &turned_space(w, Affine::rotate(EIGHTH), line));
        let (after, drawn) = middle(&data, w);
        assert!(after.distance(Point::new(28.0, 28.0)) < 1.0, "pixels of {line} units: drawn around {after:?}");
        assert!((drawn / 256.0 - 1.0).abs() < 0.05, "pixels of {line} units: {drawn} pixels");
    }
}

/// In a view turned an eighth of a turn, the region cuts the object before an offset moves it: the strip that
/// the object leaves at the region's start is clear, and not filled by art from outside the region.
#[test]
fn a_turned_region_clips_the_source_before_an_offset() {
    let w = 56;
    let xml = r#"<filter id="O" filterUnits="userSpaceOnUse" x="-2" y="-2" width="4" height="4"><feOffset dx="1" dy="0"/></filter>"#;
    let mut data = image(w, w, |_, _| [0, 0, 255, 255]);
    filter(json!({ "xml": xml })).apply(&mut data, w, w, &turned_space(w, Affine::rotate(EIGHTH), 0.25));
    assert_eq!(at(&data, w, 23, 32)[3], 0);
    assert_eq!(at(&data, w, 29, 26), [0, 0, 255, 255]);
}

/// In a view turned an eighth of a turn, the default region is 1.2 times the object's box in the
/// document: here the box around a square turned in it, with a side of √2 times the square's. A flood
/// fills that region, and not the upright box around it.
#[test]
fn a_region_turns_with_the_view() {
    let w = 64;
    let xml = r##"<filter id="F"><feFlood flood-color="#ff0000"/></filter>"##;
    for line in [0.25, 1.0] {
        let mut data = middle_square(w);
        filter(json!({ "xml": xml })).apply(&mut data, w, w, &turned_space(w, Affine::rotate(EIGHTH), line));
        let (after, drawn) = middle(&data, w);
        assert!(after.distance(Point::new(32.0, 32.0)) < 0.5, "pixels of {line} units: drawn around {after:?}");
        let pixels = 1.44 * 2.0 * 256.0;
        assert!((drawn / pixels - 1.0).abs() < 0.03, "pixels of {line} units: {drawn} pixels, not {pixels}");
    }
}

/// In a turned view the object keeps the view's pixels under a filter that only changes its colors,
/// and over a shadow whose offset moves a blurred result: that one runs on turned pixels, and the
/// object is drawn over it afterwards.
#[test]
fn a_filter_in_a_turned_view_keeps_the_objects_pixels() {
    let w = 64;
    // Columns one view pixel wide, alternately opaque and clear.
    let stripes = |color: [u8; 4]| image(w, w, |x, y| if (24..40).contains(&x) && (24..40).contains(&y) && x % 2 == 0 { color } else { [0; 4] });
    let view = turned_space(w, Affine::rotate(EIGHTH), 0.25);
    let swap = r#"<filter id="S" color-interpolation-filters="sRGB"><feColorMatrix type="matrix" values="0 0 1 0 0 0 1 0 0 0 1 0 0 0 0 0 0 0 1 0"/></filter>"#;
    let mut data = stripes([0, 0, 255, 255]);
    filter(json!({ "xml": swap })).apply(&mut data, w, w, &view);
    let off = data.iter().zip(stripes([255, 0, 0, 255])).map(|(a, b)| a.abs_diff(b)).max();
    assert!(off.is_some_and(|d| d <= 1), "blue and red change places, pixel for pixel: {off:?}");
    for shadow in [
        r#"<feGaussianBlur in="SourceAlpha" stdDeviation="0.5"/><feOffset dx="4" result="s"/><feMerge><feMergeNode in="s"/><feMergeNode in="SourceGraphic"/></feMerge>"#,
        r#"<feDropShadow dx="4" dy="0" stdDeviation="0.5"/>"#,
    ] {
        let xml = format!(r#"<filter id="D" x="-4" y="-4" width="9" height="9">{shadow}</filter>"#);
        let mut data = stripes([0, 0, 255, 255]);
        filter(json!({ "xml": xml })).apply(&mut data, w, w, &view);
        assert_eq!(at(&data, w, 30, 30), [0, 0, 255, 255], "{shadow}: the object's own pixel");
        // Four units along x are 11 pixels to the right and 11 up in this view.
        let middle_of_shadow = at(&data, w, 43, 20)[3];
        assert!(middle_of_shadow > 60, "{shadow}: the shadow's middle: {middle_of_shadow}");
    }
}

/// The object keeps its own pixels at a zoom whose scale and its inverse don't multiply to one in the
/// 32-bit numbers the filter is drawn with, 33.33% here: it is not smoothed.
#[test]
fn a_filter_keeps_the_objects_pixels_at_an_uneven_zoom() {
    let w = 64;
    let stripes = |color: [u8; 4]| image(w, w, |x, y| if (24..40).contains(&x) && (24..40).contains(&y) && x % 2 == 0 { color } else { [0; 4] });
    let px = 100.0 / 33.33;
    let swap = r#"<filter id="S" color-interpolation-filters="sRGB"><feColorMatrix type="matrix" values="0 0 1 0 0 0 1 0 0 0 1 0 0 0 0 0 0 0 1 0"/></filter>"#;
    let mut data = stripes([0, 0, 255, 255]);
    filter(json!({ "xml": swap })).apply(&mut data, w, w, &space(w, w, px, px));
    let off = data.iter().zip(stripes([255, 0, 0, 255])).map(|(a, b)| a.abs_diff(b)).max();
    assert!(off.is_some_and(|d| d <= 1), "blue and red change places, pixel for pixel: {off:?}");
}

/// The blur of a shadow is cut at the filter's region before the shadow moves, in a turned view as in an
/// upright one: moved 3 units to the left, it ends 3 units before the region's right edge.
#[test]
fn a_shadow_is_cut_at_the_region_before_it_moves() {
    let w = 64;
    let xml = r#"<filter id="S" filterUnits="userSpaceOnUse" x="-4.25" y="-6" width="8.5" height="12"><feDropShadow dx="-3" dy="0" stdDeviation="3"/></filter>"#;
    for by in [Affine::IDENTITY, Affine::rotate(EIGHTH)] {
        let view = turned_space(w, by, 0.25);
        // A square with a side of 8 units along the document's axes.
        let in_square = |x: usize, y: usize| {
            let p = view.to_doc * Point::new(x as f64 + 0.5, y as f64 + 0.5);
            p.x.abs() < 4.0 && p.y.abs() < 4.0
        };
        let mut data = image(w, w, |x, y| if in_square(x, y) { [0, 0, 255, 255] } else { [0; 4] });
        filter(json!({ "xml": xml })).apply(&mut data, w, w, &view);
        let alpha = |x: f64, y: f64| {
            let p = view.to_doc.inverse() * Point::new(x, y);
            at(&data, w, p.x as usize, p.y as usize)[3]
        };
        // Both are half a unit above the square. The alpha of a shadow that isn't cut is about 80 and 40 there.
        let (shadow, past) = (alpha(-1.0, -4.5), alpha(2.0, -4.5));
        assert!((45..100).contains(&shadow) && past <= 3, "{by:?}: {shadow} in the shadow, {past} past its end");
    }
}

/// In a view turned by a few degrees, a flood at the view's own resolution fills the pixels that the far
/// edge of its region runs through, as far as the region covers them.
#[test]
fn a_filter_in_a_slightly_turned_view_reaches_its_far_edge() {
    let w = 64;
    let xml = r##"<filter id="F" filterUnits="userSpaceOnUse" x="-6" y="-6" width="12.1578" height="12"><feFlood flood-color="#ff0000"/></filter>"##;
    let mut data = middle_square(w);
    filter(json!({ "xml": xml })).apply(&mut data, w, w, &turned_space(w, Affine::rotate(0.05), 0.25));
    // The box around the region runs from 6.83 to 57.80 in the view: 51 pixels from the one it starts in
    // leave out the last.
    for (x, y, covered) in [(57, 45, 86), (57, 53, 188), (56, 50, 255), (57, 57, 0)] {
        let alpha = at(&data, w, x, y)[3];
        assert!(alpha.abs_diff(covered) < 24, "pixel ({x}, {y}): {alpha}, not {covered}");
    }
}

/// A last `feDropShadow` of the object is taken apart into its four primitives without the object. One of
/// something else, one with a subregion of its own and one in units of the object's box run whole.
#[test]
fn a_drop_shadow_of_the_object_is_drawn_under_it() {
    let boxed = r#"primitiveUnits="objectBoundingBox""#;
    for (attributes, primitives, left) in [
        ("", "<feDropShadow/>", Some(4)),
        ("", r#"<feFlood/><feDropShadow in="SourceGraphic"/>"#, Some(5)),
        ("", "<feFlood/><feDropShadow/>", None),
        ("", r#"<feDropShadow in="SourceAlpha"/>"#, None),
        ("", r#"<feDropShadow x="0" width="4"/>"#, None),
        (boxed, "<feDropShadow/>", None),
    ] {
        let f = filter(json!({ "xml": format!(r#"<filter id="f" {attributes}>{primitives}</filter>"#) }));
        assert_eq!(f.under.map(|u| u.primitives), left, "{attributes} {primitives}");
    }
    // On coarser pixels it is the shadow that `feDropShadow` draws, moved, colored and cut at the region, also
    // when it takes its color and opacity from the filter element.
    let w = 64;
    let quarter = r#"flood-color="rgba(255,0,0,0.5)" flood-opacity="50%""#;
    for (around, own) in [("", quarter), (quarter, r#"flood-color="inherit" flood-opacity="inherit""#)] {
        let shadow = format!(r#"<feDropShadow dx="3" dy="-2" stdDeviation="1 2" {own}/>"#);
        let xml = format!(r#"<filter id="S" x="-0.5" y="-0.5" width="2" height="2" {around}>{shadow}</filter>"#);
        let mut f = filter(json!({ "xml": xml }));
        let (mut apart, mut whole) = (middle_square(w), middle_square(w));
        f.apply(&mut apart, w, w, &space(w, w, 0.25, 1.0));
        f.under = None;
        f.apply(&mut whole, w, w, &space(w, w, 0.25, 1.0));
        // Past the coarse pixels around the object, whose edge is sharp in one of them alone.
        let beside: Vec<(usize, usize)> =
            (0..w).flat_map(|y| (0..w).map(move |x| (x, y))).filter(|(x, y)| !(20..44).contains(x) || !(20..44).contains(y)).collect();
        let off =
            beside.iter().map(|&(x, y)| at(&apart, w, x, y).into_iter().zip(at(&whole, w, x, y)).map(|(a, b)| a.abs_diff(b)).max()).max().flatten();
        assert!(off.is_some_and(|d| d <= 2), "{own}: the shadow in parts is the whole one: {off:?}");
        let [red, _, _, alpha] = at(&apart, w, 45, 24);
        assert!((30..55).contains(&alpha) && red == alpha, "{own}: a red shadow of a quarter of full strength: {red} of {alpha}");
    }
}

/// A filter that works pixel by pixel, or that moves the object itself or blurs it evenly, draws the
/// same on pixels that are turned against its user space. A shadow that moves what it has blurred does
/// not.
#[test]
fn filters_that_draw_the_same_on_turned_pixels() {
    for (primitives, same) in [
        (r#"<feColorMatrix type="saturate" values="0"/>"#, true),
        (r#"<feFlood/><feComposite in2="SourceAlpha" operator="in"/>"#, true),
        (r#"<feOffset dx="2"/>"#, true),
        (r#"<feGaussianBlur stdDeviation="2"/>"#, true),
        (r#"<feGaussianBlur stdDeviation="2 2"/>"#, true),
        (r#"<feGaussianBlur stdDeviation="2 3"/>"#, false),
        // A list of more than two numbers is no blur, and a negative number is none along its axis.
        (r#"<feGaussianBlur stdDeviation="2 3 4"/>"#, true),
        (r#"<feDropShadow stdDeviation="2 3 4"/>"#, true),
        (r#"<feGaussianBlur stdDeviation="-2 0"/>"#, true),
        // Without attributes a shadow is blurred by 2 and moves by 2 each way.
        ("<feDropShadow/>", false),
        (r#"<feDropShadow dx="0"/>"#, false),
        (r#"<feDropShadow dx="0" dy="0"/>"#, true),
        (r#"<feDropShadow stdDeviation="0"/>"#, true),
        (r#"<feDropShadow dx="0" dy="0" stdDeviation="2 0"/>"#, false),
        (r#"<feGaussianBlur stdDeviation="2" result="b"/><feMerge><feMergeNode in="b"/><feMergeNode in="SourceGraphic"/></feMerge>"#, true),
        (r#"<feGaussianBlur stdDeviation="2"/><feOffset dx="2"/>"#, false),
        (r#"<feGaussianBlur stdDeviation="2"/><feOffset in="SourceAlpha" dx="2"/>"#, true),
        (r#"<feFlood x="1" width="2"/>"#, false),
        (r#"<feMorphology radius="1"/>"#, false),
    ] {
        let f = filter(json!({ "xml": format!(r#"<filter id="f">{primitives}</filter>"#) }));
        assert_eq!(f.any_way, same, "{primitives}");
    }
}

/// The subregions of a filter in a view turned a quarter or a half turn go to the lines between the
/// pixels that they lie nearest to, as in an unturned one.
#[test]
fn subregions_go_to_the_nearest_lines_in_any_upright_view() {
    let whole = (0.0, 20.0);
    // Each side is written a quarter of a pixel inside its line.
    let lines = |sides: (f64, f64), cut: (f64, f64), lines: Lines, map: (f64, f64)| {
        let (lo, hi) = on_lines(sides, cut, lines, map);
        ((lo - 0.25).round(), (hi + 0.25).round())
    };
    for map in [(1.0, 0.0), (-1.0, 0.0), (1.0, 5.0)] {
        assert_eq!(lines((2.875, 4.375), whole, Lines::Nearest, map), (3.0, 4.0), "{map:?}");
        assert_eq!(lines((2.875, 4.375), whole, Lines::Around, map), (2.0, 5.0), "{map:?}");
    }
    let still = (1.0, 0.0);
    assert_eq!(lines((2.6, 2.9), whole, Lines::Nearest, still), (2.0, 3.0), "a thin one keeps the pixel it lies in");
    assert_eq!(lines((2.75, 4.25), (2.75, 20.0), Lines::Nearest, still), (2.0, 4.0), "around a side on the cut's edge");
    // An `feTile` repeats its input at the input's size: 10 units, wherever they start.
    assert_eq!(lines((2.75, 12.75), (2.75, 20.0), Lines::Size, still), (3.0, 13.0));
    assert_eq!(lines((10.5, 20.0), whole, Lines::Size, still), (10.0, 20.0), "10 units to the nearest, not past the region's end");
    assert_eq!(lines((2.75, 12.75), (3.0, 12.0), Lines::Size, still), (2.0, 13.0), "one that covers the region doesn't repeat");
    let quarter = Affine::new([0.0, 2.0, -3.0, 0.0, 5.0, 7.0]);
    assert_eq!((along_axis(quarter, 0), along_axis(quarter, 1)), (Some((2.0, 7.0)), Some((-3.0, 5.0))));
    assert_eq!(along_axis(Affine::rotate(0.1), 0), None);
}

/// A side on a line between two coarse pixels takes in neither of the next ones when rounding, as
/// in a view turned by exactly a quarter turn, leaves it a hair past the line.
#[test]
fn a_side_a_hair_past_a_line_lies_on_it() {
    let hair = 1e-12;
    let around = Rect::new(1.0 - hair, 1.0 + hair, 3.0 + hair, 3.0 - hair);
    assert_eq!(whole_pixels(around, Affine::IDENTITY), Some(Rect::new(1.0, 1.0, 3.0, 3.0)));
    assert_eq!(on_lines((1.0 - hair, 3.0 + hair), (0.0, 8.0), Lines::Around, (1.0, 0.0)), (1.25, 2.75));
    let thin = whole_pixels(Rect::new(1.0, 1.0, 1.0 + hair, 3.0), Affine::IDENTITY);
    assert_eq!(thin, Some(Rect::new(1.0, 1.0, 2.0, 3.0)), "at least a pixel");
}

/// A flood with a gap beside it, tiled across a region that starts inside a coarse pixel: the tile
/// repeats every four coarse pixels, its own width, to the far end of the region.
#[test]
fn a_coarse_tile_repeats_at_its_own_size() {
    let w = 128;
    let xml = r##"<filter id="T" filterUnits="userSpaceOnUse" x="2.75" y="0" width="29" height="32"><feFlood flood-color="#ff0000" x="2.75" y="0" width="2" height="32" result="f"/><feMerge x="2.75" y="0" width="4" height="32" result="tile"><feMergeNode in="f"/></feMerge><feTile in="tile"/></filter>"##;
    let mut data = image(w, w, |_, _| [0, 0, 255, 255]);
    filter(json!({ "xml": xml })).apply(&mut data, w, w, &space(w, w, 0.25, 1.0));
    // Inside the first filled half and the first gap, then each six periods of 16 view pixels on.
    for at_period in [0, 6] {
        let [filled, clear] = [16, 24].map(|x| at(&data, w, x + 16 * at_period, 64)[3]);
        assert!(filled > 200 && clear < 55, "period {at_period}: {filled} in the flood, {clear} beside it");
    }
}

/// On pixels four times as coarse as the view's, an offset moves the art by the nearest whole ones:
/// at most two view pixels off, to either side, for a length in user units and in the object's box,
/// and for a drop shadow, also one that takes the default offset.
#[test]
fn a_coarse_offset_goes_to_the_nearest_pixel() {
    let w = 96;
    // A square of two units, eight view pixels, on whole coarse pixels.
    let run = |attributes: &str, primitive: &str, scale: f64| {
        let xml = format!(r##"<filter id="O" x="-4" y="-4" width="9" height="9" {attributes}>{primitive}</filter>"##);
        let mut data = image(w, w, |x, y| if (40..48).contains(&x) && (40..48).contains(&y) { [0, 0, 255, 255] } else { [0; 4] });
        let before = middle(&data, w).0;
        filter(json!({ "xml": xml, "scale": scale })).apply(&mut data, w, w, &space(w, w, 0.25, 1.0));
        middle(&data, w).0 - before
    };
    let in_box = r#"primitiveUnits="objectBoundingBox""#;
    for (attributes, primitive, moved) in [
        ("", r#"<feOffset dx="1.75" dy="-1.75"/>"#, (7.0, -7.0)),
        ("", r#"<feOffset dx="1.25"/>"#, (5.0, 0.0)),
        ("", r#"<feOffset dx="0.25"/>"#, (1.0, 0.0)),
        (in_box, r#"<feOffset dx="0.875"/>"#, (7.0, 0.0)),
    ] {
        let by = run(attributes, primitive, 1.0);
        assert!((by.x - moved.0).abs() < 2.1 && (by.y - moved.1).abs() < 2.1, "{primitive}: moved by {by:?}, not {moved:?}");
    }
    // The object stays and its shadow lies beside it, so their middle moves half as far.
    let shadow = run("", r##"<feDropShadow stdDeviation="0" flood-color="#ff0000" dx="5.75" dy="0"/>"##, 1.0);
    assert!((shadow.x - 11.5).abs() < 1.05 && shadow.y.abs() < 0.1, "a shadow 23 pixels to the right: {shadow:?}");
    // The default offset is two units, 7.2 view pixels each way here: past the corner of the object.
    let default = run("", r##"<feDropShadow stdDeviation="0" flood-color="#ff0000"/>"##, 0.9);
    assert!((default.x - 3.6).abs() < 1.05 && (default.y - 3.6).abs() < 1.05, "the default offset: {default:?}");
}

/// A region that usvg reads in its own way ends in the same place on coarser pixels as on the
/// view's own: in the object's box (columns 8 to 24), `2px` is twice the box, and a length with a
/// space in it is the default size.
#[test]
fn a_coarse_filter_reads_its_region_as_a_fine_one_does() {
    let w = 48;
    let art = image(w, w, |x, _| if (8..24).contains(&x) { [0, 0, 255, 255] } else { [0; 4] });
    for (width, filled) in [("2px", true), ("2 ", false), ("200 %", false)] {
        let xml = format!(r##"<filter id="U" x="0" y="0" width="{width}" height="1"><feFlood flood-color="#ff0000"/></filter>"##);
        for line in [0.25, 1.0] {
            let mut data = art.clone();
            filter(json!({ "xml": xml })).apply(&mut data, w, w, &space(w, w, 0.25, line));
            let alpha = at(&data, w, 34, 24)[3];
            assert_eq!(alpha > 128, filled, "{xml}, raster effects pixels of {line} points: {alpha}");
        }
    }
}

/// A filter that takes a size from the region or the object's box, or whose region usvg reads in
/// its own way, runs with both as they are; one that takes neither runs on the canvas's pixels.
#[test]
fn filters_sized_by_the_region_or_the_box_keep_them() {
    let is_fitted =
        |attributes: &str, primitive: &str| filter(json!({ "xml": format!(r#"<filter id="F" {attributes}>{primitive}</filter>"#) })).fitted;
    for primitive in [
        r#"<feFlood x="1"/>"#,
        r#"<feFlood width="1"/>"#,
        r#"<feFlood y="1"/>"#,
        r#"<feFlood height="1"/>"#,
        r#"<feTurbulence baseFrequency="0.2" stitchTiles="stitch"/>"#,
    ] {
        assert!(is_fitted("", primitive), "{primitive}");
    }
    assert!(is_fitted(r#"primitiveUnits="objectBoundingBox""#, "<feOffset/>"));
    assert!(!is_fitted("", r#"<feFlood x="1" y="1" width="1" height="1"/>"#));
    assert!(!is_fitted(r#"filterUnits="userSpaceOnUse" x="1px" y="0" width="2pt" height="3""#, "<feOffset/>"), "units in user space");
}

/// A primitive placed by `x` alone takes the region's width as it is: from -4, a region 10.2 units
/// wide ends in the seventh coarse pixel, not in the eighth.
#[test]
fn a_coarse_primitive_takes_the_regions_own_width() {
    let w = 48;
    let xml =
        r##"<filter id="P" filterUnits="userSpaceOnUse" x="0.9" y="0" width="10.2" height="12"><feFlood flood-color="#ff0000" x="-4"/></filter>"##;
    let mut data = image(w, w, |_, _| [0, 0, 255, 255]);
    filter(json!({ "xml": xml })).apply(&mut data, w, w, &space(w, w, 0.25, 1.0));
    let (inside, outside) = (at(&data, w, 22, 24)[3], at(&data, w, 30, 24)[3]);
    assert!(inside > 250 && outside < 5, "{inside} in the sixth coarse pixel, {outside} in the eighth");
}

/// An `feImage` is fitted to the region as it is, not to the coarse pixels around it: an image as
/// wide as a region of 1.0625 coarse pixels has both its halves in the first one it is drawn on.
#[test]
fn a_coarse_filter_fits_an_image_to_its_region() {
    let halves = png_of(&[255, 0, 0, 255, 0, 0, 255, 255], 2, 0, 0, 2, 1).unwrap();
    let xml = format!(
        r#"<filter id="I" color-interpolation-filters="sRGB" filterUnits="userSpaceOnUse" x="0.9375" y="0" width="1.0625" height="4"><feImage preserveAspectRatio="none" href="data:image/png;base64,{}"/></filter>"#,
        base64(&halves)
    );
    let w = 64;
    let mut data = image(w, w, |_, _| [0, 255, 0, 255]);
    filter(json!({ "xml": xml })).apply(&mut data, w, w, &space(w, w, 0.0625, 1.0));
    // resvg draws the image from the whole pixel that the region starts in.
    let [red, _, blue, _] = at(&data, w, 8, 32);
    assert!(red > 60 && blue > 60, "both halves in the first coarse pixel: {:?}", at(&data, w, 8, 32));
}

/// At the raster effects resolution, and when the view is coarser than it, a filter that changes
/// nothing leaves every pixel as it is, wherever the art's edges fall.
#[test]
fn a_filter_at_the_views_resolution_keeps_its_pixels() {
    let w = 24;
    let keep = r#"<filter id="Keep"><feOffset/></filter>"#;
    let art = image(w, w, |x, y| if (5..14).contains(&x) && (3..18).contains(&y) && (x + y) % 3 > 0 { [0, 0, 255, 255] } else { [0; 4] });
    for line in [0.3, 0.1] {
        let mut data = art.clone();
        filter(json!({ "xml": keep })).apply(&mut data, w, w, &space(w, w, 0.3, line));
        assert_eq!(data, art, "raster effects pixels of {line} points");
    }
}

/// Shrunk by a factor that isn't whole, art keeps its size and its place, and the canvas's last
/// row and column are clear where they reach past the raster.
#[test]
fn shrinking_averages_the_pixels_under_each() {
    let (w, h, cw, ch, across) = (37, 23, 12, 7, 1.0 / 0.3);
    let art = image(w, h, |x, y| if (5..18).contains(&x) && (3..14).contains(&y) { [0, 0, 255, 255] } else { [0; 4] });
    let small = shrunk(&art, w, cw, ch, across);
    assert_eq!(small.len(), cw * ch * 4);
    let ((before, area), (after, drawn)) = (middle(&art, w), middle(&small, cw));
    assert!((drawn * across * across / area - 1.0).abs() < 0.01, "{area} pixels shrunk to {drawn}");
    assert!((after.to_vec2() * across).to_point().distance(before) < 0.1, "at {after:?} of the canvas, not {before:?} of the raster");
    let full = shrunk(&image(w, h, |_, _| [0, 0, 255, 255]), w, cw, ch, across);
    assert_eq!(at(&full, cw, 5, 3), [0, 0, 255, 255]);
    // The raster covers a tenth of the last column and nine tenths of the last row.
    assert!((25..=26).contains(&at(&full, cw, 11, 3)[3]), "{:?}", at(&full, cw, 11, 3));
    assert!((229..=230).contains(&at(&full, cw, 5, 6)[3]), "{:?}", at(&full, cw, 5, 6));
}

/// A region measured against the object's box is measured against its box in the turned user
/// space: a diamond turned an eighth of a turn is a square there, and a flood over 0..100% of it
/// covers the diamond alone.
#[test]
fn a_turned_region_is_measured_against_the_box_in_its_user_space() {
    let w = 40;
    let diamond = |x: usize, y: usize| (x as f64 - 19.5).abs() + (y as f64 - 19.5).abs() <= 10.0;
    let mut data = image(w, w, |x, y| if diamond(x, y) { [0, 0, 255, 255] } else { [0; 4] });
    let flood = r##"<filter id="F" filterUnits="userSpaceOnUse" x="0%" y="0%" width="100%" height="100%"><feFlood flood-color="#ff0000"/></filter>"##;
    let h = std::f64::consts::FRAC_1_SQRT_2;
    filter(json!({ "xml": flood, "axes": [h, h, -h, h] })).apply(&mut data, w, w, &space(w, w, 1.0, 1.0));
    assert_eq!(at(&data, w, 20, 20), [255, 0, 0, 255], "inside the diamond");
    assert!(at(&data, w, 12, 12)[3] < 40, "outside the diamond, inside its box on the page: {:?}", at(&data, w, 12, 12));
}

/// In a turned user space, a region in the object's bounding box (the default `filterUnits`) and a
/// primitive's lengths in it (`primitiveUnits="objectBoundingBox"`) are measured against the
/// object's box there: on a diamond turned an eighth of a turn, a flood over 0..100% of the box
/// covers the diamond alone.
#[test]
fn a_turned_filter_measures_box_units_against_the_box_in_its_user_space() {
    let w = 40;
    let h = std::f64::consts::FRAC_1_SQRT_2;
    let region = r##"<filter id="F" x="0" y="0" width="1" height="1"><feFlood flood-color="#ff0000"/></filter>"##;
    let primitive = r##"<filter id="F" filterUnits="userSpaceOnUse" x="-1000" y="-1000" width="2000" height="2000" primitiveUnits="objectBoundingBox"><feFlood flood-color="#ff0000" x="0" y="0" width="1" height="1"/></filter>"##;
    for xml in [region, primitive] {
        let diamond = |x: usize, y: usize| (x as f64 - 19.5).abs() + (y as f64 - 19.5).abs() <= 10.0;
        let mut data = image(w, w, |x, y| if diamond(x, y) { [0, 0, 255, 255] } else { [0; 4] });
        filter(json!({ "xml": xml, "axes": [h, h, -h, h] })).apply(&mut data, w, w, &space(w, w, 1.0, 1.0));
        assert_eq!(at(&data, w, 20, 20), [255, 0, 0, 255], "{xml}: inside the diamond");
        assert!(at(&data, w, 12, 12)[3] < 40, "{xml}: outside the diamond, inside its box on the page: {:?}", at(&data, w, 12, 12));
    }
}

/// A faint pixel lost to averaging still bounds a flood on a turned canvas.
#[test]
fn a_turned_coarse_flood_stays_near_a_faint_source() {
    let w = 64;
    let (x, y) = (w / 2 + 1, w / 2 - 2);
    let mut data = image(w, w, |i, j| if (i, j) == (x, y) { [0, 0, 0, 1] } else { [0; 4] });
    let xml = r#"<filter id="F" primitiveUnits="objectBoundingBox" x="0" y="0" width="1" height="1"><feFlood/></filter>"#;
    filter(json!({ "xml": xml })).apply(&mut data, w, w, &turned_space(w, Affine::rotate(QUARTER), 1.0));
    let bounds = drawn_box(&data, w, w).unwrap();
    let (x0, y0, x1, y1) = bounds;
    assert!(x0 >= x - 8 && y0 >= y - 8 && x1 <= x + 9 && y1 <= y + 9, "{bounds:?}");
    assert!(at(&data, w, x, y)[3] > 1, "the flood drew over the source");
}

/// SVG import stores a filter's user space again only when `scale` and `axes` together stay within
/// what it holds: each alone can be valid while their product is not.
#[test]
fn a_user_space_opens_again_only_within_what_import_stores() {
    let opens = |scale: f64, axes: serde_json::Value| filter(json!({ "xml": SHIFT_X, "scale": scale, "axes": axes })).opens_again();
    assert!(opens(1000.0, json!(null)));
    assert!(opens(2.0, json!([0.0, 1.0, -1.0, 0.0])));
    assert!(!opens(1000.0, json!([2.0, 0.0, 0.0, 2.0])), "scale 2000 across");
    assert!(!opens(0.001, json!([0.5, 0.0, 0.0, 0.5])), "scale 0.0005 across");
    let space = user_space(Affine::new([0.0, 2.0, -2.0, 0.0, 5.0, 6.0])).unwrap();
    assert_eq!((space.scale, space.origin, space.axes), (2.0, [5.0, 6.0], Some([0.0, 1.0, -1.0, 0.0])));
}

/// The region of a turned filter reaches as far as its turned box does.
#[test]
fn a_turned_region_reaches_along_the_turned_axes() {
    let b = Rect::new(0.0, 0.0, 50.0, 50.0);
    let user = r#"<filter id="u" filterUnits="userSpaceOnUse" x="-30" y="-5" width="100" height="100"><feOffset/></filter>"#;
    assert!((filter(json!({ "xml": user })).outset(b) - 45.0).abs() < 1e-9, "45 pt below the box");
    // A quarter turn: user y runs to the left of the page, so -5..95 of it lies 95 pt left of the box.
    assert!((filter(json!({ "xml": user, "axes": [0.0, 1.0, -1.0, 0.0] })).outset(b) - 95.0).abs() < 1e-9);
}

/// A filter skewed as far as `axes` allows runs on a canvas no larger than four times the raster's
/// pixels, however far the skew spreads the raster's box in its user space.
#[test]
fn a_skewed_filter_runs_within_its_pixel_budget() {
    let (w, h) = (64, 48);
    let f = filter(json!({ "xml": SHIFT_X, "axes": [1.0, 0.0, 999.0, 1.0] }));
    let all = Rect::new(0.0, 0.0, w as f64, h as f64);
    let (cw, ch, ..) = f.turned_canvas(w, h, 1.0, all, &space(w, h, 1.0, 1.0)).unwrap();
    let (cw, ch) = (f64::from(cw), f64::from(ch));
    assert!(cw * ch <= TURNED_ROOM * (w * h) as f64 + cw + ch + 1.0, "{cw} × {ch}");
    // It still draws.
    let mut data = image(w, h, |x, y| if (20..40).contains(&x) && (10..30).contains(&y) { [0, 0, 255, 255] } else { [0; 4] });
    f.apply(&mut data, w, h, &space(w, h, 1.0, 1.0));
    // A plain quarter turn keeps the raster's own pixel size.
    let turned = filter(json!({ "xml": SHIFT_X, "axes": [0.0, 1.0, -1.0, 0.0] }));
    let (cw, ch, outer, _) = turned.turned_canvas(w, h, 1.0, all, &space(w, h, 1.0, 1.0)).unwrap();
    assert_eq!((cw, ch), (48, 64));
    assert!((outer.determinant() - 1.0).abs() < 1e-9);
    // Stretched 100 times across and squeezed 100 times down: each canvas axis keeps the raster's
    // detail along it, not one column of it.
    let stretched = filter(json!({ "xml": SHIFT_X, "axes": [100.0, 0.0, 0.0, 0.01] }));
    let (cw, ch, ..) = stretched.turned_canvas(100, 100, 1.0, Rect::new(0.0, 0.0, 100.0, 100.0), &space(100, 100, 1.0, 1.0)).unwrap();
    assert_eq!((cw, ch), (100, 100));
}

/// On a far skewed canvas, a radius or a standard deviation in the object's box spans no more
/// canvas pixels than the caps allow: it is measured against the art's box on the canvas, which the
/// skew spreads far wider than the art's box in the raster.
#[test]
fn a_skewed_filter_keeps_box_lengths_within_the_caps_on_its_canvas() {
    let (w, h) = (64, 48);
    let sp = space(w, h, 1.0, 1.0);
    let drawn = Rect::new(20.0, 10.0, 40.0, 30.0);
    for (xml, length, cap) in [
        ("<filter id=\"m\" primitiveUnits=\"objectBoundingBox\"><feMorphology radius=\"1.5\"/></filter>", 1.5, MAX_WINDOW_PX),
        ("<filter id=\"b\" primitiveUnits=\"objectBoundingBox\"><feGaussianBlur stdDeviation=\"20\"/></filter>", 20.0, MAX_BLUR_PX),
    ] {
        let f = filter(json!({ "xml": xml, "axes": [1.0, 0.0, 999.0, 1.0] }));
        let (_, _, outer, _) = f.turned_canvas(w, h, 1.0, drawn, &sp).unwrap();
        // The art's box on the canvas: the drawn pixels taken into user space, then onto the canvas.
        let art = (outer * f.to_doc().inverse() * sp.to_doc).transform_rect_bbox(drawn);
        let px = length * art.width().max(art.height());
        assert!(px <= cap + 1e-6, "{xml}: {px} canvas pixels");
    }
    // A user-space radius spans no more than 32 canvas pixels along either axis.
    let f = filter(json!({ "xml": "<filter id=\"u\"><feMorphology radius=\"100\"/></filter>", "scale": 1000.0, "axes": [1.0, 0.0, 999.0, 1.0] }));
    let (_, _, outer, _) = f.turned_canvas(w, h, 1.0, drawn, &sp).unwrap();
    let [qx, _, _, qy, _, _] = outer.as_coeffs();
    assert!(100.0 * qx.max(qy) <= MAX_WINDOW_PX + 1e-6, "{qx} {qy}");
}

#[test]
fn runs_no_finer_than_the_raster_effects_resolution() {
    let w = 16;
    // Columns one view pixel wide, alternately opaque and clear.
    let stripes = image(w, w, |x, _| if x % 2 == 0 { [0, 0, 255, 255] } else { [0; 4] });
    let keep = r#"<filter id="Keep" x="0" y="0" width="1" height="1"><feOffset/></filter>"#;
    let mut fine = stripes.clone();
    filter(json!({ "xml": keep })).apply(&mut fine, w, w, &space(w, w, 0.25, 0.25));
    assert_eq!(at(&fine, w, 4, 4)[3], 255);
    assert_eq!(at(&fine, w, 5, 4)[3], 0, "at the view's resolution the stripes stay");
    let mut coarse = stripes.clone();
    filter(json!({ "xml": keep })).apply(&mut coarse, w, w, &space(w, w, 0.25, 1.0));
    let (a, b) = (at(&coarse, w, 4, 4)[3], at(&coarse, w, 5, 4)[3]);
    assert!(a < 255 && b > 0, "four view pixels to a raster pixel: the stripes blend ({a}, {b})");
}

/// A blur of the source with the source over it, as `feMerge`, `feComposite` and `feBlend` write it, in the
/// object's own colors, and as `feDropShadow` does, in black.
const GLOWS: [&str; 4] = [
    r#"<filter id="Glow" x="0" y="0" width="1" height="1"><feGaussianBlur stdDeviation="0.5" result="b"/><feMerge><feMergeNode in="b"/><feMergeNode in="SourceGraphic"/></feMerge></filter>"#,
    r#"<filter id="Glow" x="0" y="0" width="1" height="1"><feGaussianBlur stdDeviation="0.5" result="b"/><feComposite in="SourceGraphic" in2="b"/></filter>"#,
    r#"<filter id="Glow" x="0" y="0" width="1" height="1"><feGaussianBlur stdDeviation="0.5" result="b"/><feBlend in="SourceGraphic" in2="b" mode="normal"/></filter>"#,
    r#"<filter id="Glow" x="0" y="0" width="1" height="1"><feDropShadow dx="0" dy="0" stdDeviation="0.5"/></filter>"#,
];

/// Columns one view pixel wide, alternately opaque blue and clear, after `xml` runs with four view
/// pixels to a raster effects pixel: an opaque and a clear column's pixel.
fn coarse_stripes(xml: &str) -> ([u8; 4], [u8; 4]) {
    let w = 16;
    let data = coarse_stripe_raster(&filter(json!({ "xml": xml })), w);
    (at(&data, w, 4, 4), at(&data, w, 5, 4))
}

fn coarse_stripe_raster(f: &SvgFilterFx, w: usize) -> Vec<u8> {
    let mut data = image(w, w, |x, _| if x % 2 == 0 { [0, 0, 255, 255] } else { [0; 4] });
    f.apply(&mut data, w, w, &space(w, w, 0.25, 1.0));
    data
}

#[test]
fn the_object_drawn_over_a_coarse_filter_keeps_the_views_pixels() {
    let w = 32;
    let stripes = image(w, w, |x, _| if x < 12 && x % 2 == 0 { [0, 0, 255, 255] } else { [0; 4] });
    let space = space(w, w, 0.25, 1.0);
    for xml in GLOWS {
        let xml = xml.replace(r#"width="1""#, r#"width="3""#).replace(r#"stdDeviation="0.5""#, r#"stdDeviation="1.5""#);
        let control = xml.replace(r#"stdDeviation="1.5""#, r#"stdDeviation="0""#);
        let mut blurred = stripes.clone();
        let mut unblurred = stripes.clone();
        filter(json!({ "xml": xml })).apply(&mut blurred, w, w, &space);
        filter(json!({ "xml": control })).apply(&mut unblurred, w, w, &space);

        let (opaque, clear) = (at(&blurred, w, 4, 4), at(&blurred, w, 5, 4));
        assert_eq!(opaque, [0, 0, 255, 255], "{xml}: the object's own pixel");
        assert!(clear[3] > 0 && clear[3] < 255, "{xml}: the coarse underlay shows between the object's columns ({clear:?})");
        // This sample is more than one coarse pixel past the last stripe.
        let (glow, control) = (at(&blurred, w, 18, 16)[3], at(&unblurred, w, 18, 16)[3]);
        assert_eq!(control, 0, "{xml}: resampling alone leaves the sample clear");
        assert!(glow > control + 5, "{xml}: blur reaches the sample ({glow} versus {control})");
    }
}

#[test]
fn a_coarse_filter_with_a_clear_underlay_keeps_the_object_sharp() {
    let xml = r#"<filter id="E" x="0" y="0" width="1" height="1"><feFlood flood-opacity="0" result="n"/><feMerge><feMergeNode in="n"/><feMergeNode in="SourceGraphic"/></feMerge></filter>"#;
    let f = filter(json!({ "xml": xml }));
    let w = 16;
    assert!(f.under.is_some());
    let data = coarse_stripe_raster(&f, w);
    assert_eq!(at(&data, w, 4, 4), [0, 0, 255, 255], "the opaque column keeps the object's own pixel");
    assert_eq!(at(&data, w, 5, 4), [0; 4], "the clear column stays clear");
}

#[test]
fn a_coarse_filter_with_a_clear_underlay_keeps_a_thin_column() {
    // The region covers columns 3 through 6. With primitive lengths in the object's box, the coarse
    // layer rounds down to x = 0 and is one pixel wide: it misses the source column at coarse x = 1.5.
    let (w, column) = (32, 6);
    let color = [0, 0, 255, 255];
    for units in ["", r#" primitiveUnits="objectBoundingBox""#] {
        let xml = format!(
            r#"<filter id="E"{units} filterUnits="userSpaceOnUse" x="0.75" y="0" width="1" height="8"><feFlood flood-opacity="0" result="n"/><feMerge><feMergeNode in="n"/><feMergeNode in="SourceGraphic"/></feMerge></filter>"#
        );
        let mut data = image(w, w, |x, _| if x == column { color } else { [0; 4] });
        filter(json!({ "xml": xml })).apply(&mut data, w, w, &space(w, w, 0.25, 1.0));
        for y in 0..w {
            assert_eq!(at(&data, w, column, y), color, "{xml}: the source column stays sharp at row {y}");
        }
    }
}

#[test]
fn a_narrow_region_at_the_coarse_canvas_edge_keeps_the_source_column() {
    // With the filter's origin, x spans [-0.0625, 0.25) on the coarse canvas, less than one of
    // its pixels. In view pixels it spans [-0.25, 1), covering column 0.
    let xml = r#"<filter id="E" filterUnits="userSpaceOnUse" x="0.9375" y="0" width="0.3125" height="4"><feFlood flood-opacity="0" result="n"/><feMerge><feMergeNode in="n"/><feMergeNode in="SourceGraphic"/></feMerge></filter>"#;
    let mut f = filter(json!({ "xml": xml, "origin": [-1.0, 0.0] }));
    let w = 16;
    let color = [0, 0, 255, 255];
    let mut data = image(w, w, |x, _| if x <= 1 { color } else { [0; 4] });
    let mut whole = data.clone();
    let space = space(w, w, 0.25, 1.0);
    f.apply(&mut data, w, w, &space);
    f.under = None;
    f.apply(&mut whole, w, w, &space);

    assert_eq!(at(&data, w, 0, 8), color, "the source column inside the region stays sharp");
    assert_eq!(at(&data, w, 1, 8), [0; 4], "the source column outside the region is clipped");
    assert!(at(&whole, w, 0, 8)[3] > 0, "the whole filter at the coarse resolution draws the column too");
    assert_eq!(at(&whole, w, 1, 8), [0; 4], "and is cut to the region at the view's pixels");
}

#[test]
fn a_coarse_filter_with_a_failed_underlay_stays_clear() {
    // The flood's subregion is in the filter's region but outside the working raster, so resvg fails
    // when feTile copies it.
    let xml = r#"<filter id="E" x="0" y="0" width="8" height="1"><feFlood x="20" y="0" width="1" height="1" result="n"/><feTile in="n" result="t"/><feMerge><feMergeNode in="t"/><feMergeNode in="SourceGraphic"/></feMerge></filter>"#;
    let mut f = filter(json!({ "xml": xml }));
    let w = 16;
    assert!(f.under.is_some());
    let data = coarse_stripe_raster(&f, w);
    f.under = None;
    assert_eq!(data, coarse_stripe_raster(&f, w));
    assert_eq!(data, vec![0; w * w * 4], "the filter error clears the output");
}

/// The rest of a filter that the object is drawn over keeps its last primitive's subregion, the
/// filter's region: it is not cut to those of the results it still reads. A primitive without a
/// size before it is clear and leaves the object drawn over the rest too.
#[test]
fn the_rest_under_the_object_is_not_cut_to_its_inputs() {
    let w = 32;
    let space = space(w, w, 0.25, 1.0);
    let run = |units: &str, flood: &str, last: &str| {
        let xml = format!(
            r##"<filter id="F" x="0" y="0" width="1" height="1" {units}><feFlood flood-color="#ff0000" {flood} result="f"/><feOffset dx="{}" result="moved"/><feOffset width="0" result="none"/>{last}</filter>"##,
            if units.is_empty() { "4" } else { "0.5" }
        );
        let f = filter(json!({ "xml": xml }));
        assert!(f.under.is_some(), "{xml}");
        let mut data = image(w, w, |x, _| if (x < 4 && x % 2 == 0) || x == w - 1 { [0, 0, 255, 255] } else { [0; 4] });
        f.apply(&mut data, w, w, &space);
        data
    };
    let boxed = r#"primitiveUnits="objectBoundingBox""#;
    for last in
        [r#"<feMerge><feMergeNode in="moved"/><feMergeNode in="SourceGraphic"/></feMerge>"#, r#"<feComposite in="SourceGraphic" in2="moved"/>"#]
    {
        for (units, flood) in [("", r#"x="0" y="0" width="2" height="8""#), (boxed, r#"x="0" y="0" width="0.25" height="1""#)] {
            let data = run(units, flood, last);
            assert_eq!(at(&data, w, 0, 8), [0, 0, 255, 255], "{units} {last}: the object at the view's pixels");
            assert_eq!(at(&data, w, 1, 8), [0; 4], "{units} {last}: nothing between its columns");
            assert_eq!(at(&data, w, 20, 8), [255, 0, 0, 255], "{units} {last}: the flood where the offset moves it");
            assert_eq!(at(&data, w, 28, 8), [0; 4], "{units} {last}: past the flood");
        }
    }
}

/// An absolute length in a region in units of the object's box is that many boxes (`11px` is 11 boxes): the
/// rest under the object is drawn over that region.
#[test]
fn the_rest_under_the_object_fills_the_region_as_it_is_read() {
    let w = 16;
    let xml = r##"<filter id="F" x="-10" y="0" width="11px" height="1"><feFlood flood-color="#ff0000" x="-2" y="0" width="20" height="8" result="f"/><feMerge><feMergeNode in="f"/><feMergeNode in="SourceGraphic"/></feMerge></filter>"##;
    let data = coarse_stripe_raster(&filter(json!({ "xml": xml })), w);
    assert_eq!(at(&data, w, 4, 8), [0, 0, 255, 255], "the object");
    assert_eq!(at(&data, w, 5, 8), [255, 0, 0, 255], "the flood between its columns");
}

#[test]
fn a_filter_with_the_object_under_its_result_runs_coarse_as_a_whole() {
    for xml in [
        // The object under the glow.
        r#"<filter id="Over" x="0" y="0" width="1" height="1"><feGaussianBlur stdDeviation="0.5" result="b"/><feMerge><feMergeNode in="SourceGraphic"/><feMergeNode in="b"/></feMerge></filter>"#,
        // Only the object.
        r#"<filter id="Only" x="0" y="0" width="1" height="1"><feMerge><feMergeNode in="SourceGraphic"/></feMerge></filter>"#,
        // A subregion on the last primitive clips the object.
        r#"<filter id="Sub" x="0" y="0" width="1" height="1"><feGaussianBlur stdDeviation="0.5" result="b"/><feMerge x="0" y="0" width="4" height="4"><feMergeNode in="b"/><feMergeNode in="SourceGraphic"/></feMerge></filter>"#,
        // A composite other than over.
        r#"<filter id="Xor" x="0" y="0" width="1" height="1"><feGaussianBlur stdDeviation="0.5" result="b"/><feComposite in="SourceGraphic" in2="b" operator="xor"/></filter>"#,
        // A blend other than normal.
        r#"<filter id="Mul" x="0" y="0" width="1" height="1"><feGaussianBlur stdDeviation="0.5" result="b"/><feBlend in="SourceGraphic" in2="b" mode="multiply"/></filter>"#,
    ] {
        let (opaque, _) = coarse_stripes(xml);
        assert!(opaque[3] < 255, "{xml}: blended at the raster effects resolution ({opaque:?})");
    }
    // A turned user space measures the object's box on the coarse canvas.
    let w = 16;
    let mut data = image(w, w, |x, _| if x % 2 == 0 { [0, 0, 255, 255] } else { [0; 4] });
    filter(json!({ "xml": GLOWS[0], "axes": [0.0, 1.0, -1.0, 0.0] })).apply(&mut data, w, w, &space(w, w, 0.25, 1.0));
    assert!(at(&data, w, 4, 4)[3] < 255, "turned: blended at the raster effects resolution");
}

#[test]
fn the_object_drawn_over_mixes_colors_in_the_filters_color_space() {
    // Half-transparent white over black.
    let (white, black) = ([128, 128, 128, 128], [0, 0, 0, 255]);
    let srgb = over(white, black, false);
    let linear = over(white, black, true);
    assert_eq!(srgb[3], 255);
    assert!(linear[0] > srgb[0] + 40, "linear light mixes half white over black lighter: {linear:?} against {srgb:?}");
    assert_eq!(over([0, 0, 255, 255], black, true), [0, 0, 255, 255], "an opaque pixel as it is");
    assert_eq!(over([0; 4], [10, 20, 30, 40], false), [10, 20, 30, 40], "nothing over a pixel leaves it");
    // The last primitive's color-interpolation-filters decides; the filter's own when it sets none.
    let glow = |on_filter: &str, on_merge: &str| {
        let xml = format!(
            r#"<filter id="G"{on_filter}><feGaussianBlur stdDeviation="0.5" result="b"/><feMerge{on_merge}><feMergeNode in="b"/><feMergeNode in="SourceGraphic"/></feMerge></filter>"#
        );
        filter(json!({ "xml": xml })).under.map(|u| u.linear)
    };
    assert_eq!(glow("", ""), Some(true), "linear RGB by default");
    assert_eq!(glow(r#" color-interpolation-filters="sRGB""#, ""), Some(false));
    assert_eq!(glow(r#" color-interpolation-filters="sRGB""#, r#" color-interpolation-filters="linearRGB""#), Some(true));
    assert_eq!(glow("", r#" color-interpolation-filters="auto""#), None, "a value the composite doesn't follow: the whole filter runs");
    let spaced = r#"<filter id="G"><feGaussianBlur stdDeviation="0.5" result="b"/><feMerge><feMergeNode in="b"/><feMergeNode in=" SourceGraphic "/></feMerge></filter>"#;
    assert!(filter(json!({ "xml": spaced })).under.is_none(), "an input usvg reads as a result name");
}

#[test]
fn the_object_drawn_over_a_coarse_filter_stays_inside_its_region() {
    let w = 16;
    let half = r#"<filter id="Half" x="0" y="0" width="0.5" height="1"><feGaussianBlur stdDeviation="0.5" result="b"/><feMerge><feMergeNode in="b"/><feMergeNode in="SourceGraphic"/></feMerge></filter>"#;
    let mut data = image(w, w, |_, _| [0, 0, 255, 255]);
    filter(json!({ "xml": half })).apply(&mut data, w, w, &space(w, w, 0.25, 1.0));
    assert_eq!(at(&data, w, 2, 8), [0, 0, 255, 255], "inside the region");
    assert_eq!(at(&data, w, 8, 8), [0; 4], "the first pixel outside the region");
    assert_eq!(at(&data, w, 12, 8), [0; 4], "outside it: cut like the rest of the result");
}

#[test]
fn clipping_a_projected_region_keeps_the_raster_corners_it_covers() {
    let diamond = [(-92.0, 8.0), (8.0, -92.0), (108.0, 8.0), (8.0, 108.0)].map(|(x, y)| Point::new(x, y));
    let polygon = clip_region(diamond, 16, 16);
    assert!(polygon.len() >= 3);
    for (x, y) in [(0.0, 0.0), (16.0, 0.0), (16.0, 16.0), (0.0, 16.0)] {
        let corner = Point::new(x, y);
        let mut edges = polygon.iter().copied().zip(polygon.iter().copied().cycle().skip(1));
        assert!(edges.all(|(a, b)| (b - a).cross(corner - a) > 0.0), "{corner:?} lies inside the clipped diamond");
    }
    let outside = diamond.map(|p| p + craft_geom::Vec2::new(200.0, 0.0));
    assert!(clip_region(outside, 16, 16).is_empty());
}

#[test]
fn a_large_filter_region_keeps_the_object_drawn_over_it() {
    let glow = r#"<filter id="Glow" filterUnits="userSpaceOnUse" x="-10000000" y="-10000000" width="10000020" height="10000020"><feGaussianBlur stdDeviation="0.5" result="b"/><feMerge><feMergeNode in="b"/><feMergeNode in="SourceGraphic"/></feMerge></filter>"#;
    let (opaque, clear) = coarse_stripes(glow);
    assert_eq!(opaque, [0, 0, 255, 255]);
    assert!(clear[3] > 0, "the glow is visible between the source columns");
}

#[test]
fn input_only_primitives_keep_clear_input_clear() {
    let w = 8;
    for primitives in [
        r#"<feOffset in="SourceGraphic" dx="1"/>"#,
        r#"<feGaussianBlur in="SourceAlpha" stdDeviation="1"/>"#,
        r#"<feOffset in="FillPaint"/>"#,
        r#"<feMerge><feMergeNode in="BackgroundImage"/></feMerge>"#,
        r#"<feOffset in="unknown"/><feOffset in="unknown"/>"#,
        r#"<feOffset result="shifted"/><feMerge><feMergeNode in="shifted"/><feMergeNode/></feMerge>"#,
        r#"<feMorphology operator="erode" radius="1"/>"#,
        r#"<feTile/>"#,
        r#"<feDropShadow flood-color="red"/>"#,
        r#"<feBlend in="SourceGraphic" in2="SourceGraphic" mode="multiply"/>"#,
        r#"<feDisplacementMap in="SourceGraphic" in2="SourceGraphic" scale="2"/>"#,
        r#"<feOffset dx="1"/><feFlood width="0"/>"#,
    ] {
        let f = filter(json!({"xml": format!(r#"<filter id="f">{primitives}</filter>"#)}));
        assert!(f.needs_input(), "{primitives}");
        let mut pixels = vec![0; w * w * 4];
        f.apply(&mut pixels, w, w, &space(w, w, 1.0, 1.0));
        assert_eq!(pixels, vec![0; w * w * 4], "{primitives}");
    }
    for primitives in ["<feFlood/>", r#"<feOffset dx="1"/><feOffset width="0"/><feFlood/>"#] {
        let flood = filter(json!({"xml": format!(r#"<filter id="f">{primitives}</filter>"#)}));
        assert!(!flood.needs_input(), "{primitives}");
        let mut pixels = image(w, w, |x, _| if x < 2 { [0, 0, 255, 255] } else { [0; 4] });
        flood.apply(&mut pixels, w, w, &space(w, w, 1.0, 1.0));
        assert_eq!(at(&pixels, w, 0, 4), [0, 0, 0, 255], "{primitives}");
    }
    let blended = filter(json!({"xml": r#"<filter id="f"><feFlood/><feBlend in2="SourceGraphic"/></filter>"#}));
    assert!(!blended.needs_input());
}

#[test]
fn draws_nothing_new_without_content_or_a_readable_filter() {
    let w = 8;
    let mut empty = vec![0; w * w * 4];
    filter(json!({ "xml": RED_FLOOD })).apply(&mut empty, w, w, &space(w, w, 1.0, 1.0));
    assert!(empty.iter().all(|v| *v == 0), "a flood cut to a source that draws nothing");
    // A filter that doesn't read the source draws on art that draws no pixels: the raster is its box.
    let mut clear = vec![0; w * w * 4];
    filter(json!({ "xml": "<filter id=\"G\"><feFlood flood-color=\"#00ff00\"/></filter>" })).apply(&mut clear, w, w, &space(w, w, 1.0, 1.0));
    assert_eq!(at(&clear, w, 4, 4), [0, 255, 0, 255]);
    let e = Effect { id: SVG_FILTER.into(), params: json!({ "xml": "<g/>" }), visible: true };
    assert!(raster_effects(&[e]).is_empty(), "not a filter: the object is drawn without it");
    let e = Effect { id: SVG_FILTER.into(), params: json!({ "xml": "<filter id=\"x\" width=\"0\"><feOffset/></filter>" }), visible: true };
    assert!(raster_effects(&[e]).is_empty(), "a filter resvg can't draw: the object is drawn without it");
}

#[test]
fn outset_is_how_far_the_region_reaches() {
    let b = Rect::new(0.0, 0.0, 100.0, 50.0);
    assert!((filter(json!({ "xml": RED_FLOOD })).outset(b) - 10.0).abs() < 1e-9, "the default region: 10% of the width");
    let wide = r#"<filter id="w" x="-50%" y="0" width="200%" height="100%"><feOffset/></filter>"#;
    assert!((filter(json!({ "xml": wide })).outset(b) - 50.0).abs() < 1e-9);
    let user = r#"<filter id="u" filterUnits="userSpaceOnUse" x="-10" y="0" width="60" height="25"><feOffset/></filter>"#;
    assert!((filter(json!({ "xml": user, "scale": 2.0 })).outset(b) - 20.0).abs() < 1e-9, "user units times scale");
    let inside = r#"<filter id="i" x="0" y="0" width="1" height="1"><feOffset/></filter>"#;
    assert_eq!(filter(json!({ "xml": inside })).outset(b), 0.0);
    // User-space lengths in points: -30 pt is -40 user units.
    let points = r#"<filter id="p" filterUnits="userSpaceOnUse" x="-30pt" y="0" width="100" height="50"><feOffset/></filter>"#;
    assert!((filter(json!({ "xml": points })).outset(b) - 40.0).abs() < 1e-9);
    // In user space, a percentage is a share of the object's box; em, ex and a missing length
    // take the default region's share of it.
    let viewport = r#"<filter id="v" filterUnits="userSpaceOnUse" x="-50%" y="0" width="10" height="10"><feOffset/></filter>"#;
    assert!((filter(json!({ "xml": viewport })).outset(b) - 50.0).abs() < 1e-9);
    let far = r#"<filter id="r" filterUnits="userSpaceOnUse" x="-1000%" y="0" width="3000%" height="10"><feOffset/></filter>"#;
    assert!((filter(json!({ "xml": far })).outset(b) - 1900.0).abs() < 1e-9, "however far it reaches");
    let font = r#"<filter id="f" filterUnits="userSpaceOnUse" x="-100em" y="0" width="10" height="10"><feOffset/></filter>"#;
    assert!((filter(json!({ "xml": font })).outset(b) - 10.0).abs() < 1e-9, "relative to the font");
    let default = r#"<filter id="d" filterUnits="userSpaceOnUse"><feOffset/></filter>"#;
    assert!((filter(json!({ "xml": default })).outset(b) - 10.0).abs() < 1e-9);
    // In the bounding box, a length with a unit is as many boxes as it has user units. An em is 12 of them and
    // an ex is 6. What isn't a length takes the default.
    let unit = r#"<filter id="u" x="-5mm"><feOffset/></filter>"#;
    assert!((filter(json!({ "xml": unit })).outset(b) - 100.0 * 5.0 * 96.0 / 25.4).abs() < 1e-6);
    for (x, reach) in [("-5em", 6000.0), ("-5ex", 3000.0), ("-5 mm", 10.0), ("-5q", 10.0)] {
        let xml = format!(r#"<filter id="e" x="{x}"><feOffset/></filter>"#);
        assert!((filter(json!({ "xml": xml })).outset(b) - reach).abs() < 1e-6, "{x}");
    }
}

#[test]
fn a_filter_keeps_the_prefixes_an_ancestor_declares() {
    let svg = r#"<svg:svg xmlns:svg="http://www.w3.org/2000/svg" xmlns:x="urn:other"><svg:defs><svg:filter id="Pre"><svg:feOffset dx="1"/></svg:filter></svg:defs></svg:svg>"#;
    let (found, skipped) = filters_in(svg);
    assert_eq!((found.len(), skipped), (1, 0));
    assert_eq!(
        found[0].1, r#"<svg:filter xmlns:svg="http://www.w3.org/2000/svg" id="Pre"><svg:feOffset dx="1"/></svg:filter>"#,
        "only the prefix it uses"
    );
    // A declaration on the filter itself, with spaces around its `=`, is kept as it is.
    let own = r#"<svg xmlns="http://www.w3.org/2000/svg"><defs><s:filter xmlns:s = "http://www.w3.org/2000/svg" id="Own"><s:feOffset/></s:filter></defs></svg>"#;
    let (found, skipped) = filters_in(own);
    assert_eq!((found.len(), skipped), (1, 0));
    assert_eq!(found[0].1, r#"<s:filter xmlns:s = "http://www.w3.org/2000/svg" id="Own"><s:feOffset/></s:filter>"#);
    // The same declaration again on the filter, and text like one inside an attribute's value.
    let again = r#"<s:svg xmlns:s="http://www.w3.org/2000/svg"><s:filter xmlns:s="http://www.w3.org/2000/svg" id="A"><s:feOffset/></s:filter><s:filter id="B" color-profile=" xmlns:s = x"><s:feOffset/></s:filter></s:svg>"#;
    let (found, skipped) = filters_in(again);
    assert_eq!((found.len(), skipped), (2, 0), "{found:?}");
    assert!(found[1].1.starts_with(r#"<s:filter xmlns:s="http://www.w3.org/2000/svg" id="B""#), "{found:?}");
}

#[test]
fn filter_forms_tell_filters_with_the_same_primitives_apart() {
    let a = filter_form(r#"<filter id="a"><feOffset dx="1"/></filter>"#).unwrap();
    let b = filter_form(r#"<filter id="b"><feOffset dx="2"/></filter>"#).unwrap();
    assert_eq!(a.primitives.len(), 1);
    assert_ne!(a, b);
    assert_eq!(filter_form(r#"<filter id="c"><feOffset dx="1"/></filter>"#), Some(a), "the id doesn't count");
}

/// A filter whose lengths are fractions of the object's box is found on an object of any size.
#[test]
fn a_filter_form_in_box_units_is_compared_on_the_object() {
    let form = |xml: &str| filter_form(xml).unwrap();
    let quarter = form(r#"<filter id="a" primitiveUnits="objectBoundingBox"><feOffset dx="0.25" dy="0.1"/></filter>"#);
    let whole = form(r#"<filter id="b" primitiveUnits="objectBoundingBox"><feOffset dx="1" dy="0.1"/></filter>"#);
    // On a box of 40 by 20 the first moves the art by 10, 2, and on one of 10 by 20 the second does.
    let drawn = form(r#"<filter id="c"><feOffset dx="10" dy="2"/></filter>"#);
    for (size, expected) in [((40.0, 20.0), [true, false]), ((10.0, 20.0), [false, true])] {
        assert_eq!([&quarter, &whole].map(|written| drawn.has_primitives_of(written, Some(size))), expected, "{size:?}");
    }
    // The region of a filter in user units on an object of 40 by 20 at 100, 50.
    let there = form(r#"<filter id="d" filterUnits="userSpaceOnUse" x="96" y="48" width="48" height="24"><feOffset x="110" width="20"/></filter>"#);
    let object = Some(Rect::new(100.0, 50.0, 140.0, 70.0));
    let wide = form(r#"<filter id="e" x="-0.5" width="2"><feOffset/></filter>"#);
    assert_eq!([&quarter, &wide].map(|written| there.has_region_of(written, object)), [true, false]);
    // Its primitive is cut to the middle half of the object, and along y to the region.
    let half = form(r#"<filter id="f" primitiveUnits="objectBoundingBox"><feOffset x="0.25" width="0.5"/></filter>"#);
    assert_eq!([&half, &quarter].map(|written| there.has_subregions_of(written, object)), [true, false]);
    // How far down the page the object is does not change how closely the sides along x are compared.
    let on_page = |width: &str| form(&format!(r#"<filter id="g"><feOffset x="1" y="10000000" width="{width}" height="100"/></filter>"#));
    let ten = on_page("10");
    assert_eq!([on_page("10"), on_page("20")].map(|written| ten.has_subregions_of(&written, None)), [true, false]);
}

/// The color space of each primitive counts, set on it or on the filter.
#[test]
fn a_filter_form_has_the_color_spaces_of_its_primitives() {
    let form = |on_filter: &str, on_last: &str| {
        filter_form(&format!(r#"<filter id="a" {on_filter}><feOffset/><feGaussianBlur stdDeviation="1" {on_last}/></filter>"#)).unwrap()
    };
    let (srgb, linear) = (r#"color-interpolation-filters="sRGB""#, r#"color-interpolation-filters="linearRGB""#);
    let last_in_srgb = form("", srgb);
    let others = [form(linear, srgb), form("", ""), form(srgb, "")];
    assert_eq!(others.map(|written| last_in_srgb.has_color_spaces_of(&written)), [true, false, false]);
}

/// The sums that a filter on an object allows hold the sum of each filter that it can be there. The sums of filters
/// with other numbers, and with the same numbers in another order, lie outside.
#[test]
fn the_sum_of_a_filter_form_tells_which_filters_one_on_an_object_can_be() {
    let object = Rect::new(100.0, 50.0, 140.0, 70.0);
    let form = |on_filter: &str, on_offset: &str| filter_form(&format!(r#"<filter id="a" {on_filter}><feOffset {on_offset}/></filter>"#)).unwrap();
    // The default region on this object of 40 by 20, and an offset by a quarter of its width and a tenth of its height.
    let region = r#"filterUnits="userSpaceOnUse" x="96" y="48" width="48" height="24""#;
    let drawn = form(region, r#"dx="10" dy="2""#);
    let in_box = |on_filter: &str, on_offset: &str| form(&format!(r#"primitiveUnits="objectBoundingBox" {on_filter}"#), on_offset);
    let quarter = r#"dx="0.25" dy="0.1""#;
    let units = Units { box_lengths: Some(true), box_region: Some(true), subregions: false };
    for (on_filter, on_offset, expected) in [
        ("", quarter, true),
        ("", r#"dx="0.26" dy="0.1""#, false),
        ("", r#"dx="-0.25" dy="0.1""#, false),
        ("", r#"dx="0.1" dy="0.25""#, false),
        (r#"x="-0.11""#, quarter, false),
    ] {
        let sum = in_box(on_filter, on_offset).sum(units);
        assert_eq!(drawn.sums_of(units, object).contains(&sum), expected, "{on_filter} {on_offset}");
    }
    // The region and the lengths count only when they are among the numbers.
    let (other_region, other_offset) = (in_box(r#"x="-0.11""#, quarter), in_box("", r#"dx="0.26" dy="0.1""#));
    for (counted, expected) in [(Units { box_region: None, ..units }, [true, false]), (Units { box_lengths: None, ..units }, [false, true])] {
        let sums = [&other_region, &other_offset].map(|written| written.sum(counted));
        assert_eq!(sums.map(|sum| drawn.sums_of(counted, object).contains(&sum)), expected, "{counted:?}");
    }
    // So do the subregions. This one is 24 wide, which is 0.6 of the width of the object.
    let cut = form(region, r#"dx="10" dy="2" x="96" y="48" width="24" height="24""#);
    let all = Units { subregions: true, ..units };
    let sums = ["0.6", "0.5"].map(|width| in_box("", &format!(r#"{quarter} width="{width}""#)).sum(all));
    assert_eq!(sums.map(|sum| cut.sums_of(all, object).contains(&sum)), [true, false]);
    // In user units the lengths are the same numbers on each object.
    let user = Units { box_lengths: Some(false), box_region: Some(false), subregions: false };
    let sums = ["10", "10.001"].map(|dx| form(region, &format!(r#"dx="{dx}" dy="2""#)).sum(user));
    assert_eq!(sums.map(|sum| drawn.sums_of(user, object).contains(&sum)), [true, false]);
    // The sides of a subregion are the same numbers there too.
    let all_user = Units { subregions: true, ..user };
    let sums = ["24", "24.1"].map(|width| form(region, &format!(r#"dx="10" dy="2" x="96" y="48" width="{width}" height="24""#)).sum(all_user));
    assert_eq!(sums.map(|sum| cut.sums_of(all_user, object).contains(&sum)), [true, false]);
    // No length is a fraction of a box without a width, so each filter can be the one on it.
    let flat = Rect::new(100.0, 50.0, 100.0, 70.0);
    assert_eq!(drawn.sums_of(units, flat), f64::NEG_INFINITY..=f64::INFINITY);
    // The same is true of a box without a height when only the lengths count.
    let lengths = Units { box_region: None, ..units };
    let flat = Rect::new(0.0, 0.0, 1.5, 0.0);
    assert_eq!(drawn.sums_of(lengths, flat), f64::NEG_INFINITY..=f64::INFINITY);
    // The smallest offset of single precision, times 1.5, rounds to twice that offset.
    let tiny = in_box("", r#"dx="1e-45""#);
    let drawn = form(r#"primitiveUnits="userSpaceOnUse""#, r#"dx="2.8e-45""#);
    let object = Rect::new(0.0, 0.0, 1.5, 1.5);
    assert!(drawn.has_primitives_of(&tiny, Some((1.5, 1.5))));
    assert!(drawn.sums_of(lengths, object).contains(&tiny.sum(lengths)));
}

/// Filters are of one kind when their primitives differ only in numbers that are lengths or sides.
#[test]
fn filter_forms_of_one_kind_differ_only_in_their_lengths() {
    let form = |primitive: &str| filter_form(&format!(r#"<filter id="a">{primitive}</filter>"#)).unwrap();
    let moved = form(r#"<feOffset dx="1" result="moved"/>"#);
    for (primitive, same) in [
        (r#"<feOffset dx="2" dy="3" width="5" result="moved"/>"#, true),
        (r#"<feOffset dx="1" result="other"/>"#, false),
        (r#"<feOffset dx="1" in="SourceAlpha" result="moved"/>"#, false),
        (r#"<feGaussianBlur stdDeviation="1" result="moved"/>"#, false),
    ] {
        assert_eq!(form(primitive).kind() == moved.kind(), same, "{primitive}");
    }
    assert_eq!(["moved", "other"].map(|name| moved.has_result(name)), [true, false]);
}

/// A flood without opacity paints nothing, and usvg reads a primitive without an area as such a flood.
#[test]
fn a_filter_form_tells_which_primitives_paint_nothing() {
    let xml = r#"<filter id="a"><feFlood flood-opacity="0"/><feOffset width="0" dx="1"/><feFlood/><feOffset dx="1"/></filter>"#;
    assert_eq!(filter_form(xml).unwrap().clear, [true, true, false, false]);
}

#[test]
fn costly_parameters_are_capped() {
    for (xml, why) in [
        ("<filter id=\"a\"><feMorphology radius=\"101\"/></filter>", "radius is at most 100"),
        ("<filter id=\"a\"><feMorphology radius=\"2 1e9\"/></filter>", "radius is at most 100"),
        ("<filter id=\"a\"><feMorphology radius=\"50+500\"/></filter>", "radius is at most 100"),
        ("<filter id=\"a\"><feGaussianBlur stdDeviation=\"501\"/></filter>", "stdDeviation is at most 500"),
        ("<filter id=\"a\"><feDropShadow stdDeviation=\"1 9e9\"/></filter>", "stdDeviation is at most 500"),
        (
            "<filter id=\"a\"><feDiffuseLighting kernelUnitLength=\"101\"><feDistantLight/></feDiffuseLighting></filter>",
            "kernelUnitLength is at most 100",
        ),
    ] {
        let e = check(xml).expect_err(xml);
        assert!(e.contains(why), "{xml}: {e}");
    }
    assert_eq!(check("<filter id=\"a\"><feMorphology radius=\"100\"/></filter>"), Ok("a".into()));
    // usvg also reads attributes in the SVG, XLink and XML namespaces by their local names.
    for prefixed in [
        "<filter id=\"a\" xmlns:s=\"http://www.w3.org/2000/svg\"><feMorphology s:radius=\"1000\"/></filter>",
        "<filter id=\"a\" xmlns:s=\"http://www.w3.org/2000/svg\"><feGaussianBlur s:stdDeviation=\"1e6\"/></filter>",
    ] {
        assert!(check(prefixed).is_err(), "{prefixed}");
    }
}

/// A filter is drawn and written rebuilt from its filter elements and their filter attributes:
/// no comments, text, descriptions, other attributes or prefixes.
#[test]
fn the_filter_is_drawn_and_written_from_its_filter_parts_alone() {
    let xml = concat!(
        "<filter id=\"a\" xmlns:s=\"http://www.w3.org/2000/svg\" data-x=\"1\"><!-- note --><desc>&lt;script&gt;</desc><title>T</title>",
        "<feFlood flood-color=\"blue\" style=\"flood-color: red; fill: url(#x); flood-opacity: url(#y)\" foo=\"&quot;\"/>",
        "<feMorphology s:radius=\"2\"/><feImage xlink:href=\"data:image/png;base64,AAAA\"/></filter>",
    );
    let f = filter(json!({ "xml": xml }));
    assert_eq!(
        f.xml(),
        "<filter id=\"a\"><feFlood flood-color=\"red\"/><feMorphology radius=\"2\"/><feImage href=\"data:image/png;base64,AAAA\"/></filter>"
    );
    // An image keeps how it is scaled, as a style declaration.
    for image in [
        "<filter id=\"i\"><feImage image-rendering=\"pixelated\" href=\"data:image/png;base64,AAAA\"/></filter>",
        "<filter id=\"i\"><feImage style=\"image-rendering: pixelated; fill: red\" href=\"data:image/png;base64,AAAA\"/></filter>",
    ] {
        assert_eq!(
            filter(json!({ "xml": image })).xml(),
            "<filter id=\"i\"><feImage href=\"data:image/png;base64,AAAA\" style=\"image-rendering:pixelated\"/></filter>",
            "{image}"
        );
    }
    // `currentColor` keeps the color it names.
    let colored = filter(json!({ "xml": "<filter id=\"c\" color=\"red\"><feFlood flood-color=\"currentColor\" style=\"color: blue\"/></filter>" }));
    assert_eq!(colored.xml(), "<filter id=\"c\" color=\"red\"><feFlood flood-color=\"currentColor\" color=\"blue\"/></filter>");
}

/// An image of a filter is a PNG, JPEG, GIF or WebP, by its bytes, within the pixel cap by its header.
#[test]
fn filter_images_are_small_raster_images() {
    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = craft_image_codecs::Image::from_raw(
            w,
            h,
            craft_image_codecs::ChannelLayout::Rgba,
            craft_image_codecs::SampleType::U8,
            vec![0; (w * h * 4) as usize],
        )
        .unwrap();
        craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap()
    }
    let raster_image = |data| raster_image_sized(data).map(|(kind, _)| kind);
    assert!(matches!(raster_image(Arc::new(png(2, 2))), Some(usvg::ImageKind::PNG(_))));
    assert_eq!(raster_image_sized(Arc::new(png(3, 2))).map(|(_, n)| n), Some(6), "its pixel count");
    // A header that claims more pixels than the cap: the IHDR's width, with its CRC fixed.
    let mut big = png(2, 2);
    big[16..20].copy_from_slice(&5000u32.to_be_bytes());
    big[20..24].copy_from_slice(&5000u32.to_be_bytes());
    let crc = crc32(&big[12..29]);
    big[29..33].copy_from_slice(&crc.to_be_bytes());
    assert!(raster_image(Arc::new(big)).is_none(), "past the pixel cap");
    assert!(raster_image(Arc::new(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>".to_vec())).is_none(), "SVG");
    assert!(raster_image(Arc::new(vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0])).is_none(), "compressed SVG");
}

/// A 2 × 2 PNG whose header claims `w` × `h` pixels (its IHDR rewritten, with the CRC fixed).
fn png_claiming(w: u32, h: u32) -> Vec<u8> {
    let mut out = craft_image_codecs::encode(
        &craft_image_codecs::Image::from_raw(2, 2, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, vec![0; 16]).unwrap(),
        craft_image_codecs::Format::Png,
        &craft_image_codecs::EncodeOptions::default(),
    )
    .unwrap();
    out[16..20].copy_from_slice(&w.to_be_bytes());
    out[20..24].copy_from_slice(&h.to_be_bytes());
    let crc = crc32(&out[12..29]);
    out[29..33].copy_from_slice(&crc.to_be_bytes());
    out
}

/// A filter's images share the pixel cap: images that are each within it but pass it together
/// are refused.
#[test]
fn a_filters_images_share_the_pixel_cap() {
    let img = |w: u32, h: u32| format!("<feImage href=\"data:image/png;base64,{}\"/>", base64(&png_claiming(w, h)));
    let half = img(4096, 2048);
    let err = check(&format!("<filter id=\"a\">{half}{}</filter>", img(4096, 2049))).unwrap_err();
    assert!(err.contains("pixels in all"), "{err}");
    let err = check(&format!("<filter id=\"a\">{half}{half}{}</filter>", img(1, 1))).unwrap_err();
    assert!(err.contains("pixels in all"), "{err}");
    assert!(check(&format!("<filter id=\"a\">{half}{half}</filter>")).is_ok(), "two halves fill the cap exactly");
}

/// The data URLs of a filter's images have a limit of their own, beside that for the rest of its text. SVG
/// output writes a filter with long images in a form that import reads back.
#[test]
fn a_filters_images_have_their_own_size_limit() {
    // A PNG file whose data URL is `length` bytes long: what follows its last chunk isn't read.
    let url = |length: usize| {
        let mut png = png_claiming(2, 2);
        let head = "data:image/png;base64,";
        png.resize((length - head.len()) / 4 * 3, 0);
        format!("{head}{}", base64(&png))
    };
    let filter_of = |urls: &[&str], text: usize| {
        let images: String = urls.iter().map(|url| format!(r#"<feImage href="{url}"/>"#)).collect();
        let empty = r#"<filter id="a"><feOffset result=""/></filter>"#.len() + images.len() - urls.iter().map(|url| url.len()).sum::<usize>();
        format!(r#"<filter id="a">{images}<feOffset result="{}"/></filter>"#, "r".repeat(text - empty))
    };
    let (half, small) = (url(SvgFilter::MAX_PICTURES / 2), url(SvgFilter::MAX_XML));
    for (urls, text, fits) in [
        (vec![half.as_str(), &half], 200, true),
        (vec![half.as_str(), &half], SvgFilter::MAX_XML, true),
        (vec![half.as_str(), &half], SvgFilter::MAX_XML + 1, false),
        (vec![half.as_str(), &half, &small], 200, false),
    ] {
        let xml = filter_of(&urls, text);
        assert_eq!(check(&xml).is_ok(), fits, "{} images, {text}: {:?}", urls.len(), check(&xml));
        assert_eq!(xml.len() - SvgFilter::pictures(&xml), text);
    }
    let f = filter(json!({ "xml": filter_of(&[&half, &half], 200) }));
    let written = f.written_xml(Rect::new(0.0, 0.0, 10.0, 10.0)).unwrap();
    assert_eq!(written.matches(&half).count(), 2);
    assert_eq!(check(&written), Ok("a".into()));
}

/// The image limit is for a filter's own images: the object it runs on is its source graphic
/// whatever its size.
#[test]
fn a_large_object_is_still_the_source_graphic() {
    let w = 4097;
    let mut d = blue_square(w, 0);
    filter(json!({ "xml": RED_FLOOD })).apply(&mut d, w, w, &space(w, w, 1.0, 1.0));
    assert_eq!(at(&d, w, w / 2, w / 2), [255, 0, 0, 255]);
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut c = !0u32;
    for b in bytes {
        c ^= u32::from(*b);
        for _ in 0..8 {
            c = if c & 1 == 1 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

/// A user-space region in percentages is written in user units, measured against the object's box.
#[test]
fn a_region_measured_against_the_box_is_written_out() {
    let far = r#"<filter id="r" filterUnits="userSpaceOnUse" x="-50%" y="0" width="200%" height="10"><feOffset/></filter>"#;
    let f = filter(json!({ "xml": far, "origin": [10.0, 0.0] }));
    assert_eq!(
        // The object over 10..30 pt of the page: 0..20 of the user space that starts at the origin.
        f.written_xml(Rect::new(0.0, 0.0, 20.0, 10.0)).as_deref(),
        Some(r#"<filter id="r" filterUnits="userSpaceOnUse" x="-10" y="0" width="40" height="10"><feOffset/></filter>"#)
    );
    let plain = filter(json!({ "xml": RED_FLOOD }));
    assert_eq!(plain.written_xml(Rect::new(0.0, 0.0, 1.0, 1.0)).as_deref(), Some(plain.xml()));
}

/// A filter at the size limit whose region is measured against the box still draws: written in
/// user units, the region can make the drawn form longer than the limit.
#[test]
fn a_filter_at_the_size_limit_draws_with_its_measured_region() {
    let open = r#"<filter id="r" filterUnits="userSpaceOnUse" x="-1%" y="-1%" width="1%" height="1%"><feOffset result=""#;
    let close = r#""/><feOffset/></filter>"#;
    let xml = format!("{open}{}{close}", "a".repeat(SvgFilter::MAX_XML - open.len() - close.len()));
    assert_eq!(xml.len(), SvgFilter::MAX_XML);
    assert_eq!(check(&xml), Ok("r".into()));
    let f = filter(json!({ "xml": xml }));
    let drawn = f.with_region(f.xml(), Rect::new(0.123456789, 0.123456789, 1000.987654321, 1000.987654321)).unwrap();
    assert!(drawn.len() > SvgFilter::MAX_XML, "the region written out is longer: {} bytes", drawn.len());
    assert!(with_id(&drawn, DRAWN_ID).is_some(), "the drawn form is read");
}

/// SVG output writes a filter live only when the form it writes, with its region and id, is one
/// SVG import reads back: at most [`SvgFilter::MAX_XML`] bytes. A filter at the limit whose region
/// is measured against the box, one at the limit whose id is a character long, and one whose
/// shadows make its SVG 1.1 form longer are left to be written as other pixel effects are.
#[test]
fn svg_output_writes_a_filter_only_in_a_form_import_reads() {
    let at_limit = |open: &str, close: &str| {
        let xml = format!("{open}{}{close}", "a".repeat(SvgFilter::MAX_XML - open.len() - close.len()));
        assert_eq!((xml.len(), check(&xml).is_ok()), (SvgFilter::MAX_XML, true));
        filter(json!({ "xml": xml }))
    };
    let measured = at_limit(
        r#"<filter id="r" filterUnits="userSpaceOnUse" x="-1%" y="-1%" width="1%" height="1%"><feOffset result=""#,
        r#""/><feOffset/></filter>"#,
    );
    let short_id = at_limit(r#"<filter id="r"><feOffset result=""#, r#""/><feOffset/></filter>"#);
    let shadows = format!(r#"<filter id="s">{}<feOffset result="{}"/></filter>"#, "<feDropShadow/>".repeat(12), "a".repeat(SvgFilter::MAX_XML - 400));
    assert!(check(&shadows).is_ok() && shadows.len() <= SvgFilter::MAX_XML);
    for f in [measured, short_id, filter(json!({ "xml": shadows }))] {
        assert!(!f.writes_as_svg11() && f.written_xml(Rect::new(0.0, 0.0, 10.0, 10.0)).is_none(), "{} bytes", f.xml().len());
    }
    // Room for the id and the longest region: still written, and read back.
    let open = r#"<filter id="r" filterUnits="userSpaceOnUse" x="-1%" y="-1%" width="1%" height="1%"><feOffset result=""#;
    let close = r#""/><feOffset/></filter>"#;
    let xml = format!("{open}{}{close}", "a".repeat(MAX_WRITTEN_XML - REGION_ROOM - open.len() - close.len()));
    let f = filter(json!({ "xml": xml }));
    assert!(f.writes_as_svg11());
    let id = format!("u_vc_unique_-filter-{}", usize::MAX);
    let out = with_id(&f.written_xml(Rect::new(0.123456789, 0.123456789, 1000.987654321, 1000.987654321)).unwrap(), &id).unwrap();
    assert!(out.len() <= SvgFilter::MAX_XML && check(&out).is_ok(), "{} bytes", out.len());
    // The longest numbers a region can take still fit.
    let far = f.written_xml(Rect::new(-f64::MIN_POSITIVE, -f64::MIN_POSITIVE, f64::MAX / 4.0, f64::MAX / 4.0)).unwrap();
    assert!(with_id(&far, &id).is_some_and(|out| out.len() <= SvgFilter::MAX_XML));
    for v in [-f64::MIN_POSITIVE, -5e-324, -2.225073858507201e-308, f64::MIN, -1.0 / 3.0] {
        assert!(format!("{v}").len() <= MAX_NUMBER_TEXT, "{v:e}");
    }
    assert_eq!(format!("{}", -f64::MIN_POSITIVE).len(), MAX_NUMBER_TEXT);
}

/// Only a type selector naming a filter or one of its elements, or `*`, lets a style sheet reach
/// filters: class, id, attribute and pseudo-class names that contain "filter" or "fe" don't.
#[test]
fn style_sheets_reach_filters_only_through_their_type_selectors() {
    let reaches = |sheet: &str| {
        let svg = format!("<svg xmlns=\"http://www.w3.org/2000/svg\"><style>{sheet}</style></svg>");
        Styles::of(&roxmltree::Document::parse(&svg).unwrap()).reach_filters
    };
    for sheet in
        [".filter-button { color: red }", "#feature, .fe-icon { fill: blue }", "[data-filter] { fill: red }", "a:hover, rect.filter { stroke: red }"]
    {
        assert!(!reaches(sheet), "{sheet}");
    }
    for sheet in
        ["filter { x: 0 }", "FeFlood { flood-color: red }", "svg|feBlend { mode: multiply }", "* { color: red }", "g :is(feGaussianBlur) { x: 0 }"]
    {
        assert!(reaches(sheet), "{sheet}");
    }
}

/// An attribute selector styles a filter whose elements carry that attribute, whatever its value
/// or namespace prefix; a filter without it is not affected.
#[test]
fn an_attribute_selector_styles_a_filter_with_that_attribute() {
    let depends = |sheet: &str, filter: &str| {
        let svg = format!("<svg xmlns=\"http://www.w3.org/2000/svg\"><style>{sheet}</style><defs>{filter}</defs></svg>");
        let doc = roxmltree::Document::parse(&svg).unwrap();
        let f = doc.descendants().find(|n| n.tag_name().name() == "filter").unwrap();
        depends_on_styles(f, &Styles::of(&doc))
    };
    let tagged = r#"<filter id="a"><feFlood data-tone="warm"/></filter>"#;
    let plain = r#"<filter id="a"><feFlood/></filter>"#;
    for sheet in ["[data-tone] { flood-color: red }", "[data-tone=\"warm\"] { flood-color: red }", "[svg|data-tone ~= warm] { x: 0 }"] {
        assert!(depends(sheet, tagged), "{sheet}");
        assert!(!depends(sheet, plain), "{sheet}");
    }
}

/// An element around a filter that only sets `display` does not style the filter. One that sets any other
/// property may.
#[test]
fn the_display_of_an_element_around_a_filter_does_not_style_it() {
    let depends = |style: &str| {
        let svg = format!("<svg xmlns=\"http://www.w3.org/2000/svg\"><g style=\"{style}\"><filter id=\"a\"><feFlood/></filter></g></svg>");
        let doc = roxmltree::Document::parse(&svg).unwrap();
        let f = doc.descendants().find(|n| n.tag_name().name() == "filter").unwrap();
        depends_on_styles(f, &Styles::of(&doc))
    };
    for style in ["display:none!important", " Display : none ; display:inline;", ""] {
        assert!(!depends(style), "{style:?}");
    }
    for style in ["color:red", "display:none;flood-color:red", "display:none;/*;*/color:red", "--display:none"] {
        assert!(depends(style), "{style:?}");
    }
}

#[test]
fn filters_of_reads_at_most_256_filters() {
    let many = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\">{}</svg>",
        (0..300).map(|i| format!("<filter id=\"f{i}\"><feOffset/></filter>")).collect::<String>()
    );
    let doc = roxmltree::Document::parse(&many).unwrap();
    let (found, skipped) = filters_of(&doc, &many, usize::MAX, |_| false);
    assert_eq!((found.len(), skipped), (MAX_FILTERS_READ, 300 - MAX_FILTERS_READ));
}

/// However large `scale` makes them, a morphology radius spans at most 32 pixels of the raster the
/// filter runs on, and a standard deviation at most 512.
#[test]
fn costly_lengths_are_clamped_in_pixels() {
    let sp = space(10, 10, 0.5, 0.5);
    let morph = filter(json!({ "xml": "<filter id=\"m\"><feMorphology radius=\"100\"/></filter>", "scale": 1000.0 }));
    let s = morph.resolution(&sp, 10.0);
    assert!(100.0 * 1000.0 / 0.5 * s <= 32.0 + 1e-6, "{s}");
    let blur = filter(json!({ "xml": "<filter id=\"b\"><feGaussianBlur stdDeviation=\"500\"/></filter>", "scale": 1000.0 }));
    let s = blur.resolution(&sp, 10.0);
    assert!(500.0 * 1000.0 / 0.5 * s <= 512.0 + 1e-6, "{s}");
    // At a fine raster too (1200 ppi): the cap holds.
    let fine = space(10, 10, 0.06, 0.06);
    let s = morph.resolution(&fine, 10.0);
    assert!(100.0 * 1000.0 / 0.06 * s <= 32.0 + 1e-6, "{s}");
    let small = filter(json!({ "xml": "<filter id=\"s\"><feMorphology radius=\"1\"/></filter>" }));
    assert_eq!(small.resolution(&sp, 10.0), 1.0, "a small radius runs at the raster's own pixels");
    // In the object's bounding box, a radius is a fraction of its box: half a 4096-pixel box.
    let boxed = filter(json!({ "xml": "<filter id=\"o\" primitiveUnits=\"objectBoundingBox\"><feMorphology radius=\"0.5\"/></filter>" }));
    let s = boxed.resolution(&sp, 4096.0);
    assert!(0.5 * 4096.0 * s <= 32.0 + 1e-6, "{s}");
}

/// A filter that `check` refuses is never drawn, whatever path put it in an effect.
#[test]
fn an_unchecked_filter_is_not_drawn() {
    for xml in [
        "<filter id=\"a\"><feOffset/><script>alert(1)</script></filter>",
        "<filter id=\"a\"><feMorphology radius=\"1e6\"/></filter>",
        "<filter id=\"a\" onload=\"x()\"><feOffset/></filter>",
    ] {
        let e = Effect { id: SVG_FILTER.into(), params: json!({ "xml": xml }), visible: true };
        assert!(raster_effects(&[e]).is_empty(), "{xml}");
    }
}

/// Scale Strokes & Effects scales the filter's lengths with the art: the points a unit measures.
#[test]
fn scaling_the_effect_scales_its_units() {
    let mut e = Effect { id: SVG_FILTER.into(), params: json!({ "xml": RED_FLOOD }), visible: true };
    crate::scale_effect(&mut e, 2.0);
    assert_eq!(e.params["scale"], json!(2.0));
    crate::scale_effect(&mut e, 0.25);
    assert_eq!(e.params["scale"], json!(0.5));
}

/// Mapping a filter's user space takes every point of it where the map takes what it painted. A
/// move changes `origin` alone, and turning back to the document's axes drops `axes`. A scale past
/// the effect's range stops at its limit, the least one for a map that flattens the space, and the
/// size that `axes` hold stays in them. A map that isn't finite, or a filter with `axes` the effect
/// refuses, changes nothing.
#[test]
fn mapping_the_user_space_takes_the_filter_with_it() {
    let effect = |params: serde_json::Value| Effect { id: SVG_FILTER.into(), params, visible: true };
    let start = effect(json!({"xml": RED_FLOOD, "scale": 2.0, "origin": [10.0, 20.0], "axes": [1.0, 0.0, 0.5, 1.0]}));
    let mapped = |from: &Effect, a: Affine| {
        let mut e = from.clone();
        map_user_space(&mut e, a);
        e
    };
    let moved = mapped(&start, Affine::translate((5.0, -5.0)));
    assert_eq!(moved.params, json!({"xml": RED_FLOOD, "scale": 2.0, "origin": [15.0, 15.0], "axes": [1.0, 0.0, 0.5, 1.0]}));
    let turn = Affine::translate((30.0, 0.0)) * Affine::rotate(0.4) * Affine::scale_non_uniform(-3.0, 0.5);
    let to_doc = |e: &Effect| filter(e.params.clone()).to_doc();
    let (got, want) = (to_doc(&mapped(&start, turn)), turn * to_doc(&start));
    let off: f64 = got.as_coeffs().iter().zip(want.as_coeffs()).map(|(a, b)| (a - b).abs()).sum();
    assert!(off < 1e-9, "{got:?} {want:?}");

    let mirrored = effect(json!({"xml": RED_FLOOD, "axes": [-1.0, 0.0, 0.0, 1.0]}));
    let back = mapped(&mirrored, Affine::scale_non_uniform(-1.0, 1.0));
    assert!(back.params.get("axes").is_none(), "{:?}", back.params);
    assert_eq!(back.params["scale"], json!(1.0));
    // So do turns that add up to a whole one, whatever rounding they leave.
    let half = Affine::rotate(std::f64::consts::PI);
    let whole = mapped(&effect(json!({"xml": RED_FLOOD})), half * half);
    assert!(whole.params.get("axes").is_none(), "{:?}", whole.params);

    for (a, scale) in [(Affine::scale_non_uniform(0.0, 1.0), 0.001), (Affine::scale(1.0e-6), 0.001), (Affine::scale(1.0e6), 1000.0)] {
        let e = mapped(&start, a);
        assert_eq!(e.params["scale"], json!(scale), "{a:?}");
        let p = a * Point::new(10.0, 20.0);
        assert_eq!(filter(e.params.clone()).to_doc().translation(), p.to_vec2(), "{a:?}");
    }
    // Upright units mirrored past the range keep the mirrored axes.
    let upright = effect(json!({"xml": RED_FLOOD}));
    let e = mapped(&upright, Affine::scale_non_uniform(-4096.0, 4096.0));
    assert_eq!((&e.params["scale"], &e.params["axes"]), (&json!(1000.0), &json!([-1.0, 0.0, 0.0, 1.0])));
    // A size that `scale` and `axes` hold together past the range stays: a turn or a mirror changes
    // no length, and a scale further out stops there.
    let close = |a: Affine, b: Affine| a.as_coeffs().iter().zip(b.as_coeffs()).all(|(x, y)| (x - y).abs() <= 1e-9 * y.abs().max(1.0));
    for (scale, size) in [(1000.0, 2.0), (0.001, 0.5)] {
        let sized = effect(json!({"xml": RED_FLOOD, "scale": scale, "axes": [size, 0.0, 0.0, size]}));
        for a in [Affine::rotate(0.4), Affine::rotate(std::f64::consts::PI), Affine::scale_non_uniform(-1.0, 1.0)] {
            let (got, want) = (to_doc(&mapped(&sized, a)), a * to_doc(&sized));
            assert!(close(got * Affine::scale(1.0 / scale), want * Affine::scale(1.0 / scale)), "{scale} {a:?}: {got:?} {want:?}");
        }
        let past = mapped(&sized, Affine::scale(if size > 1.0 { 3.0 } else { 0.25 }));
        assert!(close(to_doc(&past) * Affine::scale(1.0 / scale), Affine::scale(size)), "{scale}: {:?}", past.params);
    }
    // A size inside the range stops at its limit, whatever part of it the axes held.
    for (scale, size, by) in [(1000.0, 0.5, 2.1), (0.001, 2.0, 0.25)] {
        let e = mapped(&effect(json!({"xml": RED_FLOOD, "scale": scale, "axes": [size, 0.0, 0.0, size]})), Affine::scale(by));
        assert!(close(to_doc(&e) * Affine::scale(1.0 / scale), Affine::IDENTITY), "{scale}: {:?}", e.params);
    }
    // Axes the effect refuses once `scale` holds the whole size keep their size.
    let thin = effect(json!({"xml": RED_FLOOD, "axes": [1000.0, 0.0, 0.0, 0.00001]}));
    let e = mapped(&thin, Affine::scale_non_uniform(-1.0, 1.0));
    assert_eq!((&e.params["scale"], &e.params["axes"]), (&json!(1.0), &json!([-1000.0, 0.0, 0.0, 0.00001])));
    // When it refuses those too, `scale` grows until every number fits: axes at the limit still turn.
    let double = effect(json!({"xml": RED_FLOOD, "axes": [2.0, 0.0, 0.0, 2.0]}));
    let edge = effect(json!({"xml": RED_FLOOD, "axes": [1000.0, 1000.0, 1000.0, 999.9995]}));
    let turn = Affine::rotate(-std::f64::consts::FRAC_PI_4);
    // The last one squeezes the space below the least size, and its long side keeps its length.
    let cases = [
        (&double, Affine::scale_non_uniform(100.0, 0.00001), 0.2),
        (&edge, turn, std::f64::consts::SQRT_2),
        (&upright, Affine::scale_non_uniform(1.0, 1.0e-7), 0.001),
    ];
    for (from, a, scale) in cases {
        let e = mapped(from, a);
        assert!((e.params["scale"].as_f64().unwrap() - scale).abs() < 1e-6, "{:?}", e.params);
        assert!(close(to_doc(&e), a * to_doc(from)), "{a:?}: {:?}", e.params);
    }
    // Axes too narrow for any `scale` keep their values.
    let e = mapped(&double, Affine::scale_non_uniform(1000.0, 0.0000001));
    assert!((e.params["scale"].as_f64().unwrap() - 0.01).abs() < 1e-9, "{:?}", e.params);
    assert_eq!(e.params["axes"], double.params["axes"]);
    assert_eq!(mapped(&start, Affine::translate((f64::INFINITY, 0.0))), start);
    let refused = effect(json!({"xml": RED_FLOOD, "axes": [1.0, 0.0, 0.0, 0.0]}));
    assert_eq!(mapped(&refused, Affine::translate((5.0, 5.0))), refused);
}

/// The form SVG output writes, for a filter that fills a 10 × 10 point box.
fn written(xml: &str) -> Option<String> {
    filter(json!({ "xml": xml })).written_xml(Rect::new(0.0, 0.0, 10.0, 10.0))
}

/// SVG 1.1 output writes an image's reference as `xlink:href`; the filter as it is drawn and
/// listed keeps `href`.
#[test]
fn an_image_is_written_with_an_xlink_reference() {
    let data = format!("data:image/png;base64,{}", base64(&png_claiming(2, 2)));
    let f = filter(json!({ "xml": format!(r#"<filter id="i"><feImage href="{data}"/></filter>"#) }));
    assert_eq!(f.xml(), format!(r#"<filter id="i"><feImage href="{data}"/></filter>"#));
    let out = f.written_xml(Rect::new(0.0, 0.0, 10.0, 10.0)).unwrap();
    assert_eq!(out, format!(r#"<filter id="i"><feImage xlink:href="{data}"/></filter>"#));
    assert!(f.writes_as_svg11());
    assert_eq!(check(&out), Ok("i".into()), "the written form reads back");
}

/// Tabs and line breaks in an image's URL mean nothing, in its scheme and type too. The filter as
/// it is drawn and written has none, since XML would read them back as spaces.
#[test]
fn an_images_url_is_read_without_its_tabs_and_line_breaks() {
    let body = base64(&png_claiming(2, 2));
    let (start, end) = body.split_at(8);
    for (prefix, read) in [("da&#9;ta:image/png", "data:image/png"), ("DA&#13;&#10;TA:ima&#10;ge/p&#9;ng", "DATA:image/png")] {
        let f = filter(json!({ "xml": format!(r#"<filter id="i"><feImage href="{prefix};base64,{start}&#10;{end}"/></filter>"#) }));
        let url = format!("{read};base64,{body}");
        assert_eq!(f.xml(), format!(r#"<filter id="i"><feImage href="{url}"/></filter>"#), "{prefix}");
        assert_eq!(f.written_xml(Rect::new(0.0, 0.0, 10.0, 10.0)), Some(format!(r#"<filter id="i"><feImage xlink:href="{url}"/></filter>"#)));
    }
    for refused in [
        "java&#9;script:x()",
        "fi&#10;le:///photo.png",
        "da&#9;ta:image/svg+xml;base64,PHN2Zy8+",
        "da&#9;ta:;base64,AAAA",
        "da ta:image/png;base64,AAAA",
        "da&#9;ta:image/png",
    ] {
        let e = check(&format!(r#"<filter id="i"><feImage href="{refused}"/></filter>"#)).expect_err(refused);
        assert!(e.contains("WebP data: URLs"), "{refused}: {e}");
    }
}

/// SVG 1.1 has no `feDropShadow`: it is written as the primitives Filter Effects gives as its
/// equivalent, with its defaults, input, result and subregion, and results no other primitive uses.
#[test]
fn a_drop_shadow_is_written_as_svg_1_1_primitives() {
    assert_eq!(
        written(r#"<filter id="s"><feDropShadow/></filter>"#).as_deref(),
        Some(concat!(
            r#"<filter id="s"><feGaussianBlur in="SourceGraphic" stdDeviation="2"/><feOffset dx="2" dy="2" result="vcShadow0"/><feFlood/>"#,
            r#"<feComposite in2="vcShadow0" operator="in" result="vcShadow1"/><feMerge><feMergeNode in="vcShadow1"/><feMergeNode in="SourceGraphic"/></feMerge></filter>"#,
        ))
    );
    // Its input, result, subregion, color space and flood; a name the filter uses is not taken.
    let given = r#"<filter id="s"><feOffset dx="1" result="vcShadow0"/><feDropShadow in="vcShadow0" result="r" x="1" width="5" dx="3" dy="-1" stdDeviation="1 2" flood-color="rgba(255,0,0,0.5)" flood-opacity="50%" color-interpolation-filters="sRGB"/></filter>"#;
    assert_eq!(
        written(given).as_deref(),
        Some(concat!(
            r#"<filter id="s"><feOffset dx="1" result="vcShadow0"/>"#,
            r#"<feGaussianBlur in="vcShadow0" stdDeviation="1 2" color-interpolation-filters="sRGB"/><feOffset dx="3" dy="-1" result="vcShadow1" color-interpolation-filters="sRGB"/>"#,
            r##"<feFlood flood-color="#ff0000" flood-opacity="0.25098" color-interpolation-filters="sRGB"/>"##,
            r#"<feComposite in2="vcShadow1" operator="in" result="vcShadow2" color-interpolation-filters="sRGB"/>"#,
            r#"<feMerge x="1" width="5" result="r" color-interpolation-filters="sRGB"><feMergeNode in="vcShadow2"/><feMergeNode in="vcShadow0"/></feMerge></filter>"#,
        ))
    );
    // An implicit input, or a result no earlier primitive has, is the previous result, named.
    for shadow in [r#"<feDropShadow dx="1"/>"#, r#"<feDropShadow in="nowhere" dx="1"/>"#] {
        let out = written(&format!(r#"<filter id="s"><feFlood flood-color="blue"/>{shadow}</filter>"#)).unwrap();
        assert!(out.starts_with(r##"<filter id="s"><feFlood flood-color="#0000ff" result="vcShadow0"/><feGaussianBlur in="vcShadow0""##), "{out}");
        assert!(out.ends_with(r#"<feMergeNode in="vcShadow0"/></feMerge></filter>"#), "{out}");
        assert_eq!(check(&out), Ok("s".into()), "the written form reads back");
    }
    // What SVG 1.1 can't hold leaves the filter to be written as other pixel effects are.
    for xml in [
        r#"<filter id="s"><feDropShadow flood-color="currentColor"/></filter>"#,
        // The shadow of a result with a subregion of its own, also through others.
        r#"<filter id="s"><feFlood x="1" y="1" width="5" height="5"/><feDropShadow/></filter>"#,
        r#"<filter id="s"><feFlood width="5" result="a"/><feOffset dx="1"/><feMerge><feMergeNode/><feMergeNode in="a"/></feMerge><feDropShadow/></filter>"#,
    ] {
        let f = filter(json!({ "xml": xml }));
        assert!(!f.writes_as_svg11() && f.written_xml(Rect::new(0.0, 0.0, 10.0, 10.0)).is_none(), "{xml}");
    }
    // One that also reads the source, or an `feTile`, has the filter's region again.
    for between in [r#"<feMerge><feMergeNode/><feMergeNode in="SourceGraphic"/></feMerge>"#, "<feTile/>"] {
        let xml = format!(r#"<filter id="s"><feFlood x="1" y="1" width="5" height="5"/>{between}<feDropShadow/></filter>"#);
        assert!(written(&xml).is_some(), "{xml}");
    }
    // An offset that isn't a number is the shadow's default, which an `feOffset` doesn't share.
    let out = written(r#"<filter id="s"><feDropShadow dx="bad" dy="-3"/></filter>"#).unwrap();
    assert!(out.contains(r#"<feOffset dx="2" dy="-3""#), "{out}");
    // Expanded shadows past the primitive cap.
    let many = format!(r#"<filter id="s">{}</filter>"#, "<feDropShadow/>".repeat(13));
    assert!(!filter(json!({ "xml": many })).writes_as_svg11());
}

/// A filter with a shadow in units of the object's box is written in user units for the box it is drawn on,
/// which holds the strokes that the box of an SVG viewer leaves out. Import reads what is written.
#[test]
fn a_shadow_in_box_units_is_written_in_user_units() {
    let xml = r#"<filter id="s" width="150%" primitiveUnits="objectBoundingBox"><feMorphology operator="dilate"/><feMorphology radius="0.5 0"/><feDisplacementMap in2="SourceAlpha" scale="0.5"/><feOffset x="0.5" y="25%" width="0.5" height="50%"/><feDropShadow in="SourceGraphic" dx="0.25" dy="0.5" stdDeviation="0.125"/></filter>"#;
    let f = filter(json!({ "xml": xml }));
    assert!(f.measured() && f.writes_as_svg11());
    let out = f.written_xml(Rect::new(100.0, 50.0, 140.0, 58.0)).unwrap();
    let doc = roxmltree::Document::parse(&out).unwrap();
    let root = doc.root_element();
    let sides = |n: roxmltree::Node| ["x", "y", "width", "height"].map(|k| n.attribute(k).unwrap().parse::<f64>().unwrap());
    assert_eq!([root.attribute("filterUnits"), root.attribute("primitiveUnits")], [Some("userSpaceOnUse"); 2]);
    let region = sides(root);
    let off = region.iter().zip([96.0, 49.2, 60.0, 9.6]).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
    assert!(off < 1e-9, "{region:?}");
    let all = |name: &str, k: &str| -> Vec<String> {
        root.children().filter(|n| n.tag_name().name() == name).filter_map(|n| n.attribute(k).map(str::to_string)).collect()
    };
    assert_eq!(all("feMorphology", "radius"), ["40 8", "20 8"]);
    assert_eq!(all("feDisplacementMap", "scale"), ["12"]);
    assert_eq!(sides(root.children().find(|n| n.has_attribute("width")).unwrap()), [120.0, 52.0, 20.0, 4.0]);
    assert_eq!([all("feOffset", "dx"), all("feOffset", "dy"), all("feGaussianBlur", "stdDeviation")], [["10"], ["4"], ["5 1"]]);
    assert_eq!(check(&out), Ok("s".into()));
    // Lengths past what import reads stay in units of the box.
    let tall = Rect::new(0.0, 0.0, 40.0, 8000.0);
    let far = f.written_xml(tall).unwrap();
    assert!(far.contains(r#"primitiveUnits="objectBoundingBox""#), "{far}");
    // An SVG viewer measures another box when the object has strokes, or none at all for a level line.
    for viewer_box in [Some(tall.inset(-5.0)), None] {
        let far = f.written_xml_on(tall, viewer_box).unwrap();
        assert!(far.contains(r#"primitiveUnits="userSpaceOnUse""#) && far.contains(r#"stdDeviation="5 1000""#), "{far}");
    }
}

/// A side of a shadow's subregion with a unit counts as that many boxes when a viewer measures another box. An
/// em is the 12 units that the filter is drawn with.
#[test]
fn a_boxed_shadow_keeps_a_subregion_with_units() {
    let xml = r#"<filter id="s" primitiveUnits="objectBoundingBox"><feDropShadow x="0.5px" y="25%" width="2px" height="1em" dx="0.25" dy="1" stdDeviation="0.01"/></filter>"#;
    let f = filter(json!({ "xml": xml }));
    let out = f.written_xml_on(Rect::new(100.0, 50.0, 140.0, 58.0), None).unwrap();
    let doc = roxmltree::Document::parse(&out).unwrap();
    let root = doc.root_element();
    assert_eq!(root.attribute("primitiveUnits"), Some("userSpaceOnUse"));
    let sized: Vec<_> = root.children().filter(|n| n.has_attribute("width")).collect();
    let [shadow] = sized.as_slice() else { panic!("{out}") };
    assert_eq!(["x", "y", "width", "height"].map(|k| shadow.attribute(k).unwrap()), ["120", "52", "80", "96"]);
    // A box whose region is past the largest number has no lengths in user units.
    let huge = Rect::new(0.0, 0.0, f64::MAX, 8.0);
    assert_eq!(f.written_xml_on(huge, None), None);
    assert!(f.written_xml(huge).is_some_and(|out| out.contains(r#"primitiveUnits="objectBoundingBox""#)));
}

/// The region that usvg reads for filter `xml` on an object whose box is `b`, and the subregions of its primitives.
fn read_regions(xml: &str, b: Rect) -> (usvg::NonZeroRect, Vec<usvg::NonZeroRect>) {
    let id = check(xml).unwrap();
    let svg = format!(
        r#"<svg xmlns="{SVG_NS}" width="100" height="100"><defs>{xml}</defs><rect x="{}" y="{}" width="{}" height="{}" filter="url(#{id})"/></svg>"#,
        b.x0,
        b.y0,
        b.width(),
        b.height()
    );
    let tree = usvg::Tree::from_str(&svg, &options()).unwrap();
    let read = first_filter(tree.root()).unwrap();
    (read.rect(), read.primitives().iter().map(usvg::filter::Primitive::rect).collect())
}

/// A length with a unit in the region of a filter in units of the object's box counts as that many boxes, also
/// one relative to the font. The written region is the one that the filter has when it is read.
#[test]
fn a_boxed_shadow_keeps_a_region_with_units() {
    let b = Rect::new(100.0, 0.0, 140.0, 20.0);
    for (x, width, sides) in [("-0.5px", "2px", ["80", "0", "80", "20"]), ("-1em", "3ex", ["-380", "0", "720", "20"])] {
        let xml = format!(r#"<filter id="s" x="{x}" y="0" width="{width}" height="1" primitiveUnits="objectBoundingBox"><feDropShadow/></filter>"#);
        let out = filter(json!({ "xml": xml })).written_xml(b).unwrap();
        let doc = roxmltree::Document::parse(&out).unwrap();
        assert_eq!(["x", "y", "width", "height"].map(|k| doc.root_element().attribute(k).unwrap()), sides);
        assert_eq!(read_regions(&out, b).0, read_regions(&xml, b).0, "{x}");
    }
}

/// A shadow whose lengths stay in units of the box has a flood that fills the filter's region, for viewers that
/// otherwise cut the flood to the object's box. The sides that a flood sets are kept.
#[test]
fn a_shadow_left_in_box_units_floods_the_whole_region() {
    let b = Rect::new(0.0, 0.0, 40.0, 8000.0);
    let regions = [
        (r#"x="-1em" y="0" width="3em" height="150%""#, [-12.0, 0.0, 36.0, 1.5]),
        (r#"filterUnits="userSpaceOnUse" x="-20" y="-800" width="80" height="12000""#, [-0.5, -0.1, 2.0, 1.5]),
        ("", [-0.1, -0.1, 1.2, 1.2]),
    ];
    for (region, [x, y, w, h]) in regions {
        let xml = format!(
            r#"<filter id="s" {region} primitiveUnits="objectBoundingBox"><feFlood x="25%"/><feDropShadow in="SourceGraphic" stdDeviation="0.125"/></filter>"#
        );
        let out = filter(json!({ "xml": xml })).written_xml(b).unwrap();
        let doc = roxmltree::Document::parse(&out).unwrap();
        let root = doc.root_element();
        assert_eq!(root.attribute("primitiveUnits"), Some("objectBoundingBox"), "{out}");
        let floods: Vec<_> = root.children().filter(|n| n.tag_name().name() == "feFlood").collect();
        let [own, shadow] = floods.as_slice() else { panic!("{out}") };
        let sides = |n: &roxmltree::Node| ["x", "y", "width", "height"].map(|k| n.attribute(k).unwrap_or_default().to_string());
        assert_eq!(sides(shadow), [x, y, w, h].map(|v| v.to_string()));
        assert_eq!(sides(own), ["25%".to_string(), y.to_string(), w.to_string(), h.to_string()]);
        // Every primitive of the shadow has the filter's region, which is also the one it is drawn with.
        let (filled, subregions) = read_regions(&out, b);
        assert_eq!(filled, read_regions(&xml, b).0);
        let near = |r: &usvg::NonZeroRect| {
            let sides = [(r.x(), filled.x()), (r.y(), filled.y()), (r.width(), filled.width()), (r.height(), filled.height())];
            sides.iter().all(|(a, b)| (a - b).abs() < 0.01)
        };
        assert!(subregions.len() == 6 && subregions.iter().skip(1).all(near), "{filled:?}: {subregions:?}");
    }
}

/// A shadow in units of the box is written without the sides of its flood when they would make the filter too
/// long for import.
#[test]
fn a_shadow_at_the_size_limit_is_written_without_flood_sides() {
    let xml = |name: &str| {
        format!(
            r#"<filter id="s" primitiveUnits="objectBoundingBox"><feOffset result="{name}"/><feDropShadow in="SourceGraphic" stdDeviation="0.125"/></filter>"#
        )
    };
    let room = MAX_WRITTEN_XML - svg11(&xml("a")).unwrap().len();
    let b = Rect::new(0.0, 0.0, 40.0, 8000.0);
    let written = |name: String| filter(json!({ "xml": xml(&name) })).written_xml(b).unwrap();
    let longest = written("a".repeat(room + 1));
    assert!(longest.len() == MAX_WRITTEN_XML && longest.contains("<feFlood/>"), "{} bytes", longest.len());
    assert!(written("a".repeat(room / 2)).contains("<feFlood height="));
}

/// Each input is written as the primitive it reads when drawn: a result name only usvg gives (to
/// a primitive without a `result`, here the shadow), and the inputs usvg draws as `SourceGraphic`.
#[test]
fn inputs_are_written_as_the_primitives_they_read() {
    let xml = r#"<filter id="s"><feOffset dx="1"/><feDropShadow in="BackgroundImage"/><feOffset dx="2"/><feMerge><feMergeNode in="result2"/><feMergeNode in="FillPaint"/></feMerge><feComposite in="result1" in2="StrokePaint"/></filter>"#;
    let out = written(xml).unwrap();
    assert_eq!(
        out,
        concat!(
            r#"<filter id="s"><feOffset dx="1" result="vcShadow1"/>"#,
            r#"<feGaussianBlur in="SourceGraphic" stdDeviation="2"/><feOffset dx="2" dy="2" result="vcShadow2"/><feFlood/>"#,
            r#"<feComposite in2="vcShadow2" operator="in" result="vcShadow3"/><feMerge result="vcShadow0"><feMergeNode in="vcShadow3"/><feMergeNode in="SourceGraphic"/></feMerge>"#,
            r#"<feOffset dx="2"/><feMerge><feMergeNode in="vcShadow0"/><feMergeNode in="SourceGraphic"/></feMerge>"#,
            r#"<feComposite in="vcShadow1" in2="SourceGraphic"/></filter>"#,
        )
    );
    assert_eq!(check(&out), Ok("s".into()), "the written form reads back");
}

/// Other values SVG 1.1 lacks: SVG 1.1 values that draw alike, or no SVG 1.1 form.
#[test]
fn values_svg_1_1_lacks_are_written_as_resvg_draws_them() {
    // `lighter` (Filter Effects) is drawn as the default `over`, and a blur has no `edgeMode`.
    assert_eq!(
        written(r#"<filter id="c"><feComposite in2="SourceAlpha" operator="lighter"/><feGaussianBlur stdDeviation="1" edgeMode="wrap"/></filter>"#)
            .as_deref(),
        Some(r#"<filter id="c"><feComposite in2="SourceAlpha"/><feGaussianBlur stdDeviation="1"/></filter>"#)
    );
    assert_eq!(
        written(r#"<filter id="c"><feBlend in2="SourceAlpha" mode="multiply"/></filter>"#).as_deref(),
        Some(r#"<filter id="c"><feBlend in2="SourceAlpha" mode="multiply"/></filter>"#)
    );
    // CSS colors as `#rrggbb`, a flood color's alpha in its opacity, a lighting color's dropped.
    assert_eq!(
        written(r#"<filter id="c" color="hsl(120, 100%, 50%)"><feFlood flood-color="transparent"/><feDiffuseLighting lighting-color="rgba(0,0,255,0.5)"><feDistantLight/></feDiffuseLighting></filter>"#)
            .as_deref(),
        Some(
            r##"<filter id="c" color="#00ff00"><feFlood flood-color="#000000" flood-opacity="0"/><feDiffuseLighting lighting-color="#0000ff"><feDistantLight/></feDiffuseLighting></filter>"##
        )
    );
    // The color and opacity that a flood inherits are those of the filter element, and the defaults where it has none.
    assert_eq!(
        written(
            r#"<filter id="c" flood-color="rgba(255,0,0,0.5)" flood-opacity="50%"><feFlood flood-color="inherit" flood-opacity="inherit"/></filter>"#
        )
        .as_deref(),
        Some(r##"<filter id="c" flood-color="#ff0000" flood-opacity="0.25098"><feFlood flood-color="#ff0000" flood-opacity="0.25098"/></filter>"##)
    );
    assert_eq!(
        written(r#"<filter id="c"><feFlood flood-color="inherit" flood-opacity="inherit"/></filter>"#).as_deref(),
        Some(r#"<filter id="c"><feFlood/></filter>"#)
    );
    // Image scaling as an SVG 1.1 keyword.
    let data = format!("data:image/png;base64,{}", base64(&png_claiming(2, 2)));
    for (given, kept) in
        [("pixelated", "optimizeSpeed"), ("crisp-edges", "optimizeSpeed"), ("smooth", "optimizeQuality"), ("auto", "optimizeQuality")]
    {
        let out = written(&format!(r#"<filter id="i"><feImage style="image-rendering:{given}" href="{data}"/></filter>"#)).unwrap();
        assert!(out.contains(&format!(r#"style="image-rendering:{kept}""#)), "{given}: {out}");
    }
    // The blend modes SVG 1.1 lacks have no SVG 1.1 form.
    for mode in LATER_BLEND_MODES {
        let f = filter(json!({ "xml": format!(r#"<filter id="b"><feBlend in2="SourceAlpha" mode="{mode}"/></filter>"#) }));
        assert!(!f.writes_as_svg11(), "{mode}");
    }
}

#[test]
fn a_region_is_written_into_one_filter_element() {
    let region = Rect::new(1.0, 2.0, 4.0, 6.5);
    let xml = with_user_regions(r#"<filter id="f" x="-10%" width="120%"><feFlood/></filter>"#, Some(region), &[]).unwrap();
    let doc = roxmltree::Document::parse(&xml).unwrap();
    let written = ["id", "filterUnits", "x", "y", "width", "height"].map(|name| doc.root_element().attribute(name).unwrap());
    assert_eq!(written, ["f", "userSpaceOnUse", "1", "2", "3", "4.5"]);
    for xml in ["<filter", "<rect/>", "<filter/><filter/>"] {
        assert_eq!(with_user_regions(xml, Some(region), &[]), None, "{xml}");
    }
    assert_eq!(with_user_regions("<filter/>", Some(Rect::new(0.0, 0.0, f64::INFINITY, 1.0)), &[]), None);
}

/// Only the sides of a subregion that have a unit are written as numbers: one that disables its primitive
/// still does.
#[test]
fn subregions_with_units_are_written_in_user_units() {
    let xml = r#"<svg:filter xmlns:svg="http://www.w3.org/2000/svg" id="f"><svg:feFlood x="10%" y="5" width="25%" height="1in"/><svg:feOffset dx="1"/><svg:feFlood width="-5%" height="50%"/></svg:filter>"#;
    let subregion = |x, y, w, h| Some(usvg::NonZeroRect::from_xywh(x, y, w, h).unwrap());
    let subregions = [subregion(20.0, 5.0, 50.0, 96.0), subregion(0.0, 0.0, 7.0, 7.0), subregion(1.0, 2.0, 3.0, 60.0)];
    assert_eq!(
        with_user_regions(xml, None, &subregions).unwrap(),
        r#"<svg:filter xmlns:svg="http://www.w3.org/2000/svg" id="f"><svg:feFlood x="20" y="5" width="50" height="96"/><svg:feOffset dx="1"/><svg:feFlood width="-5%" height="60"/></svg:filter>"#
    );
    assert_eq!(with_user_regions(xml, None, &subregions[..2]), None);
    // Without an area, a primitive with a unit in its subregion gets no width, and one without stays as it is.
    assert_eq!(
        with_user_regions(xml, None, &[None; 3]).unwrap(),
        r#"<svg:filter xmlns:svg="http://www.w3.org/2000/svg" id="f"><svg:feFlood x="10%" y="5" width="0" height="1in"/><svg:feOffset dx="1"/><svg:feFlood width="0" height="50%"/></svg:filter>"#
    );
    // A width that is not written yet comes after the element's name and its prefix.
    let lacking = r#"<svg:filter xmlns:svg="http://www.w3.org/2000/svg" id="f"><svg:feFlood x="10%" height="0"/></svg:filter>"#;
    assert_eq!(
        with_user_regions(lacking, None, &[None]).unwrap(),
        r#"<svg:filter xmlns:svg="http://www.w3.org/2000/svg" id="f"><svg:feFlood width="0" x="10%" height="0"/></svg:filter>"#
    );
}

#[test]
fn base64_pads_as_rfc_4648_does() {
    assert_eq!(base64(b""), "");
    assert_eq!(base64(b"f"), "Zg==");
    assert_eq!(base64(b"fo"), "Zm8=");
    assert_eq!(base64(b"foo"), "Zm9v");
    assert_eq!(base64(b"foobar"), "Zm9vYmFy");
}
