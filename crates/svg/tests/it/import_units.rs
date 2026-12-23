//! SVG units: physical lengths keep their printed size. Legacy maps pixels and user units to
//! points 1:1 for nonphysical roots; Standard uses 0.75 points per pixel. Ruler units follow the file.

use craft_geom::Rect;
use vectorcraft_doc::{Document, Node, NodeKind, Unit};
use vectorcraft_svg::{ExportOptions, ImportOptions, ImportSizing, SizeUnit, export, import, import_finding_with_sizing};

fn art(d: &Document) -> Vec<&Node> {
    let mut v = Vec::new();
    d.walk(|n| {
        if !n.is_layer() {
            v.push(n)
        }
    });
    v
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.01
}

fn close_rect(a: Rect, b: Rect) -> bool {
    close(a.x0, b.x0) && close(a.y0, b.y0) && close(a.x1, b.x1) && close(a.y1, b.y1)
}

fn text_sizes(d: &Document) -> Vec<f64> {
    art(d)
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Text(t) => Some(t.runs.iter().map(|r| r.style.size).collect::<Vec<_>>()),
            _ => None,
        })
        .flatten()
        .collect()
}

#[test]
fn a4_in_millimetres_opens_at_its_printed_size() {
    let d = import(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="210mm" height="297mm" viewBox="0 0 210 297">
        <rect x="10" y="20" width="100" height="50"/></svg>"#,
    )
    .unwrap();
    let mm = 72.0 / 25.4;
    assert!(close_rect(d.artboards[0].rect, Rect::new(0.0, 0.0, 595.28, 841.89)), "{:?}", d.artboards[0].rect);
    assert_eq!(d.units, Unit::Millimeters);
    let b = art(&d)[0].geometric_bounds().unwrap();
    assert!(close_rect(b, Rect::new(10.0 * mm, 20.0 * mm, 110.0 * mm, 70.0 * mm)), "{b:?}");
}

#[test]
fn physical_units_without_a_view_box() {
    let d = import(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="8.5in" height="11in">
        <rect width="1in" height="2cm" stroke="black" stroke-width="1mm"/></svg>"#,
    )
    .unwrap();
    assert!(close_rect(d.artboards[0].rect, Rect::new(0.0, 0.0, 612.0, 792.0)));
    assert_eq!(d.units, Unit::Inches);
    let n = art(&d)[0];
    assert!(close_rect(n.geometric_bounds().unwrap(), Rect::new(0.0, 0.0, 72.0, 72.0 / 2.54 * 2.0)));
    assert!(close(n.appearance.stroke_width(), 72.0 / 25.4));
    for (w, unit) in [("100pt", Unit::Points), ("10pc", Unit::Picas), ("10cm", Unit::Centimeters)] {
        let d = import(&format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="10"/>"#)).unwrap();
        assert_eq!(d.units, unit, "{w}");
    }
}

#[test]
fn unitless_and_pixels_map_one_to_one() {
    for w in ["100", "100px"] {
        let d = import(&format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="50"><rect width="100" height="50"/></svg>"#)).unwrap();
        assert_eq!(d.artboards[0].rect, Rect::new(0.0, 0.0, 100.0, 50.0), "{w}");
        assert_eq!(d.units, Unit::Pixels, "{w}");
        assert!(close_rect(art(&d)[0].geometric_bounds().unwrap(), Rect::new(0.0, 0.0, 100.0, 50.0)));
    }
    // No size at all: the viewBox gives it, in user units.
    let d = import(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 30 40"/>"#).unwrap();
    assert_eq!(d.artboards[0].rect, Rect::new(0.0, 0.0, 30.0, 40.0));
    assert_eq!(d.units, Unit::Pixels);
}

#[test]
fn font_size_units_are_honoured() {
    let d = import(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="400">
        <text x="0" y="20" font-size="12pt">a</text>
        <text x="0" y="40" font-size="16px">b</text>
        <text x="0" y="60" font-size="0.5in">c</text>
        <g font-size="10"><text x="0" y="80" font-size="2em">d</text><text x="0" y="100" font-size="150%">e</text></g>
        <text x="0" y="120">f<tspan font-size="larger">g</tspan></text>
        <text x="0" y="140" font-size="x-large">h</text>
        </svg>"#,
    )
    .unwrap();
    let sizes = text_sizes(&d);
    let want = [12.0, 16.0, 36.0, 20.0, 15.0, 12.0, 14.4, 18.0];
    assert_eq!(sizes.len(), want.len(), "{sizes:?}");
    for (s, w) in sizes.iter().zip(want) {
        assert!(close(*s, w), "{sizes:?}");
    }
}

#[test]
fn text_lengths_in_physical_units() {
    let d = import(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="10in" height="10in">
        <text x="1in" y="2in" font-size="20" letter-spacing="0.1em" stroke="red" stroke-width="1pt">Hi</text></svg>"#,
    )
    .unwrap();
    let NodeKind::Text(t) = &art(&d)[0].kind else { panic!() };
    let o = t.xf.translation();
    assert!(close(o.x, 72.0) && close(o.y, 144.0), "{o:?}");
    let st = t.first_style();
    assert!(close(st.tracking, 100.0), "{}", st.tracking);
    // User units of a physical root are CSS pixels (0.75 pt): that scale moves into the type.
    assert!(close(t.xf.as_coeffs()[0], 1.0), "{:?}", t.xf);
    assert!(close(st.stroke_width, 1.0), "{}", st.stroke_width);
    assert!(close(st.size, 15.0), "{}", st.size);
}

#[test]
fn absolute_lengths_in_a_pixel_document_keep_their_size() {
    let d = import(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="400">
        <rect width="1in" height="10mm" stroke="black" stroke-width="2pt"/></svg>"#,
    )
    .unwrap();
    let n = art(&d)[0];
    assert!(close_rect(n.geometric_bounds().unwrap(), Rect::new(0.0, 0.0, 72.0, 720.0 / 25.4)), "{:?}", n.geometric_bounds());
    assert!(close(n.appearance.stroke_width(), 2.0));
}

fn standard(svg: &str) -> Document {
    import_finding_with_sizing(svg, &ImportOptions::default(), &Default::default(), ImportSizing::Standard).unwrap().0
}

#[test]
fn standard_sizing_aligns_mixed_widths_and_keeps_legacy_import_available() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100" viewBox="0 0 200 100">
        <rect x="10" y="5" width="96" height="10" stroke="black" stroke-width="2px"/>
        <rect x="10" y="20" width="1in" height="10" stroke="black" stroke-width="2pt"/>
        <rect x="10" y="35" width="72pt" height="10"/>
        <rect x="10" y="50" width="25.4mm" height="10"/>
        <text x="10" y="80" font-size="12pt">Points</text>
        <text x="10" y="95" font-size="16px">Pixels</text>
        </svg>"#;
    let legacy = import(svg).unwrap();
    assert!(close_rect(legacy.artboards[0].rect, Rect::new(0.0, 0.0, 200.0, 100.0)));
    let old = art(&legacy);
    for (node, width) in old.iter().zip([96.0, 72.0, 72.0, 72.0]) {
        let bounds = node.geometric_bounds().unwrap();
        assert!(close(bounds.width(), width), "{bounds:?}");
    }
    assert!(close(text_sizes(&legacy)[1], 16.0));

    let doc = standard(svg);
    assert!(close_rect(doc.artboards[0].rect, Rect::new(0.0, 0.0, 150.0, 75.0)));
    let nodes = art(&doc);
    for (node, top) in nodes.iter().zip([3.75, 15.0, 26.25, 37.5]) {
        let bounds = node.geometric_bounds().unwrap();
        assert!(close_rect(bounds, Rect::new(7.5, top, 79.5, top + 7.5)), "{bounds:?}");
    }
    assert!(close(nodes[0].appearance.stroke_width(), 1.5));
    assert!(close(nodes[1].appearance.stroke_width(), 2.0));
    let sizes = text_sizes(&doc);
    assert_eq!(sizes.len(), 2);
    assert!(sizes.iter().all(|&size| close(size, 12.0)), "{sizes:?}");
}

#[test]
fn standard_sizing_scales_a_responsive_viewport_once_and_keeps_physical_roots() {
    let responsive = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="10 20 96 48">
        <rect x="10" y="20" width="96" height="48"/></svg>"#;
    let doc = standard(responsive);
    let expected = Rect::new(0.0, 0.0, 72.0, 36.0);
    assert!(close_rect(doc.artboards[0].rect, expected));
    assert!(close_rect(art(&doc)[0].geometric_bounds().unwrap(), expected));

    let physical = r#"<svg xmlns="http://www.w3.org/2000/svg" width="2in" height="1in">
        <rect x="0.25in" y="0.25in" width="48" height="36pt"/></svg>"#;
    for doc in [import(physical).unwrap(), standard(physical)] {
        assert!(close_rect(doc.artboards[0].rect, Rect::new(0.0, 0.0, 144.0, 72.0)));
        assert!(close_rect(art(&doc)[0].geometric_bounds().unwrap(), Rect::new(18.0, 18.0, 54.0, 54.0)));
    }
}

/// A document opened from an SVG sized in points exports its size in points again, so a browser
/// does not show it at 75 % (#11605). A document in points that no file sized writes bare numbers.
#[test]
fn a_point_sized_svg_exports_in_points_again() {
    let src =
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="216pt" height="172.8pt" viewBox="0 0 216 172.8"><rect width="10" height="10"/></svg>"#;
    let d = import(src).unwrap();
    assert_eq!((d.units, d.svg_size_in_points), (Unit::Points, true));
    let out = export(&d, &ExportOptions::default());
    assert!(out.contains(r#"width="216pt" height="172.8pt""#), "{out}");
    let again = import(&out).unwrap();
    assert_eq!(again.units, Unit::Points);
    assert!(close_rect(again.artboards[0].rect, d.artboards[0].rect), "{:?}", again.artboards[0].rect);
    // An explicit unit still wins over the file's.
    let px = export(&d, &ExportOptions { units: Some(SizeUnit::Px), ..ExportOptions::default() });
    assert!(px.contains(r#"width="216" height="172.8""#), "{px}");
    // Switched to Pixels it writes bare numbers.
    let mut pixels = d.clone();
    pixels.units = Unit::Pixels;
    let out = export(&pixels, &ExportOptions::default());
    assert!(out.contains(r#"width="216" height="172.8""#), "{out}");
    // Switched to Inches it writes inches, not points.
    let mut inches = d.clone();
    inches.units = Unit::Inches;
    let out = export(&inches, &ExportOptions::default());
    assert!(out.contains(r#"width="3in" height="2.4in""#), "{out}");

    // The root width decides: a point height alone does not, a point width with a bare height does.
    let d = import(r#"<svg xmlns="http://www.w3.org/2000/svg" width="216" height="100pt"/>"#).unwrap();
    assert!(!d.svg_size_in_points);
    assert!(!export(&d, &ExportOptions::default()).contains(r#"pt""#));
    let d = import(r#"<svg xmlns="http://www.w3.org/2000/svg" width="216pt" height="100"/>"#).unwrap();
    assert!(d.svg_size_in_points);
    let out = export(&d, &ExportOptions::default());
    assert!(out.contains(r#"width="216pt""#) && out.contains(r#"pt" viewBox"#), "{out}");

    let mut fresh = Document::new(216.0, 172.8);
    fresh.units = Unit::Points;
    let out = export(&fresh, &ExportOptions::default());
    assert!(out.contains(r#"width="216" height="172.8""#), "{out}");
    for w in ["216", "216px"] {
        let d = import(&format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="100"/>"#)).unwrap();
        assert!(!d.svg_size_in_points, "{w}");
        assert!(export(&d, &ExportOptions::default()).contains(r#"width="216" height="100""#), "{w}");
    }
    // A millimeter SVG switched to Points was not sized in points: bare numbers.
    let mut mm = import(r#"<svg xmlns="http://www.w3.org/2000/svg" width="50mm" height="30mm"/>"#).unwrap();
    assert!(!mm.svg_size_in_points);
    mm.units = Unit::Points;
    let out = export(&mm, &ExportOptions::default());
    assert!(!out.contains(r#"pt""#) && !out.contains(r#"mm""#), "{out}");
}

#[test]
fn a_tiny_side_keeps_its_ratio_in_the_root_and_the_viewbox() {
    for (unit, suffix) in [(Unit::Points, "pt"), (Unit::Millimeters, "mm")] {
        let src = r#"<svg xmlns="http://www.w3.org/2000/svg" width="216pt" height="100pt"/>"#;
        let mut d = import(src).unwrap();
        d.units = unit;
        d.artboards[0].rect = Rect::new(0.0, 0.0, 0.0006, 2.0);
        let out = export(&d, &ExportOptions::default());
        let attr = |name: &str| -> String {
            let at = out.find(&format!(" {name}=\"")).unwrap_or_else(|| panic!("{name} in {out}")) + name.len() + 3;
            out[at..at + out[at..].find('"').unwrap()].to_string()
        };
        let num = |s: &str| s.trim_end_matches(suffix).parse::<f64>().unwrap();
        let view: Vec<f64> = attr("viewBox").split(' ').map(|v| v.parse().unwrap()).collect();
        let root = num(&attr("width")) / num(&attr("height"));
        let viewbox = view[2] / view[3];
        assert!((root / viewbox - 1.0).abs() < 0.01, "{unit:?}: root {root}, viewBox {viewbox} in {out}");
    }
}

#[test]
fn export_physical_units_writes_unit_suffixes() {
    // Millimeters (#864 / G11: avoid 75% scale in external tools like LightBurn, LaserGRBL, Inkscape)
    let mut d = Document::new(50.0 * 72.0 / 25.4, 30.0 * 72.0 / 25.4);
    d.units = Unit::Millimeters;
    let s = export(&d, &ExportOptions::default());
    assert!(s.contains("width=\"50mm\" height=\"30mm\""), "{s}");
    assert!(s.contains("viewBox=\"0 0 141.732 85.039\""), "{s}");

    // Inches
    let mut d = Document::new(8.5 * 72.0, 11.0 * 72.0);
    d.units = Unit::Inches;
    let s = export(&d, &ExportOptions::default());
    assert!(s.contains("width=\"8.5in\" height=\"11in\""), "{s}");
    assert!(s.contains("viewBox=\"0 0 612 792\""), "{s}");

    // Centimeters
    let mut d = Document::new(5.0 * 72.0 / 2.54, 3.0 * 72.0 / 2.54);
    d.units = Unit::Centimeters;
    let s = export(&d, &ExportOptions::default());
    assert!(s.contains("width=\"5cm\" height=\"3cm\""), "{s}");

    // Picas
    let mut d = Document::new(10.0 * 12.0, 20.0 * 12.0);
    d.units = Unit::Picas;
    let s = export(&d, &ExportOptions::default());
    assert!(s.contains("width=\"10pc\" height=\"20pc\""), "{s}");

    // Points and pixels remain unitless
    let mut d = Document::new(100.0, 200.0);
    d.units = Unit::Points;
    let s = export(&d, &ExportOptions::default());
    assert!(s.contains("width=\"100\" height=\"200\""), "{s}");

    d.units = Unit::Pixels;
    let s = export(&d, &ExportOptions::default());
    assert!(s.contains("width=\"100\" height=\"200\""), "{s}");

    // Responsive export omits width and height even with physical units
    d.units = Unit::Millimeters;
    let s = export(&d, &ExportOptions { responsive: true, ..Default::default() });
    assert!(!s.contains("width="), "{s}");
    assert!(!s.contains("height="), "{s}");

    // Non-zero small dimensions do not round to zero
    let mut d = Document::new(0.001 * 72.0 / 25.4, 0.002 * 72.0 / 25.4);
    d.units = Unit::Millimeters;
    let s = export(&d, &ExportOptions::default());
    assert!(s.contains("width=\"0.001mm\" height=\"0.002mm\""), "{s}");

    // Extreme small dimension below 8 decimal places preserves non-zero width and viewBox
    let mut d = Document::new(1e-9 * 72.0 / 25.4, 1e-9 * 72.0 / 25.4);
    d.units = Unit::Millimeters;
    let s = export(&d, &ExportOptions::default());
    assert!(!s.contains("width=\"0mm\""), "{s}");
    assert!(!s.contains("viewBox=\"0 0 0 0\""), "{s}");

    // Re-importing preserved physical units
    let back = import(&s).unwrap();
    assert_eq!(back.units, Unit::Millimeters);

    // A small positive size in pixels keeps a nonzero width and height, with the document unit
    // and with Pixels chosen in the SVG options
    for (w, h) in [(0.0004, 0.0002), (1e-17, 2e-17), (5.1e-17, 1e-17), (5.1e-15, 4.9e-15)] {
        let mut d = Document::new(w, h);
        d.units = Unit::Pixels;
        for opts in [ExportOptions::default(), ExportOptions { units: Some(SizeUnit::Px), ..Default::default() }] {
            let s = export(&d, &opts);
            let num = |name: &str| -> f64 { root_attr(&s, name).and_then(|v| v.parse().ok()).unwrap_or_else(|| panic!("{name}: {s}")) };
            let view: Vec<f64> = root_attr(&s, "viewBox").unwrap_or_default().split(' ').filter_map(|v| v.parse().ok()).collect();
            for (got, want) in [(num("width"), w), (num("height"), h), (view[2], w), (view[3], h)] {
                assert!((got - want).abs() <= want * 1e-3, "{got} for {want}: {s}");
            }
        }
    }
}

/// The value of attribute `name` on `svg`'s root element.
fn root_attr<'a>(svg: &'a str, name: &str) -> Option<&'a str> {
    let start = svg.find("<svg")?;
    let tag = svg[start..].split('>').next()?;
    tag.split(&format!(" {name}=\"")).nth(1)?.split('"').next()
}

/// The `width` of `svg`'s root as a length in points, read by the SVG and CSS absolute units
/// (96 px per inch). `None` when it has no unit an SVG reader takes as physical.
fn root_width_in_points(svg: &str) -> Option<f64> {
    let start = svg.find("<svg")?;
    let w = svg[start..].split("width=\"").nth(1)?.split('"').next()?;
    let (points_per_unit, number) = [("mm", 72.0 / 25.4), ("cm", 72.0 / 2.54), ("in", 72.0), ("pc", 12.0), ("pt", 1.0)]
        .into_iter()
        .find_map(|(suffix, pt)| w.strip_suffix(suffix).map(|v| (pt, v)))?;
    number.parse::<f64>().ok().map(|v| v * points_per_unit)
}

#[test]
fn root_sizes_keep_their_written_digits_through_an_explicit_unit_export() {
    // 172.8 has no exact single-precision value: read at that precision it exports as 172.800007pt.
    let pt = ExportOptions { units: Some(SizeUnit::Pt), ..Default::default() };
    let d = import(r#"<svg xmlns="http://www.w3.org/2000/svg" width="345.6pt" height="172.8pt" viewBox="0 0 460.8 230.4"/>"#).unwrap();
    let s = export(&d, &pt);
    assert_eq!((root_attr(&s, "width"), root_attr(&s, "height")), (Some("345.6pt"), Some("172.8pt")), "{s}");
    // The other ways the root gives its size: millimeters, centimeters, bare numbers, the viewBox
    // alone, a percentage of it, and one side with the other from the viewBox's aspect ratio.
    let mm = ExportOptions { units: Some(SizeUnit::Mm), ..Default::default() };
    let cm = ExportOptions { units: Some(SizeUnit::Cm), ..Default::default() };
    let cases = [
        (r#"width="123.4mm" height="56.7mm""#, &mm, "123.4mm", "56.7mm"),
        (r#"width="12.34cm" height="5.67cm""#, &cm, "12.34cm", "5.67cm"),
        (r#"width="172.8" height="100.1""#, &pt, "172.8pt", "100.1pt"),
        (r#"viewBox="0 0 172.8 100.1""#, &pt, "172.8pt", "100.1pt"),
        (r#"width="50%" height="100%" viewBox="0 0 345.6 100.1""#, &pt, "172.8pt", "100.1pt"),
        (r#"width="172.8" viewBox="0 0 345.6 200.2""#, &pt, "172.8pt", "100.1pt"),
        (r#"height="100.1" viewBox="0 0 345.6 200.2""#, &pt, "172.8pt", "100.1pt"),
        (r#"width="oops" height="100.1" viewBox="0 0 345.6 200.2""#, &pt, "172.8pt", "100.1pt"),
        (r#"width="2.4in" height="14.4pc""#, &pt, "172.8pt", "172.8pt"),
    ];
    for (attrs, opts, w, h) in cases {
        let d = import(&format!(r#"<svg xmlns="http://www.w3.org/2000/svg" {attrs}/>"#)).unwrap();
        let s = export(&d, opts);
        assert_eq!((root_attr(&s, "width"), root_attr(&s, "height")), (Some(w), Some(h)), "{attrs}: {s}");
    }
    // A size in font-relative units still opens at the size usvg resolves (12 px per em).
    let d = import(r#"<svg xmlns="http://www.w3.org/2000/svg" width="10em" height="5em"/>"#).unwrap();
    assert_eq!(d.artboards[0].rect, Rect::new(0.0, 0.0, 120.0, 60.0));
    // The missing side follows the viewBox's aspect ratio.
    let d = import(r#"<svg xmlns="http://www.w3.org/2000/svg" width="10em" viewBox="0 0 100 50"/>"#).unwrap();
    assert_eq!(d.artboards[0].rect, Rect::new(0.0, 0.0, 120.0, 60.0));
    // Each side is read on its own: the other keeps its written digits.
    let d = import(r#"<svg xmlns="http://www.w3.org/2000/svg" width="10em" height="100.1"/>"#).unwrap();
    assert_eq!(d.artboards[0].rect, Rect::new(0.0, 0.0, 120.0, 100.1));
    // A percentage side without a viewBox leaves both sides sized from the art.
    let d = import(r#"<svg xmlns="http://www.w3.org/2000/svg" width="100.00001" height="100%"><rect width="100" height="100"/></svg>"#).unwrap();
    assert_eq!(d.artboards[0].rect, Rect::new(0.0, 0.0, 100.0, 100.0));
    // A missing or malformed side without a viewBox also sizes both sides from the art.
    for attrs in [r#"width="100.00001""#, r#"height="100.00001""#, r#"width="100.00001" height="oops""#] {
        let d = import(&format!(r#"<svg xmlns="http://www.w3.org/2000/svg" {attrs}><rect width="100" height="100"/></svg>"#)).unwrap();
        assert_eq!(d.artboards[0].rect, Rect::new(0.0, 0.0, 100.0, 100.0), "{attrs}");
    }
    // A viewBox whose width vanishes next to its origin also leaves the size to the art.
    let d = import(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="1e20 0 100.00001 100.00001"><rect width="100" height="100"/></svg>"#).unwrap();
    assert_eq!(d.artboards[0].rect, Rect::new(0.0, 0.0, 100.0, 100.0));
    // So does a viewBox whose origin overflows single precision.
    let d =
        import(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="1e100 0 100.00001 100.00001"><rect width="100" height="100"/></svg>"#).unwrap();
    assert_eq!(d.artboards[0].rect, Rect::new(0.0, 0.0, 100.0, 100.0));
}

#[test]
fn root_viewbox_validation_preserves_art_derived_sizes() {
    // Valid rectangles keep their written precision. Rejected or malformed viewBoxes leave
    // both dimensions sized from the art, even when one attribute is close to that size.
    let cases = [
        ("0 0 100.00001 100.00001", 100.00001, 100.00001),
        ("0 0 3.4028234663852886e38 100.00001", 100.0, 100.0),
        ("0 0 100.00001 3.4028234663852886e38", 100.0, 100.0),
        ("-1.7014117331926443e38 0 3.4028234663852886e38 100.00001", 100.0, 100.0),
        ("0 -1.7014117331926443e38 100.00001 3.4028234663852886e38", 100.0, 100.0),
        ("0 0 0 100.00001", 100.0, 100.0),
        ("0 0 100.00001 -1", 100.0, 100.0),
        ("invalid", 100.0, 100.0),
    ];
    for (view_box, width, height) in cases {
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{view_box}"><rect width="100" height="100"/></svg>"#);
        let d = import(&svg).unwrap();
        assert_eq!(d.artboards[0].rect, Rect::new(0.0, 0.0, width, height), "{view_box}");
    }
}

#[test]
fn every_physical_document_unit_exports_its_printed_size() {
    // 100 inches by 50: feet, yards, meters, Q and Ha have no SVG unit of their own.
    for unit in [Unit::Feet, Unit::FeetInches, Unit::Yards, Unit::Meters, Unit::Q, Unit::Ha, Unit::Inches, Unit::Millimeters] {
        let mut d = Document::new(7200.0, 3600.0);
        d.units = unit;
        let s = export(&d, &ExportOptions::default());
        let width = root_width_in_points(&s).unwrap_or_else(|| panic!("{unit:?}: no physical width in {s}"));
        assert!((width - 7200.0).abs() < 0.01, "{unit:?}: {width} pt in {s}");
        let back = import(&s).unwrap();
        assert!(close_rect(back.artboards[0].rect, d.artboards[0].rect), "{unit:?}: {:?}", back.artboards[0].rect);
    }
}

/// Explicit Document uses the same native dimensions as omission, including pixel rulers.
#[test]
fn explicit_document_export_units_follow_native_units() {
    for unit in [Unit::Pixels, Unit::Points, Unit::Millimeters, Unit::Picas] {
        let mut doc = Document::new(72.0, 36.0);
        doc.units = unit;
        let opts: ExportOptions = serde_json::from_value(serde_json::json!({"units": "document"})).unwrap();
        let svg = export(&doc, &opts);
        assert_eq!(svg, export(&doc, &ExportOptions::default()));
        let back = import(&svg).unwrap();
        assert!(close_rect(back.artboards[0].rect, doc.artboards[0].rect), "{unit:?}: {svg}");
        let opts: ExportOptions = serde_json::from_value(serde_json::json!({"units": "document", "responsive": true})).unwrap();
        let svg = export(&doc, &opts);
        let root = svg.split_once("<svg ").unwrap().1.split_once('>').unwrap().0;
        assert!(!root.contains("width=") && !root.contains("height="), "{root}");
    }
    for invalid in [serde_json::Value::Null, serde_json::json!(false), serde_json::json!("invalid")] {
        assert!(serde_json::from_value::<ExportOptions>(serde_json::json!({"units": invalid})).is_err());
    }
}
