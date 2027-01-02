//! The document's units and ruler guides that Preserve Editing (`preserve_editing`) keeps in an
//! SVG's `<metadata>` beside the native document: an import of the SVG as plain art restores them
//! (#4646), where the art is. All SVG inputs here are synthetic and authored for these tests.

use craft_geom::{Point, Rect, shapes};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Artboard, BeyondCanvas, Document, Guide, Node, Unit};
use vectorcraft_svg::{ExportOptions, export, export_full, import};

/// Two artboards, the first away from the origin, in millimeters, with a canvas guide on the
/// layer, an artboard guide of each artboard and a horizontal canvas guide on no layer.
fn doc() -> Document {
    let mut d = Document::new(200.0, 100.0);
    d.units = Unit::Millimeters;
    d.artboards[0].rect = Rect::new(100.0, 50.0, 300.0, 150.0);
    d.artboards.push(Artboard { id: 2, name: "Artboard 2".into(), rect: Rect::new(400.0, 50.0, 500.0, 150.0), ..d.artboards[0].clone() });
    let l = d.layers[0].id;
    let r = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(110.0, 60.0, 150.0, 90.0)),
        Appearance::basic(Paint::solid(Color::rgb8(0, 0, 0)), Paint::None, 0.0),
    );
    d.insert(Some(l), usize::MAX, r).unwrap();
    for guide in [
        Guide { layer: Some(l), ..Guide::new(true, 130.0) },
        Guide { artboard: Some(1), ..Guide::new(false, 70.0) },
        Guide { artboard: Some(2), ..Guide::new(true, 450.0) },
        Guide::new(false, 120.0),
    ] {
        d.add_ruler_guide(&guide);
    }
    d
}

fn on() -> ExportOptions {
    ExportOptions { preserve_editing: true, ..ExportOptions::default() }
}

#[test]
fn units_and_guides_reopen_where_the_art_is() {
    let d = doc();
    let back = import(&export(&d, &on())).unwrap();
    assert_eq!(back.units, Unit::Millimeters);
    // The file's user space starts at the artboard's corner, as the art does.
    let layer = back.layers[0].id;
    let board = back.artboards[0].id;
    let guides: Vec<_> = back.ruler_guides().iter().map(|g| (g.vertical, (g.pos * 1000.0).round() / 1000.0, g.artboard, g.layer)).collect();
    assert_eq!(
        guides,
        vec![(true, 30.0, None, Some(layer)), (false, 20.0, Some(board), Some(layer)), (false, 70.0, None, Some(layer))],
        "the second artboard's guide stays with its artboard, which the file doesn't hold"
    );
}

/// Angled ruler guides, on the canvas and on an artboard, reopen at their angles along the same lines, where the art is.
#[test]
fn angled_guides_reopen_at_their_angles() {
    let mut d = doc();
    let layer = d.layers[0].id;
    let through = |angle: f64, p: Point| {
        let g = Guide { angle, ..Guide::new(false, 0.0) };
        Guide { pos: g.normal().dot(p.to_vec2()), ..g }
    };
    d.add_ruler_guide(&Guide { layer: Some(layer), ..through(30.0, Point::new(130.0, 70.0)) });
    d.add_ruler_guide(&Guide { artboard: Some(1), ..through(-60.0, Point::new(200.0, 100.0)) });
    let svg = export(&d, &on());
    assert_eq!(svg.matches("orientation=\"angled\"").count(), 2, "{svg}");
    let back = import(&svg).unwrap();
    let angled: Vec<_> = back.ruler_guides().into_iter().filter(|g| g.slant().is_some()).collect();
    let [canvas, board] = &angled[..] else { panic!("two angled guides: {:?}", back.ruler_guides()) };
    // The file's user space starts at the artboard's corner, as the art does.
    assert!((canvas.angle - 30.0).abs() < 1e-6 && canvas.offset(Point::new(30.0, 20.0)).abs() < 1e-3, "{canvas:?}");
    assert_eq!((canvas.artboard, canvas.layer), (None, Some(back.layers[0].id)));
    assert!((board.angle + 60.0).abs() < 1e-6 && board.offset(Point::new(100.0, 50.0)).abs() < 1e-3, "{board:?}");
    assert_eq!(board.artboard, Some(back.artboards[0].id));
}

/// The file only moves the origin, so a guide a hair off an axis is written with its own angle.
#[test]
fn a_guide_a_hair_off_an_axis_is_written_at_its_angle() {
    for angle in [0.00000001, 89.99999999, -60.0] {
        let mut d = doc();
        d.add_ruler_guide(&Guide { angle, ..Guide::new(false, 70.0) });
        let svg = export(&d, &on());
        let written = svg.split("orientation=\"angled\"").nth(1).and_then(|rest| rest.split('"').nth(3));
        assert_eq!(written, Some(angle.to_string().as_str()), "{svg}");
    }
}

/// A root transform moves, scales and turns an angled guide's line as it does the art's: the guide comes back vertical,
/// horizontal or angled as its line runs. A transform that collapses the line leaves the guide out with a warning, and an
/// angled guide without an angle is skipped.
#[test]
fn angled_settings_guides_follow_the_root_transform() {
    let svg = |transform: &str, guide: &str| {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" transform="{transform}"><metadata><vc:settings xmlns:vc="urn:vectorcraft:editing">{guide}</vc:settings></metadata></svg>"#
        )
    };
    let guide = r#"<vc:guide orientation="angled" position="0" angle="45"/>"#;
    let steep = 2_f64.atan().to_degrees();
    for (transform, vertical, angle, on) in [
        ("", false, 45.0, Point::new(5.0, -5.0)),
        ("translate(10 20)", false, 45.0, Point::new(15.0, 15.0)),
        ("scale(1 2)", false, steep, Point::new(5.0, -10.0)),
        ("rotate(90)", false, -45.0, Point::new(5.0, 5.0)),
        ("scale(0 1)", true, 0.0, Point::new(0.0, 7.0)),
    ] {
        let (d, warnings) = vectorcraft_svg::import_with_report(&svg(transform, guide)).unwrap();
        let [g] = &d.ruler_guides()[..] else { panic!("{transform}: {:?}", d.ruler_guides()) };
        assert_eq!(g.vertical, vertical, "{transform}: {g:?}");
        assert!((g.slant().unwrap_or(0.0) - angle).abs() < 1e-6 && g.offset(on).abs() < 1e-6, "{transform}: {g:?}");
        assert!(warnings.is_empty(), "{transform}: {warnings:?}");
    }
    // A large translation with a small scale keeps the line: a slope of 0.4 through the origin crosses x 0 at y 50.
    let shallow = 0.4_f64.atan().to_degrees();
    let far = format!(r#"<vc:guide orientation="angled" position="0" angle="{shallow}"/>"#);
    let (d, warnings) = vectorcraft_svg::import_with_report(&svg("translate(3000000 -1199950) scale(0.00001)", &far)).unwrap();
    let [g] = &d.ruler_guides()[..] else { panic!("{:?}", d.ruler_guides()) };
    assert!((g.angle - shallow).abs() < 1e-6 && g.offset(Point::new(0.0, 50.0)).abs() < 1e-6, "{g:?}");
    assert!(warnings.is_empty(), "{warnings:?}");
    let shifted = r#"<vc:guide orientation="angled" position="1000000" angle="45"/>"#;
    for (transform, slope) in [("matrix(1099511627776 1099511627776 0 0 0 50)", 1.0_f64), ("matrix(1099511627776 5497558138880 0 0 0 50)", 5.0)] {
        let (d, warnings) = vectorcraft_svg::import_with_report(&svg(transform, shifted)).unwrap();
        let [g] = &d.ruler_guides()[..] else { panic!("{transform}: {:?}, {warnings:?}", d.ruler_guides()) };
        assert!((g.angle + slope.atan().to_degrees()).abs() < 1e-6 && g.offset(Point::new(0.0, 50.0)).abs() < 1e-6, "{transform}: {g:?}");
        assert!(warnings.is_empty(), "{transform}: {warnings:?}");
    }
    let near_kernel = r#"<vc:guide orientation="angled" position="0" angle="45.0000000000001"/>"#;
    let (d, warnings) = vectorcraft_svg::import_with_report(&svg("matrix(1 1 1 1 0 0)", near_kernel)).unwrap();
    let [g] = &d.ruler_guides()[..] else { panic!("{:?}, {warnings:?}", d.ruler_guides()) };
    assert!((g.angle + 45.0).abs() < 1e-6 && g.offset(Point::ZERO).abs() < 1e-6, "{g:?}");
    assert!(warnings.is_empty(), "{warnings:?}");
    for pos in [vectorcraft_doc::MAX_COORD, vectorcraft_doc::MAX_COORD_INFINITE].into_iter().flat_map(|limit| [-limit, limit]) {
        let at_limit = format!(r#"<vc:guide orientation="angled" position="{pos}" angle="10"/>"#);
        let (d, warnings) = vectorcraft_svg::import_with_report(&svg("", &at_limit)).unwrap();
        let [g] = &d.ruler_guides()[..] else { panic!("{pos}: {:?}, {warnings:?}", d.ruler_guides()) };
        assert!((g.angle - 10.0).abs() < 1e-6 && (g.pos - pos).abs() < 1e-14 * pos.abs() && g.pos.abs() <= pos.abs(), "{g:?}");
        assert!(warnings.is_empty(), "{warnings:?}");
    }
    // A transform that lays a 45° guide nearly flat puts it where its line crosses x 0: at y 100√2 for position 100.
    let flat = r#"<vc:guide orientation="angled" position="100" angle="45"/>"#;
    let (d, warnings) = vectorcraft_svg::import_with_report(&svg("scale(2000000000 1)", flat)).unwrap();
    let [g] = &d.ruler_guides()[..] else { panic!("{:?}", d.ruler_guides()) };
    assert!(!g.vertical && (g.pos - 100.0 * 2_f64.sqrt()).abs() < 1e-3, "{g:?}");
    assert!(warnings.is_empty(), "{warnings:?}");
    // A strong squeeze that keeps the line apart turns it rather than dropping it.
    let tiny = 1e-14_f64;
    let squeezed = format!(r#"<vc:guide orientation="angled" position="0" angle="{tiny}"/>"#);
    let (d, warnings) = vectorcraft_svg::import_with_report(&svg("scale(0.000001 1000000000)", &squeezed)).unwrap();
    let [g] = &d.ruler_guides()[..] else { panic!("{:?}, {warnings:?}", d.ruler_guides()) };
    let turned = (1e9 * tiny.to_radians().sin()).atan2(1e-6 * tiny.to_radians().cos()).to_degrees();
    assert!((g.angle - turned).abs() < 1e-6 && g.offset(Point::ZERO).abs() < 1e-6, "{g:?}, {turned}");
    assert!(warnings.is_empty(), "{warnings:?}");
    for (transform, guide) in
        [("scale(0)", guide), ("matrix(1 1 1 1 0 0)", guide), ("scale(1 0)", r#"<vc:guide orientation="angled" position="0" angle="90"/>"#)]
    {
        let (d, warnings) = vectorcraft_svg::import_with_report(&svg(transform, guide)).unwrap();
        assert!(d.ruler_guides().is_empty(), "{transform}: {:?}", d.ruler_guides());
        assert!(warnings.iter().any(|w| w.contains("root transform")), "{transform}: {warnings:?}");
    }
    for damaged in [r#"<vc:guide orientation="angled" position="0"/>"#, r#"<vc:guide orientation="angled" position="0" angle="NaN"/>"#] {
        let (d, warnings) = vectorcraft_svg::import_with_report(&svg("", damaged)).unwrap();
        assert!(d.ruler_guides().is_empty() && warnings.is_empty(), "{damaged}: {:?}, {warnings:?}", d.ruler_guides());
    }
    let far = r#"<vc:guide orientation="angled" position="4000000.000001" angle="10"/>"#;
    let (d, warnings) = vectorcraft_svg::import_with_report(&svg("", far)).unwrap();
    let [g] = &d.ruler_guides()[..] else { panic!("{:?}, {warnings:?}", d.ruler_guides()) };
    assert!((g.pos - 4_000_000.000_001).abs() < 1e-8 && (g.angle - 10.0).abs() < 1e-6, "{g:?}");
    assert!(warnings.is_empty(), "{warnings:?}");

    let too_far = r#"<vc:guide orientation="angled" position="1000000001" angle="10"/>"#;
    let (d, warnings) = vectorcraft_svg::import_with_report(&svg("", too_far)).unwrap();
    assert!(d.ruler_guides().is_empty(), "{:?}", d.ruler_guides());
    let [warning] = &warnings[..] else { panic!("{warnings:?}") };
    assert!(BeyondCanvas::is_removal(warning) && warning.starts_with("1 guide "), "{warning}");
}

/// Written at the bounds of all art (no artboard), the file keeps every guide where it was
/// relative to the art; with two artboards the artboard guides come back as canvas guides, and
/// with one they stay artboard guides.
#[test]
fn units_and_guides_of_the_art_bounds_keep_every_guide() {
    let opts = ExportOptions { artboard: None, ..on() };
    let back = import(&export(&doc(), &opts)).unwrap();
    let guides = back.ruler_guides();
    let at = |vertical: bool| -> Vec<f64> { guides.iter().filter(|g| g.vertical == vertical).map(|g| g.pos).collect() };
    let (v, h) = (at(true), at(false));
    assert_eq!(guides.len(), 4, "{guides:?}");
    assert_eq!(v.len(), h.len(), "both orientations are retained: {guides:?}");
    // The root's size in millimeters is written at the export's precision, as for the art.
    let mut bounds = None;
    back.walk(|n| {
        if n.path_data().is_some() {
            bounds = n.geometric_bounds();
        }
    });
    let bounds = bounds.unwrap();
    assert!((v[0] - bounds.x0 - 20.0).abs() < 0.05 && (h[1] - bounds.y0 - 60.0).abs() < 0.05, "{guides:?}, {bounds:?}");
    assert!((v[1] - v[0] - 320.0).abs() < 0.05 && (h[1] - h[0] - 50.0).abs() < 0.05, "{guides:?}");
    assert!(guides.iter().all(|g| g.artboard.is_none()), "two artboards: no artboard of the file is theirs: {guides:?}");

    let mut one = doc();
    one.remove(one.ruler_guides().into_iter().find(|g| g.artboard == Some(2)).unwrap().id.unwrap()).unwrap();
    one.artboards.truncate(1);
    let original = one.ruler_guides().into_iter().find(|g| g.artboard == Some(1)).unwrap().id.unwrap();
    one.node_mut(original).unwrap().name = Some("Original artboard guide".into());
    let back = import(&export(&one, &opts)).unwrap();
    let guides = back.ruler_guides();
    assert_eq!(guides.len(), 3, "{guides:?}");
    let board = Some(back.artboards[0].id);
    let attached: Vec<_> = guides.iter().filter(|g| g.artboard == board).collect();
    assert_eq!(attached.len(), 1, "{guides:?}");
    assert_eq!(attached[0].name.as_deref(), Some("Original artboard guide"));
}

/// The settings are in the root's user space: a transform on a group that holds the art moves
/// the art, not the guides, with and without a `viewBox` that scales.
#[test]
fn a_transformed_art_group_leaves_the_guides_in_place() {
    for (root, scale) in [
        (r#"width="100" height="100""#, 1.0),
        (r#"width="100" height="100" viewBox="0 0 100 100""#, 1.0),
        (r#"width="100.1" height="100.1" viewBox="0 0 100.1 100.1""#, 1.0),
        (r#"width="200" height="200" viewBox="0 0 100 100""#, 2.0),
    ] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" {root}>
  <metadata><vc:settings xmlns:vc="urn:vectorcraft:editing"><vc:guide orientation="vertical" position="12"/></vc:settings></metadata>
  <g transform="translate(20 0)"><rect width="10" height="10"/></g>
</svg>"#
        );
        let d = import(&svg).unwrap();
        let guides: Vec<_> = d.ruler_guides().iter().map(|g| (g.vertical, (g.pos * 1000.0).round() / 1000.0)).collect();
        assert_eq!(guides, vec![(true, 12.0 * scale)], "{root}");
    }
}

/// Guides and a shape at the same root coordinates share the viewport mapping, regardless
/// of alignment, stretching, root transforms, a malformed attribute, or a rejected view box.
#[test]
fn settings_guides_follow_the_root_viewport_mapping() {
    for root_transform in [
        "",
        r#"transform="matrix(1 0 0 1 0 0)""#,
        r#"transform="translate(20 10)""#,
        r#"transform="translate(20 10) scale(2 3)""#,
        r#"transform="invalid""#,
        r#"transform="translate(20 10)" background-color="red""#,
        r#"transform="translate(20 10)" background-color="invalid""#,
        r#"transform="translate(999 999)" style="transform: translate(20px, 10px) scale(2, 3); transform-origin: 10px 20px""#,
    ] {
        for view_box in ["", "0 0 0 100", "0 0 -100 100", "0 0 1e300 100", "invalid", "10.1 20.2 100.1 80.2"] {
            for aspect in
                ["none", "xMinYMin", "xMidYMin", "xMaxYMin", "xMinYMid", "xMidYMid", "xMaxYMid", "xMinYMax", "xMidYMax", "xMaxYMax", "invalid"]
            {
                for mode in ["meet", "slice"] {
                    let svg = format!(
                        r#"<svg xmlns="http://www.w3.org/2000/svg" width="240" height="160" viewBox="{view_box}" preserveAspectRatio="{aspect} {mode}" {root_transform}>
  <metadata><vc:settings xmlns:vc="urn:vectorcraft:editing">
    <vc:guide orientation="vertical" position="40"/>
    <vc:guide orientation="horizontal" position="50"/>
  </vc:settings></metadata>
  <s:namedview xmlns:s="http://sodipodi.sourceforge.net/DTD/sodipodi-0.dtd" xmlns:i="http://www.inkscape.org/namespaces/inkscape">
    <i:page x="40" y="50" width="10" height="10"/>
  </s:namedview>
  <g transform="translate(20 30)"><rect x="20" y="20" width="10" height="10"/></g>
</svg>"#
                    );
                    let d = import(&svg).unwrap();
                    let mut bounds = None;
                    d.walk(|n| {
                        if n.path_data().is_some() {
                            bounds = n.geometric_bounds();
                        }
                    });
                    let bounds = bounds.unwrap();
                    let page = d.artboards[0].rect;
                    assert!(
                        [page.x0 - bounds.x0, page.y0 - bounds.y0, page.x1 - bounds.x1, page.y1 - bounds.y1].iter().all(|d| d.abs() < 1e-4),
                        "{root_transform}, {view_box}, {aspect} {mode}: {page:?}, {bounds:?}"
                    );
                    let guides = d.ruler_guides();
                    assert_eq!(guides.len(), 2, "{view_box}, {aspect} {mode}");
                    for (guide, edge) in guides.iter().zip([bounds.x0, bounds.y0]) {
                        assert!((guide.pos - edge).abs() < 1e-4, "{view_box}, {aspect} {mode}: {guides:?}, {bounds:?}");
                    }
                }
            }
        }
    }
}

/// Root transforms still place settings in a document that contains only metadata.
#[test]
fn settings_without_art_follow_the_root_transform() {
    for (root, x, y) in [
        ("", 12.0, 15.0),
        (r#"transform="translate(20 10)""#, 32.0, 25.0),
        (r#"transform="scale(2 3)" style="transform-origin: 10px 20px""#, 14.0, 5.0),
        (r#"transform="translate(20 10)" display="none""#, 32.0, 25.0),
        (r#"transform="invalid""#, 12.0, 15.0),
        (r#"transform="translate(1e300 0)""#, 12.0, 15.0),
    ] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" {root}>
  <metadata><vc:settings xmlns:vc="urn:vectorcraft:editing">
    <vc:guide orientation="vertical" position="12"/>
    <vc:guide orientation="horizontal" position="15"/>
  </vc:settings></metadata>
</svg>"#
        );
        let d = import(&svg).unwrap();
        let guides = d.ruler_guides();
        assert_eq!(guides.len(), 2, "{root}");
        assert!((guides[0].pos - x).abs() < 1e-4 && (guides[1].pos - y).abs() < 1e-4, "{root}: {guides:?}");
    }
}

/// Root CSS is resolved as for artwork even when it removes the root wrapper or adds a background.
#[test]
fn root_selector_cascade_does_not_take_a_child_transform() {
    for rule in [
        "svg:first-child { transform: matrix(1 0 0 1 0 0) }",
        "svg:first-child { transform: translate(30px, 10px) }",
        "svg:first-child { background-color: red }",
        "svg:first-child { transform: matrix(1 0 0 1 0 0) !important }",
    ] {
        for view_box in ["", r#"viewBox="0 0 50 50""#] {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" {view_box} transform="translate(20 0)">
<style>{rule}</style>
<metadata><vc:settings xmlns:vc="urn:vectorcraft:editing"><vc:guide orientation="vertical" position="112"/></vc:settings></metadata>
<s:namedview xmlns:s="http://sodipodi.sourceforge.net/DTD/sodipodi-0.dtd" xmlns:i="http://www.inkscape.org/namespaces/inkscape"><i:page x="112" y="15" width="10" height="10"/></s:namedview>
<g transform="translate(100 0)"><rect x="12" y="15" width="10" height="10"/></g>
</svg>"#
            );
            let d = import(&svg).unwrap();
            let mut bounds = None;
            d.walk(|n| {
                if n.path_data().is_some() {
                    bounds = n.geometric_bounds();
                }
            });
            let bounds = bounds.unwrap();
            let page = d.artboards[0].rect;
            assert!(
                [page.x0 - bounds.x0, page.y0 - bounds.y0, page.x1 - bounds.x1, page.y1 - bounds.y1].iter().all(|d| d.abs() < 1e-4),
                "{rule}, {view_box}: {page:?}, {bounds:?}"
            );
            assert!((d.ruler_guides()[0].pos - bounds.x0).abs() < 1e-4, "{rule}, {view_box}");
        }
    }
}

/// Suppressing rendering must not change the origin used for metadata, including percentage
/// and font-relative origins in a scaled viewport. Pages and guides share that mapping.
#[test]
fn hidden_root_keeps_the_transform_origin() {
    for origin in ["10px 20px", "10% 20%", "1em 2em"] {
        for view_box in ["", r#"viewBox="0 0 50 50""#] {
            let svg = |display| {
                format!(
                    r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" {view_box} display="{display}" transform="scale(2 3)" style="font-size:10px; transform-origin:{origin}">
<metadata><vc:settings xmlns:vc="urn:vectorcraft:editing"><vc:guide orientation="vertical" position="12"/><vc:guide orientation="horizontal" position="15"/></vc:settings></metadata>
<s:namedview xmlns:s="http://sodipodi.sourceforge.net/DTD/sodipodi-0.dtd" xmlns:i="http://www.inkscape.org/namespaces/inkscape"><i:page x="12" y="15" width="10" height="10"/></s:namedview>
</svg>"#
                )
            };
            let shown = import(&svg("inline")).unwrap();
            let hidden = import(&svg("none")).unwrap();
            assert_eq!(shown.ruler_guides().iter().map(|g| g.vertical).collect::<Vec<_>>(), [true, false]);
            assert_eq!(hidden.ruler_guides(), shown.ruler_guides(), "{origin}, {view_box}");
            assert_eq!(hidden.artboards[0].rect, shown.artboards[0].rect, "{origin}, {view_box}");
        }
    }
}

/// Percentage origins use the initial viewport, before an omitted dimension is inferred
/// from artwork bounds. Settings and artwork must still share that coordinate mapping.
#[test]
fn root_percentage_origin_precedes_inferred_document_size() {
    for size in ["", r#"width="75%" height="60%""#, r#"width="100" height="100""#] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" {size} transform="scale(2)" style="transform-origin:10% 20%">
<metadata><vc:settings xmlns:vc="urn:vectorcraft:editing"><vc:guide orientation="vertical" position="40"/><vc:guide orientation="horizontal" position="50"/></vc:settings></metadata>
<rect x="40" y="50" width="10" height="10"/>
</svg>"#
        );
        let d = import(&svg).unwrap();
        let mut bounds = None;
        d.walk(|n| {
            if n.path_data().is_some() {
                bounds = n.geometric_bounds();
            }
        });
        let bounds = bounds.unwrap();
        let guides = d.ruler_guides();
        assert_eq!(guides.iter().map(|g| g.vertical).collect::<Vec<_>>(), [true, false]);
        for (guide, edge) in guides.iter().zip([bounds.x0, bounds.y0]) {
            assert!((guide.pos - edge).abs() < 1e-4, "{size}: {guide:?}, {bounds:?}");
        }
    }
}

/// Two root-space guides in a synthetic document with the requested root transform.
fn transformed_guides(transform: &str) -> (Document, Vec<String>) {
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" transform="{transform}">
  <metadata><vc:settings xmlns:vc="urn:vectorcraft:editing">
    <vc:guide orientation="vertical" position="12"/>
    <vc:guide orientation="horizontal" position="15"/>
  </vc:settings></metadata>
  <rect width="10" height="10"/>
</svg>"#
    );
    vectorcraft_svg::import_with_report(&svg).unwrap()
}

/// Axis swaps and reflections preserve a guide's line without a warning.
#[test]
fn settings_guides_follow_transformed_axes() {
    for (transform, expected) in [
        ("translate(20 30)", [(true, 32.0), (false, 45.0)]),
        ("translate(80 0) rotate(90)", [(false, 12.0), (true, 65.0)]),
        ("translate(80 70) scale(-1 -1)", [(true, 68.0), (false, 55.0)]),
    ] {
        let (d, warnings) = transformed_guides(transform);
        let guides = d.ruler_guides();
        assert_eq!(guides.len(), expected.len(), "{transform}: {guides:?}");
        for (g, (vertical, pos)) in guides.iter().zip(expected) {
            assert_eq!(g.vertical, vertical, "{transform}");
            assert!((g.pos - pos).abs() < 1e-4, "{transform}: {guides:?}");
        }
        assert!(warnings.is_empty(), "{transform}: {warnings:?}");
    }
}

/// Authored SVGs exercise both output axes: viewport scaling must scale the quarter-turn
/// rounding allowance too, without making a small real rotation axis-aligned.
#[test]
fn settings_guides_keep_quarter_turns_in_nonuniform_viewports() {
    for (width, height) in [(1000, 10), (10, 1000)] {
        for (angle, sign) in [(90, 1.0), (-90, -1.0), (270, -1.0)] {
            let svg = |angle: &str| {
                format!(
                    r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 100 100" preserveAspectRatio="none" transform="rotate({angle})">
  <metadata><vc:settings xmlns:vc="urn:vectorcraft:editing">
    <vc:guide orientation="vertical" position="12"/>
    <vc:guide orientation="horizontal" position="15"/>
  </vc:settings></metadata>
  <rect width="10" height="10"/>
</svg>"#
                )
            };
            let (doc, warnings) = vectorcraft_svg::import_with_report(&svg(&angle.to_string())).unwrap();
            let guides = doc.ruler_guides();
            assert_eq!(guides.len(), 2, "{width}x{height}, {angle}: {guides:?}, {warnings:?}");
            for (guide, (vertical, pos)) in
                guides.iter().zip([(false, sign * 12.0 * f64::from(height) / 100.0), (true, -sign * 15.0 * f64::from(width) / 100.0)])
            {
                assert_eq!(guide.vertical, vertical);
                assert!((guide.pos - pos).abs() < 1e-4, "{width}x{height}, {angle}: {guides:?}");
            }
            assert!(warnings.is_empty(), "{warnings:?}");
            let diagonal = (f64::from(angle) + 0.000001).to_string();
            let (doc, warnings) = vectorcraft_svg::import_with_report(&svg(&diagonal)).unwrap();
            assert!(doc.ruler_guides().is_empty(), "{width}x{height}, {diagonal}");
            assert!(warnings.iter().any(|w| w.contains("root transform")), "{warnings:?}");
        }
    }
}

/// A diagonal line cannot be a ruler guide. Warn once and keep any axis-aligned guides.
#[test]
fn settings_guides_report_unrepresentable_lines() {
    for (transform, retained) in [("matrix(1 0 1 1 0 0)", 1), ("rotate(0.000001)", 0), ("rotate(45)", 0)] {
        let (d, warnings) = transformed_guides(transform);
        let guides = d.ruler_guides();
        assert_eq!(guides.len(), retained, "{transform}: {guides:?}");
        if retained > 0 {
            assert!(!guides[0].vertical && (guides[0].pos - 15.0).abs() < 1e-4, "{guides:?}");
        }
        assert_eq!(warnings.len(), 1, "{transform}: {warnings:?}");
        assert!(warnings[0].contains("root transform"), "{warnings:?}");
    }
}

#[test]
fn written_beside_the_native_document_only_with_preserve_editing() {
    let d = doc();
    for opts in [ExportOptions::default(), ExportOptions { metadata: true, hidden_layers: true, ..ExportOptions::default() }] {
        let plain = export_full(&d, &opts, Some(b"native")).svg;
        assert!(!plain.contains("vectorcraft:settings") && !plain.contains("vectorcraft:document"), "{plain}");
    }
    let svg = export_full(&d, &on(), Some(b"native")).svg;
    assert!(svg.contains("vectorcraft:settings") && svg.contains("vectorcraft:document"), "{svg}");
    // Both sit in the one `<metadata>`, outside the markup the editing data's hash covers.
    let meta = svg.split_once("<metadata>").and_then(|(_, rest)| rest.split_once("</metadata>")).map(|(m, _)| m).unwrap_or_default();
    assert!(meta.contains("<vectorcraft:settings") && meta.contains("<vectorcraft:document"), "{svg}");
    assert!(vectorcraft_svg::editing(&svg).is_some_and(|e| e.intact), "the settings leave the editing data intact");
}

/// A `<vectorcraft:settings>` element outside `<metadata>` is not read.
#[test]
fn settings_outside_metadata_are_ignored() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" viewBox="0 0 100 100">
  <g><vc:settings xmlns:vc="urn:vectorcraft:editing" units="inches"><vc:guide orientation="vertical" position="12"/></vc:settings></g>
  <rect width="10" height="10"/>
</svg>"#;
    let d = import(svg).unwrap();
    assert_eq!((d.units, d.ruler_guides().len()), (Unit::Pixels, 0));
}

#[test]
fn nothing_to_keep_writes_nothing() {
    let mut d = Document::new(100.0, 100.0);
    d.units = Unit::Pixels;
    assert!(!export(&d, &on()).contains("vectorcraft:settings"));
    // Other units with no guides are kept alone.
    d.units = Unit::Inches;
    let svg = export(&d, &on());
    assert!(svg.contains("<vectorcraft:settings") && !svg.contains("vectorcraft:guide"), "{svg}");
    assert_eq!(import(&svg).unwrap().units, Unit::Inches);
}

#[test]
fn pixel_settings_are_omitted_only_when_the_root_reopens_in_pixels() {
    use vectorcraft_svg::SizeUnit;
    let mut d = Document::new(144.0, 72.0);
    d.units = Unit::Pixels;
    for units in [None, Some(SizeUnit::Px), Some(SizeUnit::Pt), Some(SizeUnit::Mm), Some(SizeUnit::Cm), Some(SizeUnit::In)] {
        for responsive in [false, true] {
            let svg = export(&d, &ExportOptions { units, responsive, ..on() });
            let needs_settings = !responsive && units.is_some_and(|u| u != SizeUnit::Px);
            assert_eq!(svg.contains("vectorcraft:settings"), needs_settings, "{units:?}, responsive={responsive}: {svg}");
            assert_eq!(import(&svg).unwrap().units, Unit::Pixels);
        }
    }
}

#[test]
fn damaged_settings_are_skipped() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" viewBox="0 0 100 100">
  <metadata>
    <vc:settings xmlns:vc="urn:vectorcraft:editing" units="parsecs">
      <vc:guide orientation="vertical" position="NaN"/>
      <vc:guide orientation="diagonal" position="5"/>
      <vc:guide orientation="horizontal" position="1e400"/>
      <vc:guide orientation="horizontal"/>
      <vc:guide orientation="vertical" position="12" layer="Nowhere" artboard="true"/>
    </vc:settings>
  </metadata>
  <rect width="10" height="10"/>
</svg>"#;
    let d = import(svg).unwrap();
    // Unknown units keep the root's (pixels); only the one readable guide comes in.
    assert_eq!(d.units, Unit::Pixels);
    let guides: Vec<_> = d.ruler_guides().iter().map(|g| (g.vertical, g.pos, g.artboard, g.layer)).collect();
    assert_eq!(guides, vec![(true, 12.0, Some(d.artboards[0].id), Some(d.layers[0].id))]);
}

/// A guide finds its layer in a file that gives the layer no name: with Minimal object ids, where a
/// hidden layer below that is not written changes the numbers of the others, and on an unnamed
/// sublayer, also an empty one.
#[test]
fn guides_find_layers_without_a_name_in_the_file() {
    use vectorcraft_doc::LayerColor;
    use vectorcraft_svg::ObjectIds;

    let mut d = Document::new(200.0, 100.0);
    let bottom = d.layers[0].id;
    std::sync::Arc::make_mut(&mut d.layers[0]).visible = false;
    let (middle, top) = (d.add_layer(Some("Layer 3")), d.add_layer(Some("Layer 2")));
    let sub = |d: &mut Document, name: &str| {
        let layer = Node::layer(d.alloc_id(), name, LayerColor::Preset(0));
        d.insert(Some(top), usize::MAX, layer).unwrap()
    };
    let (named, unnamed) = (sub(&mut d, "Sub"), sub(&mut d, ""));
    d.node_mut(unnamed).unwrap().name = None;
    for layer in [bottom, middle, top, named] {
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 20.0, 20.0)), Appearance::default_art());
        d.insert(Some(layer), usize::MAX, art).unwrap();
    }
    for (layer, pos) in [(middle, 30.0), (top, 40.0), (named, 50.0), (unnamed, 60.0), (bottom, 70.0)] {
        d.add_ruler_guide(&Guide { layer: Some(layer), ..Guide::new(true, pos) });
    }

    // The guide of the hidden layer goes to the default layer, the topmost one.
    for (object_ids, marks) in [(ObjectIds::Minimal, 4), (ObjectIds::LayerNames, 1)] {
        let svg = export(&d, &ExportOptions { object_ids, ..on() });
        assert_eq!(svg.matches("data-vc-guide-layer=").count(), marks, "{svg}");
        let back = import(&svg).unwrap();
        let [middle, top] = back.layers.as_slice() else { panic!("two layers: {svg}") };
        let subs: Vec<_> = top.children().unwrap().iter().filter(|n| n.is_layer()).map(|n| n.id).collect();
        let [named, unnamed] = subs[..] else { panic!("two sublayers: {svg}") };
        let guides: Vec<_> = back.ruler_guides().iter().map(|g| (g.pos.round(), g.layer)).collect();
        let want = [(30.0, middle.id), (40.0, top.id), (50.0, named), (60.0, unnamed), (70.0, top.id)];
        assert_eq!(guides, want.map(|(pos, layer)| (pos, Some(layer))), "{svg}");
    }
}

/// The guide of a layer whose name has a character that XML can't hold finds the layer.
#[test]
fn a_guide_finds_a_layer_whose_name_xml_cannot_hold() {
    let mut d = Document::new(100.0, 100.0);
    std::sync::Arc::make_mut(&mut d.layers[0]).name = Some("A\u{1}B".into());
    let bottom = d.layers[0].id;
    let top = d.add_layer(Some("Top"));
    for layer in [bottom, top] {
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 20.0, 20.0)), Appearance::default_art());
        d.insert(Some(layer), usize::MAX, art).unwrap();
    }
    d.add_ruler_guide(&Guide { layer: Some(bottom), ..Guide::new(true, 30.0) });
    let back = import(&export(&d, &on())).unwrap();
    assert_eq!(back.ruler_guides()[0].layer, Some(back.layers[0].id));
}

/// The guide of a layer in two filters whose regions both cut it goes to the top-level layer made of them.
#[test]
fn a_guide_finds_a_layer_that_filter_regions_clip() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><metadata><vc:settings xmlns:vc="urn:vectorcraft:editing">
        <vc:guide orientation="vertical" position="12" layer-mark="1"/>
    </vc:settings></metadata><defs><filter id="Blur" filterUnits="userSpaceOnUse" width="20" height="20"><feGaussianBlur stdDeviation="2"/></filter></defs>
    <g filter="url(#Blur)"><g filter="url(#Blur)"><g data-vc-layer="layer" data-vc-guide-layer="1"><rect x="10" width="20" height="20"/></g></g></g>
    <g id="Last"><rect x="40" width="10" height="10"/></g></svg>"##;
    let back = import(svg).unwrap();
    assert_eq!(back.layers.len(), 2);
    let guides: Vec<_> = back.ruler_guides().iter().map(|g| (g.pos, g.layer)).collect();
    assert_eq!(guides, [(12.0, Some(back.layers[0].id))]);
}

/// A group of an SVG image is no layer and takes no guide when a marked layer of the file has the same id.
#[test]
fn a_guide_stays_on_its_layer_beside_an_svg_image_with_the_same_id() {
    let image = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><g id="A"><rect width="5" height="5"/><rect x="10" width="5" height="5"/></g></svg>"#;
    let image = vectorcraft_svg::base64_encode(image.as_bytes());
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><metadata><vc:settings xmlns:vc="urn:vectorcraft:editing">
        <vc:guide orientation="vertical" position="12" layer-mark="1"/>
    </vc:settings></metadata><g id="A" data-vc-layer="layer" data-vc-guide-layer="1"><rect x="40" width="20" height="20"/></g>
    <g id="Last"><image href="data:image/svg+xml;base64,{image}" width="20" height="20"/></g></svg>"#
    );
    let back = import(&svg).unwrap();
    assert_eq!(back.layers.len(), 2);
    let guides: Vec<_> = back.ruler_guides().iter().map(|g| (g.pos, g.layer)).collect();
    assert_eq!(guides, [(12.0, Some(back.layers[0].id))]);
    let mut layers = 0;
    back.walk(|n| layers += usize::from(n.is_layer()));
    assert_eq!(layers, 2, "the group in the image is no layer");
}

/// A number that marks an element import makes no layer of (one without a layer's mark, or one in a
/// plain group), or no element, sends its guide to the default layer.
#[test]
fn a_guide_with_a_number_that_marks_no_layer_goes_to_the_default_layer() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><metadata><vc:settings xmlns:vc="urn:vectorcraft:editing">
        <vc:guide orientation="vertical" position="12" layer-mark="1"/><vc:guide orientation="vertical" position="14" layer-mark="9"/>
        <vc:guide orientation="vertical" position="16" layer-mark="2"/>
    </vc:settings></metadata><g id="Only"><g data-vc-guide-layer="1"><rect width="9" height="9"/><rect x="20" width="9" height="9"/></g>
        <g id="Group"><g data-vc-layer="sublayer" data-vc-guide-layer="2"><rect y="20" width="9" height="9"/><rect y="40" width="9" height="9"/></g>
            <rect y="60" width="9" height="9"/></g></g></svg>"#;
    let back = import(svg).unwrap();
    let guides: Vec<_> = back.ruler_guides().iter().map(|g| (g.pos, g.layer)).collect();
    let only = Some(back.layers[0].id);
    assert_eq!(guides, [(12.0, only), (14.0, only), (16.0, only)]);
}

#[test]
fn a_guide_mark_does_not_keep_an_empty_ordinary_group() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
        <metadata><vc:settings xmlns:vc="urn:vectorcraft:editing">
            <vc:guide orientation="vertical" position="12" layer-mark="1"/>
        </vc:settings></metadata>
        <g id="Only"><rect width="10" height="10"/><g data-vc-guide-layer="1"/></g>
    </svg>"#;
    let (doc, _) = vectorcraft_svg::import_within(svg, &Default::default(), 4).unwrap();
    assert_eq!(doc.layers[0].children().unwrap().len(), 2);
    assert_eq!(doc.ruler_guides()[0].layer, Some(doc.layers[0].id));
}

#[test]
fn named_hidden_locked_guides_keep_their_state_and_their_layer_among_namesakes() {
    let mut d = doc();
    std::sync::Arc::make_mut(&mut d.layers[0]).name = Some("Duplicate".into());
    let later = d.add_layer(Some("Duplicate"));
    let path = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(160.0, 60.0, 180.0, 90.0)), Appearance::default());
    d.insert(Some(later), usize::MAX, path).unwrap();
    d.add_ruler_guide(&Guide { layer: Some(later), name: Some("Trim & \"safe\"".into()), hidden: true, locked: true, ..Guide::new(true, 142.0) });
    let svg = export(&d, &on());
    let back = import(&svg).unwrap();
    let guides = back.ruler_guides();
    let guide = guides.iter().find(|g| g.name.as_deref() == Some("Trim & \"safe\"")).expect("named guide retained");
    // Rounded as in `units_and_guides_reopen_where_the_art_is`: the root's size is written at the export's precision.
    assert_eq!((guide.vertical, (guide.pos * 1000.0).round() / 1000.0, guide.hidden, guide.locked), (true, 42.0, true, true));
    assert_eq!(guide.layer, Some(back.layers[1].id), "the layer that held it, not the one of the same name below");
    assert_eq!(guides.len(), 4, "only the guide on the other artboard is omitted");
}

#[test]
fn settings_guides_share_the_import_node_budget() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
      <metadata><vc:settings xmlns:vc="urn:vectorcraft:editing">
        <vc:guide orientation="vertical" position="12"/>
      </vc:settings></metadata>
      <rect width="10" height="10"/>
    </svg>"#;
    let options = vectorcraft_svg::ImportOptions::default();
    assert!(matches!(vectorcraft_svg::import_within(svg, &options, 2), Err(vectorcraft_svg::SvgError::TooLarge(2))));
    let (doc, _) = vectorcraft_svg::import_within(svg, &options, 3).unwrap();
    assert_eq!(doc.ruler_guides().len(), 1);
}

#[test]
fn settings_guide_cap_reports_only_actual_truncation_and_keeps_the_node_budget() {
    for count in [9_999, 10_000, 10_001] {
        let mut svg = String::from(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><metadata><vc:settings xmlns:vc="urn:vectorcraft:editing">"#,
        );
        for i in 0..count {
            // Invalid entries must neither consume the valid-guide allowance nor trigger a warning.
            svg.push_str(r#"<vc:guide orientation="vertical" position="NaN"/><vc:guide orientation="horizontal" position="1e20"/>"#);
            svg.push_str(&format!(r#"<vc:guide orientation="vertical" position="{i}"/>"#));
        }
        svg.push_str(r#"<vc:guide orientation="diagonal" position="1"/></vc:settings></metadata></svg>"#);
        let (doc, warnings) = vectorcraft_svg::import_with_report(&svg).unwrap();
        let retained = count.min(10_000);
        let guides = doc.ruler_guides();
        assert_eq!(guides.len(), retained);
        assert_eq!(guides.first().unwrap().pos, 0.0);
        assert_eq!(guides.last().unwrap().pos, (retained - 1) as f64, "the first valid guides are retained in order");
        assert_eq!(doc.layers.len(), 1, "guides share the default layer");
        assert!(guides.iter().all(|g| g.layer == Some(doc.layers[0].id)));
        if count > retained {
            assert_eq!(warnings, ["Only the first 10000 valid ruler guides in the SVG settings were imported; additional guides were left out."]);
            let opts = vectorcraft_svg::ImportOptions::default();
            assert!(matches!(vectorcraft_svg::import_within(&svg, &opts, retained), Err(vectorcraft_svg::SvgError::TooLarge(n)) if n == retained));
            let (bounded, bounded_warnings) = vectorcraft_svg::import_within(&svg, &opts, retained + 1).unwrap();
            assert_eq!(bounded.ruler_guides().len(), retained);
            assert_eq!(bounded_warnings, warnings);
        } else {
            assert!(warnings.is_empty(), "no valid guides were discarded: {warnings:?}");
        }
    }
}

/// Singular roots retain lines on the surviving axis and report collapsed lines, including CSS origins.
#[test]
fn collapsed_root_guides_are_reported() {
    for transform in ["scale(0 1)", "scale(1 0)", "scale(0)", "matrix(1 1 1 1 0 0)"] {
        for style in ["", "transform-origin:10px 20px", "transform-origin:10% 20%", "font-size:10px;transform-origin:1em 2em"] {
            for (viewport, scale) in [("", 1.0), (r#"viewBox="0 0 50 50""#, 2.0)] {
                for css in [false, true] {
                    let root = if css {
                        format!(r#"transform="translate(99 99)" style="transform:{transform};{style}""#)
                    } else {
                        format!(r#"transform="{transform}" style="{style}""#)
                    };
                    let svg = format!(
                        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" {viewport} {root}>
<metadata><vc:settings xmlns:vc="urn:vectorcraft:editing"><vc:guide orientation="vertical" position="12"/><vc:guide orientation="horizontal" position="15"/></vc:settings></metadata></svg>"#
                    );
                    let (doc, warnings) = vectorcraft_svg::import_with_report(&svg).unwrap();
                    let guides = doc.ruler_guides();
                    let retained = usize::from(transform == "scale(0 1)" || transform == "scale(1 0)");
                    assert_eq!(guides.len(), retained, "{root}: {guides:?}");
                    if retained > 0 {
                        let vertical = transform == "scale(0 1)";
                        let pos = if style.is_empty() {
                            0.0
                        } else if vertical {
                            10.0
                        } else {
                            20.0
                        };
                        assert_eq!(guides[0].vertical, vertical);
                        let mapped_pos = pos * if style.contains('%') { 1.0 } else { scale };
                        assert!((guides[0].pos - mapped_pos).abs() < 1e-4, "{root}: {guides:?}");
                    }
                    assert!(warnings.iter().any(|w| w.contains("root transform")), "{root}: {warnings:?}");
                }
            }
        }
    }
}

/// Metadata follows the same first-important / last-normal transform as artwork.
#[test]
fn root_guide_transform_important_precedence() {
    for declarations in [
        "transform:translate(20 10)!important;transform:scale(0 1)!important",
        "transform:translate(20 10)!important;transform:scale(0 1)",
        "transform:scale(0 1);transform:translate(20 10)!important",
        "transform:scale(0 1);transform:translate(20 10)",
    ] {
        for stylesheet in [false, true] {
            let svg = |declarations| {
                let (style, sheet) = if stylesheet {
                    (String::new(), format!("<style>svg {{ {declarations} }}</style>"))
                } else {
                    (format!(r#"style="{declarations}""#), String::new())
                };
                format!(
                    r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" {style}>{sheet}
<metadata><vc:settings xmlns:vc="urn:vectorcraft:editing"><vc:guide orientation="vertical" position="12"/><vc:guide orientation="horizontal" position="15"/></vc:settings></metadata>
<rect x="12" y="15" width="5" height="5"/></svg>"#
                )
            };
            let expected = import(&svg("transform:translate(20 10)")).unwrap();
            let (actual, warnings) = vectorcraft_svg::import_with_report(&svg(declarations)).unwrap();
            assert_eq!(expected.ruler_guides().len(), 2);
            assert_eq!(actual.ruler_guides(), expected.ruler_guides(), "{declarations}, stylesheet={stylesheet}");
            assert!(!warnings.iter().any(|w| w.contains("root transform")), "{warnings:?}");
        }
    }
}

/// Origin probes replace every existing transform, including important declarations.
#[test]
fn collapsed_root_important_transform_keeps_origin() {
    for transform in ["scale(0 1)", "scale(1 0)"] {
        for origin in ["10px 20px", "10% 20%", "1em 2em"] {
            for viewport in ["", r#"viewBox="0 0 50 50""#] {
                for stylesheet in [false, true] {
                    let svg = |important| {
                        let declarations =
                            format!("transform:{transform}{important};transform:translate(99 99);font-size:10px;transform-origin:{origin}");
                        let (style, sheet) = if stylesheet {
                            (String::new(), format!("<style>svg {{ {declarations} }}</style>"))
                        } else {
                            (format!(r#"style="{declarations}""#), String::new())
                        };
                        format!(
                            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" {viewport} {style}>{sheet}
<metadata><vc:settings xmlns:vc="urn:vectorcraft:editing"><vc:guide orientation="vertical" position="12"/><vc:guide orientation="horizontal" position="15"/></vc:settings></metadata></svg>"#
                        )
                    };
                    let expected_svg = svg("").replace("transform:translate(99 99);", "");
                    let (expected, expected_warnings) = vectorcraft_svg::import_with_report(&expected_svg).unwrap();
                    let (actual, warnings) = vectorcraft_svg::import_with_report(&svg("!important")).unwrap();
                    assert_eq!(expected.ruler_guides().len(), 1);
                    assert_eq!(actual.ruler_guides(), expected.ruler_guides(), "{transform}, {origin}, {viewport}, stylesheet={stylesheet}");
                    assert_eq!(warnings, expected_warnings);
                }
            }
        }
    }
}

/// Foreign metadata cannot shadow SVG metadata, even when it appears first.
#[test]
fn foreign_metadata_does_not_shadow_settings() {
    for (namespace, real) in ["", r#"xmlns="http://www.w3.org/2000/svg""#].into_iter().flat_map(|namespace| {
        ["", r#"<metadata><vc:settings units="millimeters"><vc:guide orientation="horizontal" position="15"/></vc:settings></metadata>"#]
            .map(|real| (namespace, real))
    }) {
        let svg = format!(
            r#"<svg {namespace} xmlns:vc="urn:vectorcraft:editing" xmlns:app="urn:example" width="100" height="100">
<app:metadata><vc:settings units="inches"><vc:guide orientation="vertical" position="12"/></vc:settings></app:metadata>{real}</svg>"#
        );
        let doc = import(&svg).unwrap();
        assert_eq!(doc.units, if real.is_empty() { Unit::Pixels } else { Unit::Millimeters });
        let guides = doc.ruler_guides();
        assert_eq!(guides.len(), usize::from(!real.is_empty()));
        if !real.is_empty() {
            assert!(!guides[0].vertical && (guides[0].pos - 15.0).abs() < 1e-4);
        }
    }
}

/// Namespace-less SVGs restore settings in the same coordinate space as their artwork.
#[test]
fn settings_without_svg_namespace_follow_artwork() {
    for namespace in ["", r#"xmlns="http://www.w3.org/2000/svg""#] {
        for metadata in ["metadata", "s:metadata"] {
            let svg = format!(
                r#"<svg {namespace} xmlns:s="http://www.w3.org/2000/svg" xmlns:vc="urn:vectorcraft:editing" width="200" height="200" viewBox="0 0 100 100">
<{metadata}><vc:settings units="millimeters"><vc:guide orientation="vertical" position="12"/><vc:guide orientation="horizontal" position="15"/></vc:settings></{metadata}>
<rect x="12" y="15" width="10" height="10"/></svg>"#
            );
            let doc = import(&svg).unwrap();
            assert_eq!(doc.units, Unit::Millimeters, "{namespace}, {metadata}");
            let guides = doc.ruler_guides();
            assert_eq!(guides.iter().map(|g| g.vertical).collect::<Vec<_>>(), [true, false]);
            let mut bounds = None;
            doc.walk(|node| {
                if node.path_data().is_some() {
                    bounds = node.geometric_bounds();
                }
            });
            let bounds = bounds.unwrap();
            for (guide, edge) in guides.iter().zip([bounds.x0, bounds.y0]) {
                assert!((guide.pos - edge).abs() < 1e-4, "{namespace}, {metadata}: {guides:?}, {bounds:?}");
            }
        }
    }
}

/// Direction diagnostics must not depend on whether an omitted line comes before or after truncation.
#[test]
fn guide_direction_warning_survives_truncation() {
    for count in [9_999, 10_000, 10_001] {
        for diagonal in [false, true] {
            let guides = r#"<vc:guide orientation="vertical" position="12"/>"#.repeat(count);
            let tail = if diagonal { r#"<vc:guide orientation="horizontal" position="15"/>"# } else { "" };
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" transform="matrix(1 1 0 1 0 0)"><metadata><vc:settings xmlns:vc="urn:vectorcraft:editing">{guides}{tail}</vc:settings></metadata></svg>"#
            );
            let (doc, warnings) = vectorcraft_svg::import_with_report(&svg).unwrap();
            assert_eq!(doc.ruler_guides().len(), count.min(10_000));
            assert_eq!(warnings.iter().any(|w| w.contains("root transform")), diagonal, "{warnings:?}");
            assert_eq!(warnings.iter().any(|w| w.contains("additional guides")), count > 10_000, "{warnings:?}");
        }
    }
}

/// The probe must use the same decoded, rewritten CSS as artwork, including XML-sensitive font names.
#[test]
fn root_probe_shares_artwork_css_and_escapes_attributes() {
    for style in [
        "transform:translate(20px,10px)",
        "trans&#102;orm:translate(20px,10px)",
        "transform:translate(50%,10px)",
        "transform:invalid",
        "font:12px &quot;A&amp;B&lt;C&quot;;transform:translate(20px,10px)",
    ] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" style="{style}">
<metadata><vc:settings xmlns:vc="urn:vectorcraft:editing"><vc:guide orientation="vertical" position="12"/><vc:guide orientation="horizontal" position="15"/></vc:settings></metadata><rect x="12" y="15" width="10" height="10"/></svg>"#
        );
        let doc = import(&svg).unwrap();
        let mut bounds = None;
        doc.walk(|n| {
            if n.path_data().is_some() {
                bounds = n.geometric_bounds();
            }
        });
        let bounds = bounds.unwrap();
        let guides = doc.ruler_guides();
        assert_eq!(guides.iter().map(|g| g.vertical).collect::<Vec<_>>(), [true, false]);
        for (guide, edge) in guides.iter().zip([bounds.x0, bounds.y0]) {
            assert!((guide.pos - edge).abs() < 1e-4, "{style}: {guides:?}, {bounds:?}");
        }
    }
}

/// Quoted font names remain XML data in both inline and stylesheet geometry declarations.
#[test]
fn root_probe_escapes_font_names() {
    for sheet in [false, true] {
        let style = "font:12px &quot;A&amp;B&lt;C&quot;;transform:translate(20px,10px)";
        let (attrs, rules) = if sheet {
            (String::new(), format!("<style>svg:first-child {{{style}}}</style>"))
        } else {
            (format!(r#"style="{style}""#), String::new())
        };
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" {attrs}>{rules}
<metadata><vc:settings xmlns:vc="urn:vectorcraft:editing"><vc:guide orientation="vertical" position="12"/><vc:guide orientation="horizontal" position="15"/></vc:settings></metadata><rect x="12" y="15" width="10" height="10"/></svg>"#
        );
        let doc = import(&svg).unwrap();
        let guides = doc.ruler_guides();
        assert_eq!(guides.iter().map(|g| g.vertical).collect::<Vec<_>>(), [true, false]);
        assert!((guides[0].pos - 32.0).abs() < 1e-4 && (guides[1].pos - 25.0).abs() < 1e-4, "{guides:?}");
    }
}

/// The warnings that `gone` beyond an infinite canvas was removed.
fn removed(gone: BeyondCanvas) -> Vec<String> {
    BeyondCanvas { canvas: vectorcraft_doc::CanvasKind::Infinite, ..gone }.notes()
}

/// Collapsed page rectangles must leave the default usable viewport intact, and so must pages that no
/// canvas holds, which give a warning.
#[test]
fn collapsed_pages_keep_the_default_artboard() {
    let outside = 2.0 * vectorcraft_doc::MAX_COORD_INFINITE;
    let outside_x = format!("translate({outside} 0)");
    let outside_y = format!("translate(0 -{outside})");
    let past_standard = format!("translate({} 0)", 2.0 * vectorcraft_doc::MAX_COORD);
    for (transform, valid, far) in [
        ("scale(0 1)", false, 0),
        ("scale(1 0)", false, 0),
        ("scale(0)", false, 0),
        (outside_x.as_str(), false, 1),
        (outside_y.as_str(), false, 1),
        ("translate(1e20 0)", false, 1),
        ("translate(0 -1e20)", false, 1),
        (past_standard.as_str(), true, 0),
        ("scale(2 3)", true, 0),
    ] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:i="http://www.inkscape.org/namespaces/inkscape" width="100" height="100" transform="{transform}"><i:page width="10" height="10"/></svg>"#
        );
        let (doc, warnings) = vectorcraft_svg::import_with_report(&svg).unwrap();
        assert_eq!(doc.artboards.len(), 1);
        let rect = doc.artboards[0].rect;
        assert!(rect.width() > 0.0 && rect.height() > 0.0, "{transform}: {rect:?}");
        assert_eq!(rect.width() < 100.0, valid, "{transform}: {rect:?}");
        let notes: Vec<String> = warnings.into_iter().filter(|warning| BeyondCanvas::is_removal(warning)).collect();
        assert_eq!(notes, removed(BeyondCanvas { artboards: far, ..BeyondCanvas::default() }), "{transform}");
    }
}

/// Validate in document coordinates, after both root transforms and physical sizing. A guide past the limit of an
/// infinite canvas gives a warning.
#[test]
fn saved_guides_stay_in_the_editable_canvas() {
    let limit = vectorcraft_doc::MAX_COORD_INFINITE;
    let twice = 2.0 * limit;
    for (transform, expected) in [("", 3), ("translate(100 100)", 2), ("scale(2)", 1), ("scale(0.5)", 4)] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" transform="{transform}"><metadata><vc:settings xmlns:vc="urn:vectorcraft:editing">
<vc:guide orientation="vertical" position="12"/>
<vc:guide orientation="horizontal" position="-{limit}"/>
<vc:guide orientation="vertical" position="{limit}"/>
<vc:guide orientation="vertical" position="{twice}"/>
<vc:guide orientation="horizontal" position="1e20"/>
<vc:guide orientation="vertical" position="-1e20"/>
<vc:guide orientation="vertical" position="NaN"/>
</vc:settings></metadata></svg>"#
        );
        let (doc, warnings) = vectorcraft_svg::import_with_report(&svg).unwrap();
        let guides = doc.ruler_guides();
        assert_eq!(guides.len(), expected, "{transform}: {guides:?}");
        // Six of the guides have a number as their position.
        assert_eq!(warnings, removed(BeyondCanvas { guides: 6 - expected, ..BeyondCanvas::default() }), "{transform}");
        assert!(guides.iter().all(|g| g.pos.is_finite() && g.pos.abs() <= limit), "{guides:?}");
    }
}

/// A plain-art import keeps a guide-only nested layer as its saved guide's destination.
#[test]
fn saved_guide_restores_its_empty_sublayer() {
    let mut doc = Document::new(100.0, 100.0);
    let parent = doc.layers[0].id;
    let child = doc.alloc_id();
    doc.insert(Some(parent), usize::MAX, Node::layer(child, "Guide destination", vectorcraft_doc::LayerColor::Preset(0))).unwrap();
    doc.add_ruler_guide(&Guide { layer: Some(child), ..Guide::new(true, 12.0) });
    let back = import(&export(&doc, &on())).unwrap();
    let guides = back.ruler_guides();
    assert_eq!(guides.len(), 1);
    let layer = back.node(guides[0].layer.unwrap()).unwrap();
    assert_eq!(layer.name.as_deref(), Some("Guide destination"));
    assert_ne!(layer.id, back.layers[0].id);
}

/// Geometry probes use the same physical-length conversion as the requested import sizing.
#[test]
fn root_probe_uses_the_active_import_sizing() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200" style="transform:scale(2);transform-origin:1in 1in">
<metadata><vc:settings xmlns:vc="urn:vectorcraft:editing"><vc:guide orientation="vertical" position="120"/><vc:guide orientation="horizontal" position="120"/></vc:settings></metadata><rect x="120" y="120" width="10" height="10"/></svg>"#;
    for sizing in [vectorcraft_svg::ImportSizing::Legacy, vectorcraft_svg::ImportSizing::Standard] {
        let (doc, _, _) = vectorcraft_svg::import_finding_with_sizing(svg, &Default::default(), &Default::default(), sizing).unwrap();
        let mut bounds = None;
        doc.walk(|n| {
            if n.path_data().is_some() {
                bounds = n.geometric_bounds();
            }
        });
        let bounds = bounds.unwrap();
        let guides = doc.ruler_guides();
        assert_eq!(guides.len(), 2);
        for (guide, edge) in guides.iter().zip([bounds.x0, bounds.y0]) {
            assert!((guide.pos - edge).abs() < 1e-4, "{sizing:?}: {guides:?}, {bounds:?}");
        }
    }
}

/// Empty groups have no destination role unless marked and named by a retained guide.
#[test]
fn discarded_guides_do_not_keep_empty_sublayers() {
    for (marker, position, retained) in [("data-vc-layer=\"sublayer\"", "12", true), ("", "12", false), ("data-vc-layer=\"sublayer\"", "1e20", false)]
    {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><metadata><vc:settings xmlns:vc="urn:vectorcraft:editing"><vc:guide orientation="vertical" position="{position}" layer="Destination"/></vc:settings></metadata><g id="Parent"><rect width="10" height="10"/><g id="Destination" {marker}/><g id="Unused" data-vc-layer="sublayer"/></g></svg>"#
        );
        let doc = import(&svg).unwrap();
        let mut destination = None;
        doc.walk(|n| {
            if n.name.as_deref() == Some("Destination") {
                destination = Some(n.id);
            }
            assert_ne!(n.name.as_deref(), Some("Unused"));
        });
        assert_eq!(destination.is_some(), retained);
        if retained {
            assert_eq!(doc.ruler_guides()[0].layer, destination);
            assert!(matches!(vectorcraft_svg::import_within(&svg, &Default::default(), 4), Err(vectorcraft_svg::SvgError::TooLarge(4))));
        }
    }
}

/// Only the first matching layer needs to survive when empty. Painted duplicates remain art.
#[test]
fn saved_guides_retain_only_the_first_empty_destination() {
    for (parent_name, painted, expected_layers, budget) in [("Parent", false, 1, 5), ("Destination", false, 0, 4), ("Parent", true, 2, 7)] {
        let art = if painted { r#"<rect id="SecondArt" x="20" width="10" height="10"/>"# } else { "" };
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><metadata><vc:settings xmlns:vc="urn:vectorcraft:editing"><vc:guide orientation="vertical" position="12" layer="Destination"/></vc:settings></metadata><g id="Parent" data-name="{parent_name}"><rect width="10" height="10"/><g id="First" data-name="Destination" data-vc-layer="sublayer"/><g id="Second" data-name="Destination" data-vc-layer="sublayer">{art}</g></g></svg>"#
        );
        let (doc, _) = vectorcraft_svg::import_within(&svg, &Default::default(), budget).unwrap();
        let guides = doc.ruler_guides();
        assert_eq!(guides.len(), 1);
        let parent = &doc.layers[0];
        let sublayers: Vec<_> = parent.children().unwrap().iter().filter(|n| n.is_layer()).collect();
        assert_eq!(sublayers.len(), expected_layers);
        let destination = sublayers.first().map_or(parent.id, |n| n.id);
        assert_eq!(guides[0].layer, Some(destination));
        let mut paths = 0;
        doc.walk(|n| paths += usize::from(n.path_data().is_some()));
        assert_eq!(paths, 1 + usize::from(painted));
        assert!(matches!(vectorcraft_svg::import_within(&svg, &Default::default(), budget - 1), Err(vectorcraft_svg::SvgError::TooLarge(_))));
    }
}

/// A name lost during depth normalization must not hide a later surviving destination.
#[test]
fn saved_guides_prefer_a_destination_that_survives_depth_normalization() {
    for (depth, painted) in [(0, false), (vectorcraft_doc::MAX_DEPTH + 2, false), (vectorcraft_doc::MAX_DEPTH - 2, true)] {
        let mut nested = String::new();
        for i in 0..depth {
            nested.push_str(&format!(r#"<g id="Deep{i}" data-vc-layer="sublayer">"#));
        }
        nested.push_str(r#"<g id="First" data-name="Destination" data-vc-layer="sublayer">"#);
        if painted {
            nested.push_str(r#"<rect x="20" width="10" height="10"/>"#);
        }
        nested.push_str("</g>");
        nested.push_str(&"</g>".repeat(depth));
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><metadata><vc:settings xmlns:vc="urn:vectorcraft:editing"><vc:guide orientation="vertical" position="12" layer="Destination"/></vc:settings></metadata><g id="Parent"><rect width="10" height="10"/>{nested}<g id="Second" data-name="Destination" data-vc-layer="sublayer"/></g></svg>"#
        );
        let wanted = ["First", "Second"].map(str::to_string).into_iter().collect();
        let (doc, _, found) = vectorcraft_svg::import_finding(&svg, &Default::default(), &wanted).unwrap();
        let guides = doc.ruler_guides();
        assert_eq!(guides.len(), 1);
        let (kept, omitted) = if depth == 0 { ("First", "Second") } else { ("Second", "First") };
        assert!(found.contains_key(kept), "{found:?}");
        assert_eq!(guides[0].layer, found.get(kept).copied());
        assert!(!found.contains_key(omitted), "{found:?}");
        let mut paths = 0;
        doc.walk(|n| paths += usize::from(n.path_data().is_some()));
        assert_eq!(paths, 1 + usize::from(painted), "depth normalization preserves painted art");
        let budget = if painted { depth + 7 } else { 5 };
        assert!(vectorcraft_svg::import_within(&svg, &Default::default(), budget).is_ok(), "discarded empty branches use no node budget");
        assert!(matches!(vectorcraft_svg::import_within(&svg, &Default::default(), budget - 1), Err(vectorcraft_svg::SvgError::TooLarge(_))));
    }
}

/// Retaining a guide destination must not bypass the document's nesting limit.
#[test]
fn saved_guide_destination_obeys_depth_validation() {
    for count in [vectorcraft_doc::MAX_DEPTH - 3, vectorcraft_doc::MAX_DEPTH - 2, vectorcraft_doc::MAX_DEPTH - 1, vectorcraft_doc::MAX_DEPTH + 4] {
        for painted in [false, true] {
            let mut svg = String::from(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><metadata><vc:settings xmlns:vc="urn:vectorcraft:editing"><vc:guide orientation="vertical" position="12" layer="Destination" name="Boundary guide" hidden="true" locked="true"/></vc:settings></metadata><g id="Parent">"#,
            );
            for i in 0..count {
                svg.push_str(&format!(r#"<g id="Layer{i}" data-vc-layer="sublayer">"#));
            }
            svg.push_str(r#"<g id="Destination" data-vc-layer="sublayer">"#);
            if painted {
                svg.push_str(r#"<rect id="Painted" width="10" height="10"/>"#);
            }
            svg.push_str(&"</g>".repeat(count + 2));
            svg.push_str("</svg>");
            let wanted = ["Destination", "Layer0", "Painted", "Missing"].map(str::to_string).into_iter().collect();
            let (doc, warnings, found) = vectorcraft_svg::import_finding(&svg, &Default::default(), &wanted).unwrap();
            assert!(!found.is_empty(), "the retained outer layer remains discoverable");
            assert!(found.values().all(|id| doc.node(*id).is_some()), "count={count}, painted={painted}: {found:?}");
            assert!(!found.contains_key("Missing"));
            assert_eq!(found.contains_key("Painted"), painted);
            let mut destination_survives = false;
            doc.walk(|n| destination_survives |= n.name.as_deref() == Some("Destination"));
            assert_eq!(found.contains_key("Destination"), destination_survives);
            assert!(!doc.too_deep(None), "count={count}, painted={painted}");
            let guides = doc.ruler_guides();
            assert_eq!(guides.len(), 1);
            let guide = &guides[0];
            assert_eq!(guide.name.as_deref(), Some("Boundary guide"));
            assert!(guide.hidden && guide.locked && guide.vertical);
            assert!((guide.pos - 12.0).abs() < 1e-6);
            let layer = doc.node(guide.layer.unwrap()).unwrap();
            assert!(layer.is_layer());
            if count + 3 <= vectorcraft_doc::MAX_DEPTH {
                assert!(warnings.is_empty(), "{warnings:?}");
                assert_eq!(layer.name.as_deref(), Some("Destination"));
            } else {
                assert!(!warnings.is_empty(), "excessive nesting is reported");
            }
            let mut paths = 0;
            doc.walk(|n| paths += usize::from(n.path_data().is_some()));
            assert_eq!(paths, usize::from(painted), "depth limiting preserves artwork");
        }
    }
}

/// Reservation sees the same direct sublayer as conversion after unnamed wrappers fold.
#[test]
fn saved_guides_follow_folded_destination_wrappers() {
    for (open, close, first) in [
        (r#"<g opacity="0.5">"#, "</g>", true),
        // Synthetic empty ordinary siblings are discarded before wrapper folding.
        (r#"<g opacity="0.5"><g id="EmptyBefore"/>"#, "</g>", true),
        (r#"<g opacity="0.5">"#, r#"<g id="EmptyAfter"/></g>"#, true),
        (r#"<g opacity="0.5"><g id="EmptyBranch"><g id="EmptyNested"/></g>"#, "</g>", true),
        (r#"<g opacity="0.5"><g id="EmptyWithData" data-owner="empty"/>"#, "</g>", true),
        // Unrequested marked empty siblings disappear just like ordinary empty groups.
        (r#"<g opacity="0.5"><g id="UnusedBefore" data-vc-layer="sublayer"/>"#, "</g>", true),
        (r#"<g opacity="0.5">"#, r#"<g id="UnusedAfter" data-vc-layer="sublayer"/></g>"#, true),
        (r#"<g opacity="0.5"><g id="UnusedBranch" data-vc-layer="sublayer"><g id="UnusedNested" data-vc-layer="sublayer"/></g>"#, "</g>", true),
        (r#"<g transform="translate(2 3)"><g style="mix-blend-mode:multiply">"#, "</g></g>", true),
        // The translucent group limits what the one inside blends with, so it stays.
        (r#"<g opacity="0.5"><g transform="translate(2 3)"><g style="mix-blend-mode:multiply">"#, "</g></g></g>", false),
        (r#"<g id="Named" opacity="0.5">"#, "</g>", false),
        (r#"<g opacity="0.5" data-owner="wrapper">"#, "</g>", false),
        (r#"<g opacity="0.5" onclick="void(0)">"#, "</g>", false),
        (r#"<g opacity="0.5"><rect x="30" width="5" height="5"/>"#, "</g>", false),
        (r#"<g style="mix-blend-mode:screen"><g style="mix-blend-mode:multiply">"#, "</g></g>", false),
        (r#"<g clip-path="url(#Clip)">"#, "</g>", false),
        (r#"<g mask="url(#Mask)">"#, "</g>", true),
        // A path that paints nothing imports as nothing.
        (r#"<g mask="url(#Mask)"><rect width="50" height="50" fill="none"/>"#, "</g>", true),
        // The default object-bounds filter rejects an empty group before reservation.
        (r#"<g filter="url(#Blur)">"#, "</g>", false),
        // A user-space region keeps the empty child, so conversion can fold its wrapper.
        (r#"<g filter="url(#UserBlur)">"#, "</g>", true),
        (r#"<g filter="url(#Blur)"><g style="mix-blend-mode:multiply">"#, "</g></g>", false),
    ] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs><clipPath id="Clip"><rect width="50" height="50"/></clipPath><mask id="Mask"><rect width="50" height="50" fill="white"/></mask><filter id="Blur"><feGaussianBlur stdDeviation="2"/></filter><filter id="UserBlur" filterUnits="userSpaceOnUse" x="0" y="0" width="100" height="100"><feGaussianBlur stdDeviation="2"/></filter></defs><metadata><vc:settings xmlns:vc="urn:vectorcraft:editing"><vc:guide orientation="vertical" position="12" layer="Destination"/></vc:settings></metadata><g id="Parent"><rect width="10" height="10"/>{open}<g id="First" data-name="Destination" data-vc-layer="sublayer"/>{close}<g id="Second" data-name="Destination" data-vc-layer="sublayer"/></g></svg>"#
        );
        let wanted = ["First", "Second"].map(str::to_string).into_iter().collect();
        let (doc, _, found) = vectorcraft_svg::import_finding(&svg, &Default::default(), &wanted).unwrap();
        let guides = doc.ruler_guides();
        assert_eq!(guides.len(), 1, "{open}");
        let chosen = if first { "First" } else { "Second" };
        let destination = doc.node(guides[0].layer.unwrap()).unwrap();
        assert_eq!(found.get(chosen), Some(&destination.id), "{open}: {found:?}");
        assert!(destination.is_layer());
        assert_eq!(destination.name.as_deref(), Some("Destination"));
        if first {
            assert!(!found.contains_key("Second"), "the later empty namesake is discarded");
            // The art of the mask is an object too.
            let budget = if open.contains("mask=") { 6 } else { 5 };
            assert_eq!(destination.extras().mask.is_some(), budget == 6, "{open}");
            assert!(vectorcraft_svg::import_within(&svg, &Default::default(), budget).is_ok(), "folded wrappers do not use the guide's budget");
            assert!(matches!(vectorcraft_svg::import_within(&svg, &Default::default(), budget - 1), Err(vectorcraft_svg::SvgError::TooLarge(_))));
        }
    }
}

#[test]
fn saved_guides_skip_a_translucent_sublayer_inside_its_filter_wrapper() {
    for (opacity, chosen) in [("1", "First"), ("0.5", "Second")] {
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
            <defs><filter id="Blur" filterUnits="userSpaceOnUse" x="0" y="0" width="100" height="100"><feGaussianBlur stdDeviation="2"/></filter></defs>
            <metadata><vc:settings xmlns:vc="urn:vectorcraft:editing"><vc:guide orientation="vertical" position="12" layer="Destination"/></vc:settings></metadata>
            <g id="Parent"><g filter="url(#Blur)"><g id="First" data-name="Destination" data-vc-layer="sublayer" opacity="{opacity}">
            <rect x="25" y="25" width="20" height="20"/></g></g>
            <g id="Second" data-name="Destination" data-vc-layer="sublayer"/></g></svg>"##
        );
        let wanted = ["First", "Second"].map(str::to_string).into_iter().collect();
        let (doc, _, found) = vectorcraft_svg::import_finding(&svg, &Default::default(), &wanted).unwrap();
        let guides = doc.ruler_guides();
        let [guide] = guides.as_slice() else { panic!("one guide for opacity {opacity}") };
        let destination = doc.node(guide.layer.unwrap()).unwrap();
        assert!(destination.is_layer());
        assert_eq!(found.get(chosen), Some(&destination.id), "opacity {opacity}: {found:?}");
    }
}

#[test]
fn saved_guides_skip_an_empty_translucent_sublayer_only_when_its_filter_imports() {
    for (filter, wrapper_opacity, layer_opacity, chosen) in
        [("Blur", "1", "0.5", "Second"), ("Blur", "0.5", "1", "Second"), ("Blur", "1", "1", "First"), ("Styled", "0.5", "1", "First")]
    {
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
            <style>.red{{flood-color:#f00}}</style>
            <defs>
              <filter id="Blur" filterUnits="userSpaceOnUse" x="0" y="0" width="100" height="100"><feGaussianBlur stdDeviation="2"/></filter>
              <filter id="Styled" filterUnits="userSpaceOnUse" x="0" y="0" width="100" height="100">
                <feFlood class="red"/><feComposite in2="SourceGraphic" operator="in"/>
              </filter>
            </defs>
            <metadata><vc:settings xmlns:vc="urn:vectorcraft:editing"><vc:guide orientation="vertical" position="12" layer="Destination"/></vc:settings></metadata>
            <g id="Parent"><rect width="10" height="10"/>
              <g filter="url(#{filter})"><g opacity="{wrapper_opacity}">
                <g id="First" data-name="Destination" data-vc-layer="sublayer" opacity="{layer_opacity}"/>
              </g></g>
              <g id="Second" data-name="Destination" data-vc-layer="sublayer"/>
            </g></svg>"##
        );
        let wanted = ["First", "Second"].map(str::to_string).into_iter().collect();
        let (doc, _, found) = vectorcraft_svg::import_finding(&svg, &Default::default(), &wanted).unwrap();
        let guides = doc.ruler_guides();
        let [guide] = guides.as_slice() else { panic!("expected one guide") };
        let destination = doc.node(guide.layer.unwrap()).unwrap();
        assert!(destination.is_layer());
        assert_eq!(found.get(chosen), Some(&destination.id), "{filter}, {wrapper_opacity}, {layer_opacity}: {found:?}");
        assert_eq!(found.len(), 1, "only the chosen empty sublayer is retained: {found:?}");
    }
}

/// A hidden layer alone in a hidden unnamed group stays in that group, so the guide of that name goes to the
/// next layer that has it, also when that one is empty.
#[test]
fn saved_guides_skip_a_hidden_layer_in_a_hidden_group() {
    let (hidden, translucent) = (r#"<g display="none">"#, r#"<g opacity="0.5" display="none">"#);
    for (open, close, own, first) in [
        (hidden.to_string(), "</g>", "", true),
        (hidden.to_string(), "</g>", r#"display="none""#, false),
        (r#"<g opacity="0.5">"#.to_string(), "</g>", r#"display="none""#, true),
        // The inner group folds into the layer, which it hides.
        (format!("{hidden}{translucent}"), "</g></g>", "", false),
        (format!(r#"{hidden}<g opacity="0.5">"#), "</g></g>", r#"display="none""#, false),
    ] {
        for art in ["", r#"<rect width="20" height="20"/>"#] {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><metadata><vc:settings xmlns:vc="urn:vectorcraft:editing"><vc:guide orientation="vertical" position="12" layer="Destination"/></vc:settings></metadata><g id="Parent"><rect width="10" height="10"/>{open}<g id="First" data-name="Destination" data-vc-layer="sublayer" {own}>{art}</g>{close}<g id="Second" data-name="Destination" data-vc-layer="sublayer"/></g></svg>"#
            );
            let wanted = ["First", "Second"].map(str::to_string).into_iter().collect();
            let (doc, _, found) = vectorcraft_svg::import_finding(&svg, &Default::default(), &wanted).unwrap();
            let guides = doc.ruler_guides();
            assert_eq!(guides.len(), 1, "{open} {own} {art}");
            let destination = doc.node(guides[0].layer.unwrap()).unwrap();
            assert!(destination.is_layer());
            let chosen = if first { "First" } else { "Second" };
            assert_eq!(found.get(chosen), Some(&destination.id), "{open} {own} {art}: {found:?}");
            assert_eq!(destination.visible, !first, "{open} {own} {art}");
            assert_eq!(found.contains_key("Second"), !first, "{open} {own} {art}");
        }
    }
}

/// A filter-region wrapper hides a marked group from layer promotion and guide attachment.
#[test]
fn saved_guides_skip_destinations_hidden_by_filter_regions() {
    for (open, close) in [("", ""), (r#"<g transform="translate(3 4) scale(2)">"#, "</g>")] {
        for (region, clipped) in [("0 0 10 10", true), ("0 0 20 20", true), ("-50 -50 200 200", false)] {
            let values: Vec<_> = region.split_whitespace().collect();
            for on_wrapper in [false, true] {
                let filter = r#"filter="url(#Blur)""#;
                let wrapper = if on_wrapper { format!("<g {filter}>") } else { String::new() };
                let end_wrapper = if on_wrapper { "</g>" } else { "" };
                let own_filter = if on_wrapper { "" } else { filter };
                let svg = format!(
                    r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs><filter id="Blur" filterUnits="userSpaceOnUse" x="{}" y="{}" width="{}" height="{}"><feGaussianBlur stdDeviation="2"/></filter></defs><metadata><vc:settings xmlns:vc="urn:vectorcraft:editing"><vc:guide orientation="vertical" position="12" layer="Destination"/></vc:settings></metadata><g id="Parent">{open}{wrapper}<g id="First" data-name="Destination" data-vc-layer="sublayer" {own_filter}><rect width="20" height="20"/></g>{end_wrapper}{close}<g id="Second" data-name="Destination" data-vc-layer="sublayer"/></g></svg>"#,
                    values[0], values[1], values[2], values[3]
                );
                let wanted = ["First", "Second"].map(str::to_string).into_iter().collect();
                let (doc, _, found) = vectorcraft_svg::import_finding(&svg, &Default::default(), &wanted).unwrap();
                let guides = doc.ruler_guides();
                assert_eq!(guides.len(), 1);
                let destination = doc.node(guides[0].layer.unwrap()).unwrap();
                let chosen = if clipped { "Second" } else { "First" };
                assert_eq!(found.get(chosen), Some(&destination.id), "{open}, {region}, wrapper={on_wrapper}");
                assert!(destination.is_layer());
                assert_eq!(doc.node(found["First"]).unwrap().is_layer(), !clipped);
                assert_eq!(found.contains_key("Second"), clipped);
                let budget = if clipped { 8 } else { 5 };
                assert!(vectorcraft_svg::import_within(&svg, &Default::default(), budget).is_ok());
                assert!(matches!(vectorcraft_svg::import_within(&svg, &Default::default(), budget - 1), Err(vectorcraft_svg::SvgError::TooLarge(_))));
            }
        }
    }
}

/// Discarded ordinary children do not change whether an empty layer survives the depth cap.
#[test]
fn saved_guides_ignore_discarded_children_at_depth_limit() {
    let depth = vectorcraft_doc::MAX_DEPTH - 2;
    for empty in ["", r#"<g id="Empty"><g id="NestedEmpty"/></g>"#, r#"<g id="Unused" data-vc-layer="sublayer"/>"#] {
        let mut nested = String::new();
        for i in 0..depth {
            nested.push_str(&format!(r#"<g id="Deep{i}" data-vc-layer="sublayer">"#));
        }
        nested.push_str(&format!(r#"<g id="First" data-name="Destination" data-vc-layer="sublayer">{empty}</g>"#));
        nested.push_str(&"</g>".repeat(depth));
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><metadata><vc:settings xmlns:vc="urn:vectorcraft:editing"><vc:guide orientation="vertical" position="12" layer="Destination"/></vc:settings></metadata><g id="Parent"><rect width="10" height="10"/>{nested}<g id="Second" data-name="Destination" data-vc-layer="sublayer"/></g></svg>"#
        );
        let doc = vectorcraft_svg::import(&svg).unwrap();
        let guides = doc.ruler_guides();
        assert_eq!(guides.len(), 1);
        let destination = doc.node(guides[0].layer.unwrap()).unwrap();
        assert_eq!(destination.name.as_deref(), Some(format!("Deep{}", depth - 1).as_str()), "{empty}");
        let mut later = false;
        doc.walk(|n| later |= n.name.as_deref() == Some("Destination"));
        assert!(!later, "the first destination is flattened after guide attachment; the later empty match is discarded");
        assert!(!doc.too_deep(None));
    }
}

/// Folded wrappers do not add document depth when selecting a surviving destination.
#[test]
fn saved_guides_count_layer_depth_after_wrapper_folding() {
    let depth = vectorcraft_doc::MAX_DEPTH - 4;
    let mut svg = String::from(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><metadata><vc:settings xmlns:vc="urn:vectorcraft:editing"><vc:guide orientation="vertical" position="12" layer="Destination"/></vc:settings></metadata><g id="Parent"><rect width="10" height="10"/>"#,
    );
    for i in 0..depth {
        svg.push_str(&format!(r#"<g id="Nested{i}" data-vc-layer="sublayer">"#));
    }
    svg.push_str(
        r#"<g opacity="0.5"><g opacity="0.5"><g opacity="0.5"><g id="First" data-name="Destination" data-vc-layer="sublayer"/></g></g></g>"#,
    );
    svg.push_str(&"</g>".repeat(depth));
    svg.push_str(r#"<g id="Second" data-name="Destination" data-vc-layer="sublayer"/></g></svg>"#);
    let wanted = ["First", "Second"].map(str::to_string).into_iter().collect();
    let (doc, warnings, found) = vectorcraft_svg::import_finding(&svg, &Default::default(), &wanted).unwrap();
    let guides = doc.ruler_guides();
    assert_eq!(guides.len(), 1);
    assert_eq!(found.get("First"), guides[0].layer.as_ref());
    assert!(found.contains_key("First"));
    assert!(!found.contains_key("Second"));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(!doc.too_deep(None));
}
