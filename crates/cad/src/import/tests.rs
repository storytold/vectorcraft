//! DXF import: a fixture per entity, bulge and spline accuracy, blocks as symbols, layers,
//! colours, lineweights, layouts, the options, damaged and binary files, and drawings the export
//! wrote read back.

use std::sync::Arc;

use craft_geom::{Affine, FillRule, Point, Rect, shapes};
use kurbo::{ParamCurve, Shape};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, Justify, LineCap, Node, NodeKind, TextObject, Unit};

use super::*;

/// A DXF file from `(code, value)` pairs written one per line.
fn file(pairs: &[(i32, &str)]) -> Vec<u8> {
    let mut s = String::new();
    for (c, v) in pairs {
        s.push_str(&format!("{c:>3}\n{v}\n"));
    }
    s.push_str("  0\nEOF\n");
    s.into_bytes()
}

/// A drawing with `header` variables, `tables`, `blocks` and `entities` (each a run of pairs).
fn drawing(header: &[(i32, &str)], tables: &[(i32, &str)], blocks: &[(i32, &str)], entities: &[(i32, &str)]) -> Vec<u8> {
    let mut p: Vec<(i32, &str)> = vec![(0, "SECTION"), (2, "HEADER")];
    p.extend_from_slice(header);
    p.extend([(0, "ENDSEC"), (0, "SECTION"), (2, "TABLES")]);
    p.extend_from_slice(tables);
    p.extend([(0, "ENDSEC"), (0, "SECTION"), (2, "BLOCKS")]);
    p.extend_from_slice(blocks);
    p.extend([(0, "ENDSEC"), (0, "SECTION"), (2, "ENTITIES")]);
    p.extend_from_slice(entities);
    p.push((0, "ENDSEC"));
    file(&p)
}

fn entities(e: &[(i32, &str)]) -> Vec<u8> {
    drawing(&[], &[], &[], e)
}

/// Points at 1:1, not centred: drawing (x, y) lands at document (x, artboard height − y).
fn points() -> ImportOptions {
    ImportOptions { unit: Some(Unit::Points), scale: Some(1.0), center: false, ..ImportOptions::default() }
}

fn open(bytes: &[u8], o: &ImportOptions) -> Imported {
    import(bytes, o).unwrap()
}

/// Every leaf object, in paint order.
fn leaves(doc: &Document) -> Vec<Node> {
    let mut out = vec![];
    doc.walk(|n| {
        if n.children().is_none() {
            out.push(n.clone());
        }
    });
    out
}

/// The artboard's height (document y = height − drawing y).
fn height(doc: &Document) -> f64 {
    doc.artboards[0].rect.height()
}

fn path_points(n: &Node) -> Vec<Point> {
    let NodeKind::Path { path, .. } = &n.kind else { panic!("not a path: {:?}", n.kind) };
    path.to_bezpath().segments().flat_map(|s| (0..=16).map(move |i| s.eval(f64::from(i) / 16.0))).collect()
}

fn bounds(n: &Node) -> Rect {
    n.geometric_bounds().unwrap()
}

fn close(a: Rect, b: Rect, tol: f64) -> bool {
    [(a.x0, b.x0), (a.y0, b.y0), (a.x1, b.x1), (a.y1, b.y1)].iter().all(|(x, y)| (x - y).abs() <= tol)
}

fn rgba(p: Option<&Paint>) -> [u8; 4] {
    match p {
        Some(Paint::Solid { color, .. }) => color.to_rgba8(1.0),
        other => panic!("not a solid paint: {other:?}"),
    }
}

fn stroke_rgb(n: &Node) -> [u8; 4] {
    rgba(n.appearance.stroke().map(|s| &s.paint))
}

fn fill_rgb(n: &Node) -> [u8; 4] {
    rgba(n.appearance.fill().map(|f| &f.paint))
}

fn text_of(n: &Node) -> &TextObject {
    let NodeKind::Text(t) = &n.kind else { panic!("not text: {:?}", n.kind) };
    t
}

const LINE: &[(i32, &str)] = &[(0, "LINE"), (8, "0"), (10, "10"), (20, "20"), (11, "110"), (21, "70")];

#[test]
fn a_line_comes_in_at_the_drawings_unit_and_origin() {
    let doc = open(&entities(LINE), &points()).document;
    let [line] = &leaves(&doc)[..] else { panic!() };
    let board = doc.artboards[0].rect;
    assert_eq!((board.width(), board.height()), (100.0, 50.0), "the artboard is the art's size");
    // Not centred: the origin sits on the artboard's bottom-left corner.
    let pts = path_points(line);
    assert!(pts.first().unwrap().distance(Point::new(10.0, 50.0 - 20.0)) < 1e-9, "{pts:?}");
    assert!(pts.last().unwrap().distance(Point::new(110.0, 50.0 - 70.0)) < 1e-9);
    assert_eq!(stroke_rgb(line), [0, 0, 0, 255], "colour 7 is black on paper");
    let w = line.appearance.stroke().unwrap().width;
    assert!((w - 0.25 * 72.0 / 25.4).abs() < 1e-9, "the default lineweight is 0.25 mm: {w}");
    assert!(line.appearance.fill().is_none_or(|f| f.paint.is_none()));
}

#[test]
fn units_choose_the_default_scale() {
    // Millimetres at 1:1: 100 units are 100 mm.
    let mm = drawing(&[(9, "$INSUNITS"), (70, "4")], &[], &[], LINE);
    let doc = open(&mm, &ImportOptions::default()).document;
    assert!((doc.artboards[0].rect.width() - 100.0 * 72.0 / 25.4).abs() < 1e-6);
    assert_eq!(doc.units, Unit::Millimeters);
    // Inches; microns (1 mm = 1000 units); unitless imperial drawings read inches.
    let inch = open(&drawing(&[(9, "$INSUNITS"), (70, "1")], &[], &[], LINE), &ImportOptions::default()).document;
    assert!((inch.artboards[0].rect.width() - 7200.0).abs() < 1e-6);
    let um = info(&drawing(&[(9, "$INSUNITS"), (70, "13")], &[], &[], LINE)).unwrap();
    assert_eq!((um.unit, um.units.as_str()), (Unit::Millimeters, "Microns"));
    assert!((um.scale - 1000.0).abs() < 1e-6);
    // #1011: US survey inches, yards and miles (from the survey foot, 1200/3937 m), not unitless.
    let survey_ft = 72.0 / 0.0254 * 1200.0 / 3937.0;
    for (code, name, pt) in [
        ("21", "US survey feet", survey_ft),
        ("22", "US survey inches", survey_ft / 12.0),
        ("23", "US survey yards", survey_ft * 3.0),
        ("24", "US survey miles", survey_ft * 5280.0),
    ] {
        let i = info(&drawing(&[(9, "$INSUNITS"), (70, code)], &[], &[], LINE)).unwrap();
        assert_eq!((i.unit, i.units.as_str()), (Unit::Millimeters, name));
        assert!((i.scale * pt - 72.0 / 25.4).abs() < 1e-9, "{name}: 1 mm is {} units", i.scale);
    }
    // Miles and kilometers have no unit of their own, so they read as millimeters at their scale.
    for (code, name, pt) in [("3", "Miles", 72.0 * 63_360.0), ("7", "Kilometers", 72.0 / 0.0254 * 1e3)] {
        let i = info(&drawing(&[(9, "$INSUNITS"), (70, code)], &[], &[], LINE)).unwrap();
        assert_eq!((i.unit, i.units.as_str()), (Unit::Millimeters, name));
        assert!((i.scale * pt - 72.0 / 25.4).abs() < 1e-9, "{name}: 1 mm is {} units", i.scale);
    }
    let survey_in = open(&drawing(&[(9, "$INSUNITS"), (70, "22")], &[], &[], LINE), &ImportOptions::default()).document;
    assert!((survey_in.artboards[0].rect.width() - 7200.0144000288).abs() < 1e-6, "{:?}", survey_in.artboards[0].rect);
    let imperial = info(&drawing(&[(9, "$MEASUREMENT"), (70, "0")], &[], &[], LINE)).unwrap();
    assert_eq!((imperial.unit, imperial.scale), (Unit::Inches, 1.0));
    // A ratio: 1 cm = 10 units is 1:1 in millimetres again.
    let o = ImportOptions { unit: Some(Unit::Centimeters), scale: Some(10.0), ..ImportOptions::default() };
    let cm = open(&mm, &o).document;
    assert!((cm.artboards[0].rect.width() - 100.0 * 72.0 / 25.4).abs() < 1e-6);
    assert_eq!(cm.units, Unit::Centimeters);
}

#[test]
fn circles_arcs_and_ellipses() {
    let e = [
        (0, "CIRCLE"),
        (10, "50"),
        (20, "50"),
        (40, "25"),
        (0, "ARC"),
        (10, "200"),
        (20, "50"),
        (40, "20"),
        (50, "0"),
        (51, "90"),
        (0, "ELLIPSE"),
        (10, "400"),
        (20, "50"),
        (11, "40"),
        (21, "0"),
        (40, "0.5"),
        (41, "0"),
        (42, "6.283185307179586"),
    ];
    let doc = open(&entities(&e), &points()).document;
    let h = height(&doc);
    let flip = |r: Rect| Rect::new(r.x0, h - r.y1, r.x1, h - r.y0);
    let [circle, arc, ellipse] = &leaves(&doc)[..] else { panic!() };
    assert!(close(bounds(circle), flip(Rect::new(25.0, 25.0, 75.0, 75.0)), 1e-3), "{:?}", bounds(circle));
    for p in path_points(circle) {
        assert!((p.distance(Point::new(50.0, h - 50.0)) - 25.0).abs() < 1e-4);
    }
    // A quarter arc counter-clockwise from 0° to 90°.
    assert!(close(bounds(arc), flip(Rect::new(200.0, 50.0, 220.0, 70.0)), 1e-3), "{:?}", bounds(arc));
    assert!(close(bounds(ellipse), flip(Rect::new(360.0, 30.0, 440.0, 70.0)), 1e-3), "{:?}", bounds(ellipse));
    let NodeKind::Path { path, .. } = &circle.kind else { panic!() };
    assert!(path.is_closed());
}

#[test]
fn polyline_bulges_are_exact_arcs() {
    // A slot: two straight sides and two half circles (bulge 1) of radius 10.
    let e = [
        (0, "LWPOLYLINE"),
        (90, "4"),
        (70, "1"),
        (10, "0"),
        (20, "0"),
        (10, "100"),
        (20, "0"),
        (42, "1"),
        (10, "100"),
        (20, "20"),
        (10, "0"),
        (20, "20"),
        (42, "1"),
    ];
    let doc = open(&entities(&e), &points()).document;
    let [slot] = &leaves(&doc)[..] else { panic!() };
    let h = height(&doc);
    // The arcs bulge outward, so the art is 120 wide.
    assert!(close(bounds(slot), Rect::new(-10.0, h - 20.0, 110.0, h), 1e-4), "{:?}", bounds(slot));
    for p in path_points(slot).into_iter().filter(|p| p.x > 100.0) {
        let err = (p.distance(Point::new(100.0, h - 10.0)) - 10.0).abs();
        assert!(err < 1e-4, "bulge error {err}");
    }
    // Old-style polylines read their vertices and bulges too.
    let e = [
        (0, "POLYLINE"),
        (66, "1"),
        (70, "0"),
        (0, "VERTEX"),
        (10, "0"),
        (20, "0"),
        (42, "-1"),
        (0, "VERTEX"),
        (10, "20"),
        (20, "0"),
        (0, "SEQEND"),
        (0, "LINE"),
        (10, "0"),
        (20, "0"),
        (11, "0"),
        (21, "-30"),
    ];
    let doc = open(&entities(&e), &points()).document;
    let [arc, _] = &leaves(&doc)[..] else { panic!() };
    // Clockwise from (0, 0) to (20, 0): over the chord, 10 high.
    let b = bounds(arc);
    assert!((b.width() - 20.0).abs() < 1e-4 && (b.height() - 10.0).abs() < 1e-4, "{b:?}");
    assert!((b.y1 - height(&doc)).abs() < 1e-4, "the arc's chord is at y 0: {b:?}");
}

/// The straight segments of the paths of the one object a drawing brings in, in drawing
/// coordinates (y up), each with its ends in order, sorted.
fn drawn_edges(r: &Imported) -> Vec<[(i64, i64); 2]> {
    let doc = &r.document;
    assert_eq!(doc.layers[0].children().map_or(0, Vec::len), 1, "one object: {:?}", r.warnings);
    let h = height(doc);
    let at = |p: Point| (p.x.round() as i64, (h - p.y).round() as i64);
    let mut edges = vec![];
    for n in leaves(doc) {
        let NodeKind::Path { path, .. } = &n.kind else { panic!("not a path: {:?}", n.kind) };
        for s in path.to_bezpath().segments() {
            let kurbo::PathSeg::Line(l) = s else { panic!("not a line: {s:?}") };
            edges.push([at(l.p0), at(l.p1)]);
        }
    }
    sorted(edges)
}

/// Edges with their ends in order, sorted.
fn sorted(mut e: Vec<[(i64, i64); 2]>) -> Vec<[(i64, i64); 2]> {
    for x in &mut e {
        x.sort_unstable();
    }
    e.sort_unstable();
    e
}

fn vertex(flags: &'static str, x: &'static str, y: &'static str, z: &'static str) -> [(i32, &'static str); 5] {
    [(0, "VERTEX"), (70, flags), (10, x), (20, y), (30, z)]
}

#[test]
fn polyface_meshes_draw_their_faces_visible_edges_from_above() {
    // A square at two heights as two triangles sharing a hidden diagonal, and a face naming a
    // vertex the mesh doesn't have.
    let mut e: Vec<(i32, &str)> = vec![(0, "POLYLINE"), (66, "1"), (70, "64"), (71, "4"), (72, "3")];
    for (x, y, z) in [("0", "0", "5"), ("10", "0", "5"), ("10", "10", "0"), ("0", "10", "0")] {
        e.extend(vertex("192", x, y, z));
    }
    for f in [["1", "2", "-3"], ["3", "4", "-1"], ["1", "2", "9"]] {
        e.extend(vertex("128", "0", "0", "0"));
        e.extend([(71, f[0]), (72, f[1]), (73, f[2])]);
    }
    e.push((0, "SEQEND"));
    let r = open(&entities(&e), &points());
    let square = sorted(vec![[(0, 0), (10, 0)], [(10, 0), (10, 10)], [(10, 10), (0, 10)], [(0, 10), (0, 0)]]);
    assert_eq!(drawn_edges(&r), square, "the outline without the diagonal");
    assert!(r.warnings.iter().any(|w| w.contains("vertices are missing")), "{:?}", r.warnings);
    // With every edge visible, each face is a closed outline.
    let e: Vec<(i32, &str)> = e.iter().map(|&(c, v)| (c, v.trim_start_matches('-'))).collect();
    let r = open(&entities(&e), &points());
    let diagonal = drawn_edges(&r).iter().filter(|e| **e == [(0, 0), (10, 10)]).count();
    assert_eq!(diagonal, 2, "the diagonal, once per face");
    let faces = leaves(&r.document);
    assert_eq!(faces.len(), 2);
    assert!(faces.iter().all(|f| f.path_data().is_some_and(|p| p.subpaths.iter().all(|s| s.closed))));
}

#[test]
fn polygon_meshes_draw_their_m_and_n_lines_from_above() {
    // Rows of 3 vertices: N runs along x, M along y.
    let grid = |flags: &'static str, m: &'static str, n: &'static str, rows: &[&'static str]| {
        let mut e: Vec<(i32, &str)> = vec![(0, "POLYLINE"), (66, "1"), (70, flags), (71, m), (72, n)];
        for y in rows {
            for x in ["0", "10", "20"] {
                e.extend(vertex("64", x, y, "7"));
            }
        }
        e.push((0, "SEQEND"));
        e
    };
    let edges = |e: &[(i32, &str)]| drawn_edges(&open(&entities(e), &points()));
    let rows = vec![[(0, 0), (10, 0)], [(10, 0), (20, 0)], [(0, 10), (10, 10)], [(10, 10), (20, 10)]];
    let cols = vec![[(0, 0), (0, 10)], [(10, 0), (10, 10)], [(20, 0), (20, 10)]];
    let open_grid = sorted([rows.clone(), cols.clone()].concat());
    assert_eq!(edges(&grid("16", "2", "3", &["0", "10"])), open_grid);
    // Closed in N (32): each row joins its last vertex to its first.
    let wrap = vec![[(20, 0), (0, 0)], [(20, 10), (0, 10)]];
    assert_eq!(edges(&grid("48", "2", "3", &["0", "10"])), sorted([rows, cols, wrap].concat()));
    // Closed in M (1): each column joins its last vertex to its first.
    let tall = edges(&grid("17", "3", "3", &["0", "10", "20"]));
    for e in [[(0, 0), (0, 20)], [(10, 0), (10, 20)], [(20, 0), (20, 20)]] {
        assert_eq!(tall.iter().filter(|x| **x == e).count(), 1, "{e:?} in {tall:?}");
    }
    // A smoothed mesh draws its surface (73 by 74 vertices), not the frame before it, even when
    // the frame (3 by 2) has as many vertices.
    let mut e: Vec<(i32, &str)> = vec![(0, "POLYLINE"), (66, "1"), (70, "20"), (71, "3"), (72, "2"), (73, "2"), (74, "3"), (75, "6")];
    for (x, y) in [("-50", "-50"), ("50", "-50"), ("-50", "0"), ("50", "0"), ("-50", "50"), ("50", "50")] {
        e.extend(vertex("80", x, y, "0"));
    }
    e.extend_from_slice(&grid("16", "2", "3", &["0", "10"])[5..]);
    assert_eq!(edges(&e), open_grid);
    // When the surface counts (2 by 4) don't fit, the frame's (3 by 2) don't describe the surface
    // vertices either: the mesh is left out with a warning.
    let i = e.iter().position(|t| *t == (74, "3")).unwrap_or_else(|| panic!("no group 74 in {e:?}"));
    e[i] = (74, "4");
    let r = open(&entities(&e), &points());
    assert!(leaves(&r.document).is_empty());
    assert!(r.warnings.iter().any(|w| w.contains("vertices are missing")), "{:?}", r.warnings);
    // Vertices that don't fill the grid: the mesh is left out with a warning.
    let r = open(&entities(&grid("16", "2", "4", &["0", "10"])), &points());
    assert!(leaves(&r.document).is_empty());
    assert!(r.warnings.iter().any(|w| w.contains("vertices are missing")), "{:?}", r.warnings);
}

#[test]
fn three_d_faces_leave_out_their_hidden_edges() {
    let edges = |hidden: &'static str| {
        let mut e: Vec<(i32, &str)> = vec![(0, "3DFACE"), (70, hidden)];
        e.extend([(10, "0"), (20, "0"), (11, "10"), (21, "0"), (12, "10"), (22, "10"), (13, "0"), (23, "10")]);
        drawn_edges(&open(&entities(&e), &points()))
    };
    let square = sorted(vec![[(0, 0), (10, 0)], [(10, 0), (10, 10)], [(10, 10), (0, 10)], [(0, 10), (0, 0)]]);
    assert_eq!(edges("0"), square);
    // Bit 0 hides the edge from the first corner, bit 2 the one from the third.
    assert_eq!(edges("1"), sorted(vec![[(10, 0), (10, 10)], [(10, 10), (0, 10)], [(0, 10), (0, 0)]]));
    assert_eq!(edges("5"), sorted(vec![[(10, 0), (10, 10)], [(0, 10), (0, 0)]]));
}

#[test]
fn nurbs_splines_stay_within_a_hundredth() {
    // A rational quadratic circle of radius 100: nine weighted control points.
    let w = std::f64::consts::FRAC_1_SQRT_2.to_string();
    let mut e: Vec<(i32, String)> = vec![(0, "SPLINE".into()), (70, "12".into()), (71, "2".into()), (72, "12".into()), (73, "9".into())];
    for k in ["0", "0", "0", "1", "1", "2", "2", "3", "3", "4", "4", "4"] {
        e.push((40, k.into()));
    }
    for i in 0..9 {
        e.push((41, if i % 2 == 0 { "1".into() } else { w.clone() }));
    }
    for (x, y) in [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1), (1, 0)] {
        e.extend([(10, (200 + x * 100).to_string()), (20, (200 + y * 100).to_string()), (30, "0".into())]);
    }
    let e: Vec<(i32, &str)> = e.iter().map(|(c, v)| (*c, v.as_str())).collect();
    let doc = open(&entities(&e), &points()).document;
    let [circle] = &leaves(&doc)[..] else { panic!() };
    let h = height(&doc);
    let outline = path_points(circle);
    assert!(!outline.is_empty(), "the circle has no points");
    let worst = outline.iter().map(|p| (p.distance(Point::new(200.0, h - 200.0)) - 100.0).abs()).fold(0.0, f64::max);
    assert!(worst < 0.01, "NURBS error {worst}");
    // A spline given by fit points alone passes through them.
    let e = [(0, "SPLINE"), (71, "3"), (74, "3"), (11, "0"), (21, "0"), (11, "50"), (21, "40"), (11, "100"), (21, "0")];
    let doc = open(&entities(&e), &points()).document;
    let [s] = &leaves(&doc)[..] else { panic!() };
    let h = height(&doc);
    assert!(path_points(s).iter().any(|p| p.distance(Point::new(50.0, h - 40.0)) < 1e-9));
}

#[test]
fn control_point_splines_honor_closed_flags_without_changing_their_curves() {
    for returns in [false, true] {
        for rational in [false, true] {
            let mut original_curves = None;
            for closed in [false, true] {
                let flags = 8 | if rational { 4 } else { 0 } | i32::from(closed);
                let mut e = vec![(0, "SPLINE".to_string()), (70, flags.to_string()), (71, "3".into()), (72, "11".into()), (73, "7".into())];
                for k in [0, 0, 0, 0, 1, 1, 1, 2, 2, 2, 2] {
                    e.push((40, k.to_string()));
                }
                let end = if returns { (20.0, 20.0) } else { (50.0, 25.0) };
                for ((x, y), weight) in [(20.0, 20.0), (80.0, 0.0), (80.0, 80.0), (20.0, 80.0), (0.0, 80.0), (0.0, 20.0), end]
                    .into_iter()
                    .zip([1.0, 0.7, 0.7, 1.0, 0.9, 0.9, 1.0])
                {
                    e.extend([(10, x.to_string()), (20, y.to_string()), (30, "0".into())]);
                    if rational {
                        e.push((41, weight.to_string()));
                    }
                }
                let e: Vec<_> = e.iter().map(|(c, v)| (*c, v.as_str())).collect();
                let doc = open(&entities(&e), &points()).document;
                let [n] = &leaves(&doc)[..] else { panic!("one spline") };
                let path = n.path_data().unwrap();
                assert_eq!(path.subpaths.len(), 1);
                assert_eq!(path.subpaths[0].closed, closed, "flags {flags}, returns {returns}");
                let curves: Vec<_> = path.to_bezpath().elements().iter().filter(|e| matches!(e, kurbo::PathEl::CurveTo(..))).copied().collect();
                assert!(!curves.is_empty());
                if let Some(original) = &original_curves {
                    assert_eq!(&curves, original, "closure preserves the rational/non-rational curves");
                } else {
                    original_curves = Some(curves);
                }
            }
        }
    }
    for flags in [8, 9] {
        let flags_text = flags.to_string();
        let e =
            [(0, "SPLINE"), (70, flags_text.as_str()), (71, "3"), (74, "3"), (11, "0"), (21, "0"), (11, "50"), (21, "40"), (11, "100"), (21, "0")];
        let doc = open(&entities(&e), &points()).document;
        let [n] = &leaves(&doc)[..] else { panic!("one fit-point spline") };
        assert_eq!(n.path_data().unwrap().subpaths[0].closed, flags & 1 != 0, "fit-point fallback stays closed/open");
    }
}

/// A square with a round hole: a polyline loop and a loop of one edge (a whole arc).
fn hatch(solid: &'static str) -> Vec<(i32, &'static str)> {
    vec![
        (0, "HATCH"),
        (62, "1"),
        (10, "0"),
        (20, "0"),
        (30, "0"),
        (2, if solid == "1" { "SOLID" } else { "ANSI31" }),
        (70, solid),
        (71, "0"),
        (91, "2"),
        (92, "3"),
        (72, "0"),
        (73, "1"),
        (93, "4"),
        (10, "0"),
        (20, "0"),
        (10, "100"),
        (20, "0"),
        (10, "100"),
        (20, "100"),
        (10, "0"),
        (20, "100"),
        (97, "0"),
        (92, "0"),
        (93, "1"),
        (72, "2"),
        (10, "50"),
        (20, "50"),
        (40, "20"),
        (50, "0"),
        (51, "360"),
        (73, "1"),
        (97, "0"),
        (75, "0"),
        (76, "1"),
        (98, "0"),
    ]
}

#[test]
fn solid_hatches_fill_and_pattern_hatches_outline() {
    let r = open(&entities(&hatch("1")), &points());
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let compound = r.document.layers[0].children().unwrap()[0].clone();
    let NodeKind::Compound { children, rule } = &compound.kind else { panic!("{:?}", compound.kind) };
    assert_eq!((children.len(), *rule), (2, FillRule::EvenOdd), "the hole is a second loop");
    assert_eq!(fill_rgb(&compound), [255, 0, 0, 255]);
    assert!(compound.appearance.stroke().is_none_or(|s| s.paint.is_none()));
    assert_eq!(bounds(&compound).area(), 10_000.0);
    let r = open(&entities(&hatch("0")), &points());
    assert!(r.warnings.iter().any(|w| w.contains("pattern hatches")), "{:?}", r.warnings);
    let outline = r.document.layers[0].children().unwrap()[0].clone();
    assert_eq!(stroke_rgb(&outline), [255, 0, 0, 255]);
    // Solids fill their corners in zigzag order.
    let e = [(0, "SOLID"), (10, "0"), (20, "0"), (11, "10"), (21, "0"), (12, "0"), (22, "10"), (13, "10"), (23, "10")];
    let doc = open(&entities(&e), &points()).document;
    let [square] = &leaves(&doc)[..] else { panic!() };
    assert_eq!(bounds(square).area(), 100.0);
    assert!(square.appearance.fill().is_some_and(|f| !f.paint.is_none()));
}

/// [`hatch`]'s square with a round hole, as a pattern hatch of level lines 10 apart through
/// y 5, 15 … 95, in linetype `linetype`, with `dashes` (79 and 49 groups).
fn pattern_hatch(linetype: &'static str, dashes: &[(i32, &'static str)]) -> Vec<(i32, &'static str)> {
    let mut e = hatch("0");
    e.insert(1, (6, linetype));
    let seeds = e.iter().position(|p| *p == (98, "0")).unwrap();
    let mut lines = vec![(78, "1"), (53, "0"), (43, "0"), (44, "5"), (45, "0"), (46, "10")];
    lines.extend_from_slice(if dashes.is_empty() { &[(79, "0")] } else { dashes });
    e.splice(seeds..seeds, lines);
    e
}

#[test]
fn ignore_islands_hatches_fill_and_pattern_through_the_hole() {
    let mut e = hatch("1");
    *e.iter_mut().find(|p| p.0 == 75).unwrap() = (75, "2");
    let r = open(&entities(&e), &points());
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let [area] = &r.document.layers[0].children().unwrap()[..] else { panic!("one hatch") };
    let path = area.path_data().unwrap();
    assert_eq!(path.subpaths.len(), 1, "ignore islands leaves only the outer square");
    assert!(path.subpaths[0].closed);
    assert!(area.appearance.fill().is_some_and(|f| !f.paint.is_none()));
    let box_area = bounds(area).area();
    assert!((path.to_bezpath().area().abs() - box_area).abs() < box_area * 1e-9, "the whole square is filled");

    let mut e = pattern_hatch("CONTINUOUS", &[]);
    *e.iter_mut().find(|p| p.0 == 75).unwrap() = (75, "2");
    let r = open(&entities(&e), &points());
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let [lines] = &r.document.layers[0].children().unwrap()[..] else { panic!("one hatch") };
    let NodeKind::Compound { children, .. } = &lines.kind else { panic!("{:?}", lines.kind) };
    assert_eq!(children.len(), 10, "the ten level lines are not cut by the hole");
    let width = bounds(lines).width();
    assert!(children.iter().all(|c| (bounds(c).width() - width).abs() < width * 1e-9), "each line spans the square");
}

#[test]
fn hatch_island_styles_select_nested_boundary_levels() {
    let mut e = hatch("1");
    let count = e.iter().position(|p| p.0 == 91).unwrap();
    let end = e.iter().position(|p| p.0 == 75).unwrap();
    e[count] = (91, "3");
    let mut loops = Vec::new();
    // Innermost first so nesting depends on geometry, not boundary order or flags.
    for (lo, hi) in [("40", "60"), ("0", "100"), ("20", "80")] {
        loops.extend([
            (92, "2"),
            (72, "0"),
            (73, "1"),
            (93, "4"),
            (10, lo),
            (20, lo),
            (10, hi),
            (20, lo),
            (10, hi),
            (20, hi),
            (10, lo),
            (20, hi),
            (97, "0"),
        ]);
    }
    e.splice(count + 1..end, loops);
    // The sides of the squares each style keeps: normal and unknown styles all three, outer the
    // outermost and middle ones, ignore the outermost alone.
    for (style, expected) in [("0", &[20.0, 60.0, 100.0][..]), ("1", &[60.0, 100.0]), ("2", &[100.0]), ("3", &[20.0, 60.0, 100.0])] {
        *e.iter_mut().find(|p| p.0 == 75).unwrap() = (75, style);
        let r = open(&entities(&e), &points());
        assert!(r.warnings.is_empty(), "style {style}: {:?}", r.warnings);
        let [area] = &r.document.layers[0].children().unwrap()[..] else { panic!("one hatch") };
        let mut sides: Vec<f64> = match &area.kind {
            NodeKind::Compound { children, rule } => {
                assert_eq!(*rule, FillRule::EvenOdd);
                children.iter().map(|c| bounds(c).width().round()).collect()
            }
            _ => {
                assert_eq!(area.path_data().unwrap().subpaths.len(), 1);
                vec![bounds(area).width().round()]
            }
        };
        sides.sort_by(f64::total_cmp);
        assert_eq!(sides, expected, "boundary loops for island style {style}");
        assert!(area.appearance.fill().is_some_and(|f| !f.paint.is_none()));
    }
}

#[test]
fn hatch_ignore_islands_drops_small_island_far_from_origin() {
    let mut e = hatch("1");
    let start = e.iter().position(|p| p.0 == 92).unwrap();
    let end = e.iter().position(|p| p.0 == 75).unwrap();
    let mut loops = Vec::new();
    for (lo, hi) in [("100000000", "100000001"), ("100000000.2", "100000000.8")] {
        loops.extend([(92, "2"), (72, "0"), (73, "1"), (93, "4")]);
        for (x, y) in [(lo, lo), (hi, lo), (hi, hi), (lo, hi)] {
            loops.extend([(10, x), (20, y)]);
        }
        loops.push((97, "0"));
    }
    e.splice(start..end, loops);
    *e.iter_mut().find(|p| p.0 == 75).unwrap() = (75, "2");
    // Centered, so the art far from the drawing's origin lands on the canvas.
    let r = open(&entities(&e), &ImportOptions { center: true, ..points() });
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let [area] = &r.document.layers[0].children().unwrap()[..] else { panic!("one hatch") };
    let path = area.path_data().unwrap();
    assert_eq!(path.subpaths.len(), 1, "the small island far from the origin is removed");
}

#[test]
fn hatch_ignore_islands_drops_small_island_with_distant_outer_loop() {
    let mut e = hatch("1");
    let start = e.iter().position(|p| p.0 == 92).unwrap();
    let end = e.iter().position(|p| p.0 == 75).unwrap();
    *e.iter_mut().find(|p| p.0 == 91).unwrap() = (91, "3");
    let mut loops = Vec::new();
    for (lo, hi) in [("0", "1"), ("0.2", "0.8"), ("100000000", "100000001")] {
        loops.extend([(92, "2"), (72, "0"), (73, "1"), (93, "4")]);
        for (x, y) in [(lo, lo), (hi, lo), (hi, hi), (lo, hi)] {
            loops.extend([(10, x), (20, y)]);
        }
        loops.push((97, "0"));
    }
    e.splice(start..end, loops);
    *e.iter_mut().find(|p| p.0 == 75).unwrap() = (75, "2");
    // Fitted to the artboard: the drawing spans more than the canvas holds at 1:1.
    let r = open(&entities(&e), &ImportOptions { fit: true, ..points() });
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let [area] = &r.document.layers[0].children().unwrap()[..] else { panic!("one hatch") };
    let NodeKind::Compound { children, .. } = &area.kind else { panic!("both outer boundary loops must remain") };
    assert_eq!(children.len(), 2, "the island is removed and both outer squares remain");
}

#[test]
fn hatch_ignore_islands_drops_tiny_island_with_distant_outer_loop() {
    let mut e = hatch("1");
    let start = e.iter().position(|p| p.0 == 92).unwrap();
    let end = e.iter().position(|p| p.0 == 75).unwrap();
    *e.iter_mut().find(|p| p.0 == 91).unwrap() = (91, "3");
    let mut loops = Vec::new();
    for (lo, hi) in [("0", "0.000001"), ("0.0000002", "0.0000008"), ("100000000000", "100000000001")] {
        loops.extend([(92, "2"), (72, "0"), (73, "1"), (93, "4")]);
        for (x, y) in [(lo, lo), (hi, lo), (hi, hi), (lo, hi)] {
            loops.extend([(10, x), (20, y)]);
        }
        loops.push((97, "0"));
    }
    e.splice(start..end, loops);
    *e.iter_mut().find(|p| p.0 == 75).unwrap() = (75, "2");
    // Fitted to the artboard: the drawing spans more than the canvas holds at 1:1.
    let r = open(&entities(&e), &ImportOptions { fit: true, ..points() });
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let [area] = &r.document.layers[0].children().unwrap()[..] else { panic!("one hatch") };
    let NodeKind::Compound { children, .. } = &area.kind else { panic!("both outer boundary loops must remain") };
    assert_eq!(children.len(), 2, "the tiny island is removed and both outer squares remain");
}

#[test]
fn hatch_ignore_islands_keeps_squares_sharing_an_edge() {
    let mut e = hatch("1");
    let start = e.iter().position(|p| p.0 == 92).unwrap();
    let end = e.iter().position(|p| p.0 == 75).unwrap();
    let mut loops = Vec::new();
    // The first vertex lies on the second square's left edge.
    for vertices in [[("10", "0"), ("10", "10"), ("0", "10"), ("0", "0")], [("10", "0"), ("20", "0"), ("20", "10"), ("10", "10")]] {
        loops.extend([(92, "2"), (72, "0"), (73, "1"), (93, "4")]);
        for (x, y) in vertices {
            loops.extend([(10, x), (20, y)]);
        }
        loops.push((97, "0"));
    }
    e.splice(start..end, loops);
    *e.iter_mut().find(|p| p.0 == 75).unwrap() = (75, "2");
    let r = open(&entities(&e), &points());
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let [area] = &r.document.layers[0].children().unwrap()[..] else { panic!("one hatch") };
    let NodeKind::Compound { children, .. } = &area.kind else { panic!("both boundary loops must remain") };
    assert_eq!(children.len(), 2, "adjacent squares are both boundaries");
}

#[test]
fn hatch_ignore_islands_drops_square_touching_outer_boundary_at_a_vertex() {
    let mut e = hatch("1");
    let start = e.iter().position(|p| p.0 == 92).unwrap();
    let end = e.iter().position(|p| p.0 == 75).unwrap();
    let mut loops = Vec::new();
    // The island's first vertex touches the outer square's right edge, where
    // winding is zero. Its other vertices and all segment midpoints are inside.
    for vertices in [[("100", "50"), ("75", "75"), ("50", "50"), ("75", "25")], [("0", "0"), ("100", "0"), ("100", "100"), ("0", "100")]] {
        loops.extend([(92, "2"), (72, "0"), (73, "1"), (93, "4")]);
        for (x, y) in vertices {
            loops.extend([(10, x), (20, y)]);
        }
        loops.push((97, "0"));
    }
    e.splice(start..end, loops);
    *e.iter_mut().find(|p| p.0 == 75).unwrap() = (75, "2");
    let r = open(&entities(&e), &points());
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let [area] = &r.document.layers[0].children().unwrap()[..] else { panic!("one hatch") };
    let path = area.path_data().unwrap();
    assert_eq!(path.subpaths.len(), 1, "the touching island is removed");
}

#[test]
fn hatch_ignore_islands_drops_square_sharing_two_outer_edges() {
    let mut e = hatch("1");
    let start = e.iter().position(|p| p.0 == 92).unwrap();
    let end = e.iter().position(|p| p.0 == 75).unwrap();
    let mut loops = Vec::new();
    for vertices in [[("50", "50"), ("100", "50"), ("100", "100"), ("50", "100")], [("0", "0"), ("100", "0"), ("100", "100"), ("0", "100")]] {
        loops.extend([(92, "2"), (72, "0"), (73, "1"), (93, "4")]);
        for (x, y) in vertices {
            loops.extend([(10, x), (20, y)]);
        }
        loops.push((97, "0"));
    }
    e.splice(start..end, loops);
    *e.iter_mut().find(|p| p.0 == 75).unwrap() = (75, "2");
    let r = open(&entities(&e), &points());
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let [area] = &r.document.layers[0].children().unwrap()[..] else { panic!("one hatch") };
    let path = area.path_data().unwrap();
    assert_eq!(path.subpaths.len(), 1, "the island sharing two outer edges is removed");
}

#[test]
fn hatch_ignore_islands_drops_thin_island() {
    let mut e = hatch("1");
    let start = e.iter().position(|p| p.0 == 92).unwrap();
    let end = e.iter().position(|p| p.0 == 75).unwrap();
    let mut loops = Vec::new();
    for vertices in [
        [("0", "0"), ("100", "0"), ("100", "0.00001"), ("0", "0.00001")],
        [("10", "0.000002"), ("90", "0.000002"), ("90", "0.000008"), ("10", "0.000008")],
    ] {
        loops.extend([(92, "2"), (72, "0"), (73, "1"), (93, "4")]);
        for (x, y) in vertices {
            loops.extend([(10, x), (20, y)]);
        }
        loops.push((97, "0"));
    }
    e.splice(start..end, loops);
    *e.iter_mut().find(|p| p.0 == 75).unwrap() = (75, "2");
    let r = open(&entities(&e), &points());
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let [area] = &r.document.layers[0].children().unwrap()[..] else { panic!("one hatch") };
    let path = area.path_data().unwrap();
    assert_eq!(path.subpaths.len(), 1, "the thin island is removed");
}

#[test]
fn hatch_ignore_islands_drops_rotated_thin_island() {
    let mut e = hatch("1");
    let start = e.iter().position(|p| p.0 == 92).unwrap();
    let end = e.iter().position(|p| p.0 == 75).unwrap();
    let mut loops = Vec::new();
    // These are the previous test's corners turned 45 degrees about the origin.
    for vertices in [
        [("0", "0"), ("70.7106781187", "70.7106781187"), ("70.7106710476", "70.7106851897"), ("-0.00000707106781187", "0.00000707106781187")],
        [
            ("7.07106639765", "7.07106922608"),
            ("63.6396088926", "63.6396117210"),
            ("63.6396046499", "63.6396159636"),
            ("7.07106215421", "7.07107346952"),
        ],
    ] {
        loops.extend([(92, "2"), (72, "0"), (73, "1"), (93, "4")]);
        for (x, y) in vertices {
            loops.extend([(10, x), (20, y)]);
        }
        loops.push((97, "0"));
    }
    e.splice(start..end, loops);
    *e.iter_mut().find(|p| p.0 == 75).unwrap() = (75, "2");
    let r = open(&entities(&e), &points());
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let [area] = &r.document.layers[0].children().unwrap()[..] else { panic!("one hatch") };
    let path = area.path_data().unwrap();
    assert_eq!(path.subpaths.len(), 1, "the rotated thin island is removed");
}

#[test]
fn hatch_island_work_limit_keeps_all_loops_and_warns_only_for_island_styles() {
    let mut e = hatch("1");
    let count = e.iter().position(|p| p.0 == 91).unwrap();
    let hole = e.iter().position(|p| *p == (92, "0")).unwrap();
    let end = e.iter().position(|p| p.0 == 75).unwrap();
    e[count] = (91, "16");
    // Keep the outer square and add 15 inner squares. With at least five path elements
    // per square, 16 loops require at least 1,280 steps, over the test-time limit.
    // Without the fallback, ignore style removes the inner squares.
    let inner = [
        (92, "2"),
        (72, "0"),
        (73, "1"),
        (93, "4"),
        (10, "20"),
        (20, "20"),
        (10, "80"),
        (20, "20"),
        (10, "80"),
        (20, "80"),
        (10, "20"),
        (20, "80"),
        (97, "0"),
    ];
    e.splice(hole..end, inner.repeat(15));
    for style in ["2", "0"] {
        *e.iter_mut().find(|p| p.0 == 75).unwrap() = (75, style);
        let r = open(&entities(&e), &points());
        let [area] = &r.document.layers[0].children().unwrap()[..] else { panic!("one hatch") };
        let count = match &area.kind {
            NodeKind::Compound { children, .. } => children.len(),
            _ => area.path_data().unwrap().subpaths.len(),
        };
        assert_eq!(count, 16, "every boundary loop is kept for style {style}");
        if style == "2" {
            assert_eq!(r.warnings, ["hatches with too many boundary points to sort into islands are filled as if every loop were a boundary"]);
        } else {
            assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        }
    }
}

#[test]
fn pattern_hatches_draw_their_lines_inside_the_boundary() {
    // A dashed linetype on the hatch: its pattern lines stay solid, as the pattern defines them.
    let tables = [(0, "TABLE"), (2, "LTYPE"), (0, "LTYPE"), (2, "DASHED"), (73, "2"), (40, "15"), (49, "10"), (49, "-5"), (0, "ENDTAB")];
    let r = open(&drawing(&[], &tables, &[], &pattern_hatch("DASHED", &[])), &points());
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let [lines] = &r.document.layers[0].children().unwrap()[..] else { panic!("one hatch") };
    let NodeKind::Compound { children, .. } = &lines.kind else { panic!("{:?}", lines.kind) };
    // Ten lines; the four that cross the hole (y 35 to 65) are cut in two.
    assert_eq!(children.len(), 14);
    assert_eq!(stroke_rgb(lines), [255, 0, 0, 255]);
    assert!(lines.appearance.fill().is_none_or(|f| f.paint.is_none()), "the lines are not filled");
    assert!(lines.appearance.stroke().is_some_and(|s| s.dash.is_none()), "no linetype dashes on pattern lines");
    let h = height(&r.document);
    for c in children {
        let pts = path_points(c);
        let (a, b) = (pts[0], *pts.last().unwrap());
        let y = h - a.y;
        assert!((a.y - b.y).abs() < 1e-9 && (y - 5.0).rem_euclid(10.0) < 1e-9, "level lines through y 5, 15 …: {a:?} {b:?}");
        assert!(a.x.min(b.x) >= -1e-9 && a.x.max(b.x) <= 100.0 + 1e-9, "inside the square: {a:?} {b:?}");
        let mid = Point::new((a.x + b.x) / 2.0, y);
        assert!(mid.distance(Point::new(50.0, 50.0)) > 20.0, "outside the hole: {a:?} {b:?}");
    }
    assert!(lines.appearance.stroke().is_some_and(|s| s.cap != LineCap::Round));
    // A pattern of dots (no length) shows them with round caps.
    let r = open(&entities(&pattern_hatch("CONTINUOUS", &[(79, "2"), (49, "0"), (49, "-5")])), &points());
    let [dots] = &r.document.layers[0].children().unwrap()[..] else { panic!("one hatch") };
    assert!(dots.appearance.stroke().is_some_and(|s| s.cap == LineCap::Round), "{:?}", r.warnings);
    // Dashes and dots together: the dots take round caps on a path of their own, and the dashes
    // keep butt caps, so they do not grow into their gaps.
    let mixed = [(79, "4"), (49, "3"), (49, "-2"), (49, "0"), (49, "-5")];
    let r = open(&entities(&pattern_hatch("CONTINUOUS", &mixed)), &points());
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let [hatch_art] = &r.document.layers[0].children().unwrap()[..] else { panic!("one hatch") };
    let [dashes, dots] = &hatch_art.children().unwrap()[..] else { panic!("dashes and dots: {:?}", hatch_art.kind) };
    assert!(dashes.appearance.stroke().is_some_and(|s| s.cap != LineCap::Round));
    assert!(dots.appearance.stroke().is_some_and(|s| s.cap == LineCap::Round));
    let length = |n: &Node| {
        let pts = path_points(n);
        pts[0].distance(*pts.last().unwrap())
    };
    let pieces = |n: &Node| match &n.kind {
        NodeKind::Compound { children, .. } => children.iter().map(|c| (**c).clone()).collect(),
        _ => vec![n.clone()],
    };
    assert!(pieces(dashes).iter().all(|c| length(c) > 1e-9), "no dots among the dashes");
    assert!(pieces(dots).iter().all(|c| length(c) < 1e-9), "only dots");
    // Without its pattern lines a pattern hatch still comes in as its boundary, with a note.
    let r = open(&entities(&hatch("0")), &points());
    assert!(r.warnings.iter().any(|w| w.contains("without usable pattern lines")), "{:?}", r.warnings);
}

#[test]
fn user_defined_double_hatches_draw_level_and_vertical_lines() {
    for double in ["1", "0"] {
        let mut e = pattern_hatch("CONTINUOUS", &[]);
        let kind = e.iter().position(|p| *p == (76, "1")).unwrap();
        e[kind] = (76, "0");
        e.insert(kind + 1, (77, double));
        let r = open(&entities(&e), &points());
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        let [lines] = &r.document.layers[0].children().unwrap()[..] else { panic!("one hatch") };
        let NodeKind::Compound { children, .. } = &lines.kind else { panic!("{:?}", lines.kind) };
        let (mut level, mut vertical) = (0, 0);
        for c in children {
            let pts = path_points(c);
            let (a, b) = (pts[0], *pts.last().unwrap());
            if (a.y - b.y).abs() < 1e-9 && (a.x - b.x).abs() > 1e-9 {
                level += 1;
            } else if (a.x - b.x).abs() < 1e-9 && (a.y - b.y).abs() > 1e-9 {
                vertical += 1;
            } else {
                panic!("level or vertical piece: {a:?} {b:?}");
            }
        }
        assert!(level > 0, "level pieces with double = {double}");
        assert_eq!(vertical > 0, double == "1", "vertical pieces with double = {double}");
    }
}

/// A drawing of `count` pattern hatches of 10 pieces each.
fn pattern_hatches(count: usize) -> Vec<u8> {
    // Keep the fixture's square alone so every fallback is one closed path.
    let mut hatch = pattern_hatch("CONTINUOUS", &[]);
    let hole = hatch.iter().position(|p| *p == (92, "0")).unwrap();
    let end = hatch.iter().position(|p| p.0 == 75).unwrap();
    hatch.drain(hole..end);
    *hatch.iter_mut().find(|p| p.0 == 91).unwrap() = (91, "1");
    entities(&hatch.repeat(count))
}

/// Pattern hatches past what one chunk of a drawing may draw need free memory. Without it the drawing opens
/// as one of a single chunk does, the rest of the hatches as their boundaries.
#[cfg(not(target_family = "wasm"))]
#[test]
fn pattern_hatches_past_one_chunk_need_free_memory() {
    let bytes = pattern_hatches(super::hatch::MAX_TOTAL_PIECES / 10 + 5);
    let read = |chunk_bytes, free| {
        let room = Room { chunk_bytes, ..Room::default() };
        let read = || import_impl(Source::Borrowed(&bytes), &points(), &Xrefs::none(), false, room);
        let read = vectorcraft_doc::source::with_free(Some(free), None, read).unwrap().0;
        (serde_json::to_value(&read.document).unwrap(), read.warnings)
    };
    let one = read(64 << 20, 0);
    assert_eq!(one.1.len(), 1, "{:?}", one.1);
    assert_eq!(read(1 << 10, 0), one);
    assert_eq!(read(1 << 10, 1 << 40).1, Vec::<String>::new());
}

#[test]
fn pattern_hatches_share_the_drawings_budget() {
    let limit = super::hatch::MAX_TOTAL_PIECES;
    let count = limit / 10 + 5;
    let r = open(&pattern_hatches(count), &points());
    assert_eq!(r.warnings.len(), 1, "{:?}", r.warnings);
    assert!(r.warnings[0].contains("2,000,000 dashes in all"), "{:?}", r.warnings);
    let art = r.document.layers[0].children().unwrap();
    assert_eq!(art.len(), count, "each hatch keeps its place");
    let mut pieces = 0;
    let mut boundaries = 0;
    for n in art {
        if let NodeKind::Compound { children, .. } = &n.kind {
            assert_eq!(boundaries, 0, "all hatches after exhaustion keep their boundaries");
            pieces += children.len();
            assert!(children.iter().all(|c| c.path_data().is_some_and(|p| p.subpaths.iter().all(|s| !s.closed))));
        } else {
            let path = n.path_data().unwrap();
            assert_eq!(path.subpaths.len(), 1);
            assert!(path.subpaths[0].closed);
            boundaries += 1;
        }
    }
    assert!(pieces > 0 && pieces <= limit, "{pieces} pieces against {limit}");
    assert!(boundaries >= 5, "hatches past the budget keep their boundaries");
}

/// [`hatch`]'s square with a round hole, filled with gradient `name` at `angle` (radians) from
/// a true color (red) to color 5 (blue), or from red alone with `tint`.
fn gradient_hatch(name: &'static str, angle: &'static str, tint: Option<&'static str>) -> Vec<(i32, &'static str)> {
    let mut e = hatch("1");
    e.extend([(450, "1"), (451, "0"), (452, if tint.is_some() { "1" } else { "0" }), (453, "2"), (460, angle), (461, "0")]);
    e.extend([(462, tint.unwrap_or("0")), (463, "0"), (63, "1"), (421, "16711680"), (463, "1"), (63, "5"), (470, name)]);
    e
}

fn gradient_of(n: &Node) -> vectorcraft_color::GradientPaint {
    match n.appearance.fill().map(|f| &f.paint) {
        Some(Paint::Gradient(g)) => (**g).clone(),
        other => panic!("not a gradient: {other:?}"),
    }
}

#[test]
fn gradient_hatches_keep_their_gradient() {
    let r = open(&entities(&gradient_hatch("LINEAR", "0", None)), &points());
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let [area] = &r.document.layers[0].children().unwrap()[..] else { panic!("one hatch") };
    let g = gradient_of(area);
    let colors: Vec<[u8; 4]> = g.gradient.stops.iter().map(|s| s.color.to_rgba8(1.0)).collect();
    assert_eq!(g.gradient.kind, vectorcraft_color::GradientKind::Linear);
    assert_eq!(colors, [[255, 0, 0, 255], [0, 0, 255, 255]], "the true color, then color 5");
    // Level, across the square from left to right through its middle.
    let (h, geom) = (height(&r.document), g.geom.unwrap());
    assert!(geom.start.distance(Point::new(0.0, h - 50.0)) < 1e-9 && geom.end.distance(Point::new(100.0, h - 50.0)) < 1e-9, "{geom:?}");
    // A quarter turn runs it up the square: from the bottom (larger y in the document) to the top.
    let r = open(&entities(&gradient_hatch("LINEAR", "1.5707963267948966", None)), &points());
    let geom = gradient_of(&r.document.layers[0].children().unwrap()[0]).geom.unwrap();
    assert!(geom.start.distance(Point::new(50.0, h)) < 1e-6 && geom.end.distance(Point::new(50.0, h - 100.0)) < 1e-6, "{geom:?}");
    // A one-color sphere tinted to white: white in the center, red at the edge.
    let r = open(&entities(&gradient_hatch("SPHERICAL", "0", Some("1"))), &points());
    let g = gradient_of(&r.document.layers[0].children().unwrap()[0]);
    let colors: Vec<[u8; 4]> = g.gradient.stops.iter().map(|s| s.color.to_rgba8(1.0)).collect();
    assert_eq!((g.gradient.kind, colors), (vectorcraft_color::GradientKind::Radial, vec![[255; 4], [255, 0, 0, 255]]));
    assert!(g.geom.unwrap().start.distance(Point::new(50.0, h - 50.0)) < 1e-9);
}

#[test]
fn block_gradient_stops_keep_the_inserts_color() {
    for (color, layer) in [("0", "Doors"), ("256", "0")] {
        for (second, tint) in [(false, None), (true, None), (false, Some("1"))] {
            let mut hatch = gradient_hatch("LINEAR", "0", tint);
            // The hatch's explicit color and other properties do not need insert inheritance.
            hatch.splice(1..1, [(8, layer), (6, "CONTINUOUS"), (370, "25")]);
            hatch.retain(|p| p.0 != 421);
            let stop = hatch.iter_mut().filter(|p| p.0 == 63).nth(usize::from(second)).unwrap();
            *stop = (63, color);
            let inserts = [(0, "INSERT"), (8, "Doors"), (2, "Door"), (62, "3"), (10, "0"), (20, "0")];
            let r = open(&with_door(&hatch, &inserts), &points());
            assert!(r.warnings.is_empty(), "{:?}", r.warnings);
            let [symbol] = &r.document.symbols[..] else { panic!("one symbol") };
            let g = gradient_of(&symbol.art);
            let stop = &g.gradient.stops[usize::from(second)];
            let expected = if color == "0" { [0, 255, 0, 255] } else { [0, 0, 255, 255] };
            assert_eq!(stop.color.to_rgba8(1.0), expected, "color {color}, second {second}, tint {tint:?}");
        }
    }
}

#[test]
fn gradient_hatches_far_out_keep_their_fill() {
    // A sphere hatch on a strip 10 wide ending 1e12 out: its circle reaches past 1e12, and the
    // strip still comes in, centered on the artboard.
    let mut e = vec![(0, "HATCH"), (62, "1"), (10, "0"), (20, "0"), (30, "0"), (2, "SOLID"), (70, "1"), (71, "0"), (91, "1")];
    e.extend([(92, "3"), (72, "0"), (73, "1"), (93, "4")]);
    for (x, y) in [("999999999990", "0"), ("1000000000000", "0"), ("1000000000000", "100"), ("999999999990", "100")] {
        e.extend([(10, x), (20, y)]);
    }
    e.extend([(97, "0"), (75, "0"), (76, "1"), (98, "0")]);
    e.extend([(450, "1"), (451, "0"), (452, "0"), (453, "2"), (460, "0"), (461, "0")]);
    e.extend([(462, "0"), (463, "0"), (63, "1"), (463, "1"), (63, "5"), (470, "SPHERICAL")]);
    let r = open(&entities(&e), &ImportOptions { center: true, ..points() });
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let [area] = &r.document.layers[0].children().unwrap()[..] else { panic!("one hatch") };
    assert_eq!(gradient_of(area).gradient.kind, vectorcraft_color::GradientKind::Radial);
    assert_eq!(bounds(area).width().round(), 10.0);
}

/// [`with_door`] with a dashed linetype `DASHED` in the drawing.
fn with_dashed_door(block_art: &[(i32, &'static str)], inserts: &[(i32, &'static str)]) -> Vec<u8> {
    let mut blocks = vec![(0, "BLOCK"), (8, "0"), (2, "Door"), (70, "0"), (10, "5"), (20, "5"), (3, "Door")];
    blocks.extend_from_slice(block_art);
    blocks.push((0, "ENDBLK"));
    let tables = [
        (0, "TABLE"),
        (2, "LTYPE"),
        (0, "LTYPE"),
        (2, "DASHED"),
        (73, "2"),
        (40, "15"),
        (49, "10"),
        (49, "-5"),
        (0, "ENDTAB"),
        (0, "TABLE"),
        (2, "LAYER"),
        (0, "LAYER"),
        (2, "Doors"),
        (70, "0"),
        (62, "5"),
        (6, "CONTINUOUS"),
        (0, "ENDTAB"),
    ];
    drawing(&[], &tables, &blocks, inserts)
}

/// Whether `n` or any object inside it has a dashed stroke.
fn dashed(n: &Node) -> bool {
    n.appearance.stroke().is_some_and(|s| s.dash.is_some()) || n.children().is_some_and(|c| c.iter().any(|c| dashed(c)))
}

#[test]
fn block_pattern_hatches_ignore_the_inserts_linetype() {
    let inserts = [(0, "INSERT"), (2, "Door"), (62, "1"), (10, "0"), (20, "0"), (0, "INSERT"), (2, "Door"), (62, "3"), (10, "200"), (20, "0")];
    // Pattern lines draw without a linetype: inserts of other colors share one symbol.
    let mut lines = pattern_hatch("BYBLOCK", &[]);
    lines.splice(1..1, [(8, "Doors"), (370, "25")]);
    let r = open(&with_door(&lines, &inserts), &points());
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    assert_eq!(r.document.symbols.len(), 1);
    // A pattern hatch drawn as its boundary strokes it in the insert's linetype.
    let mut boundary = hatch("0");
    boundary.splice(1..1, [(8, "Doors"), (370, "25"), (6, "BYBLOCK")]);
    let r = open(&with_door(&boundary, &inserts), &points());
    assert_eq!(r.document.symbols.len(), 2, "{:?}", r.warnings);

    // Inserts of one color, one dashed and one continuous.
    let inserts =
        [(0, "INSERT"), (2, "Door"), (6, "DASHED"), (10, "0"), (20, "0"), (0, "INSERT"), (2, "Door"), (6, "CONTINUOUS"), (10, "200"), (20, "0")];
    let r = open(&with_dashed_door(&lines, &inserts), &points());
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let [symbol] = &r.document.symbols[..] else { panic!("one symbol for both linetypes") };
    assert!(!dashed(&symbol.art), "pattern lines carry no linetype dashes");
    // The boundary drawn for each insert takes that insert's linetype.
    let r = open(&with_dashed_door(&boundary, &inserts), &points());
    assert_eq!(r.document.symbols.len(), 2, "{:?}", r.warnings);
    let looks: Vec<bool> = leaves(&r.document)
        .iter()
        .map(|n| {
            let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { panic!("{:?}", n.kind) };
            dashed(&r.document.symbols.iter().find(|s| s.name == *symbol).unwrap().art)
        })
        .collect();
    assert_eq!(looks, [true, false], "the dashed insert's boundary is dashed, the continuous one's is not");
}

#[test]
fn hatch_declaring_many_absent_source_handles_reads_only_those_present() {
    let base = hatch("1");
    let at = |code: i32, from: usize| from + base[from..].iter().position(|p| p.0 == code).unwrap();
    let first = at(92, 0);
    let end = at(97, first) + 1;
    // A hatch of `loops` copies of its first loop, each declaring 4,294,967,295 source handles
    // (the largest count a 32-bit 97 group holds) and carrying `present` of them.
    let declaring = |loops: &'static str, present: &[&'static str]| {
        let mut boundary = base[first..end].to_vec();
        *boundary.last_mut().unwrap() = (97, "4294967295");
        boundary.extend(present.iter().map(|h| (330, *h)));
        let mut e: Vec<(i32, &'static str)> = base[..first].to_vec();
        e[at(91, 0)] = (91, loops);
        for _ in 0..loops.parse::<usize>().unwrap() {
            e.extend_from_slice(&boundary);
        }
        e.extend_from_slice(&base[end..]);
        entities(&e)
    };
    let read = |loops: &'static str, present: &[&'static str]| {
        let tags = craft_dxf::parse(&declaring(loops, present)).unwrap();
        let doc = craft_dxf::model::Document::read(&tags);
        let craft_dxf::model::EntityKind::Hatch(h) = craft_dxf::model::Entity::read(&doc.entities[0]).kind else { panic!("a hatch") };
        h
    };
    // The handles that are there are read.
    assert_eq!(read("1", &["2A", "2B"]).loops[0].sources, [0x2A, 0x2B]);
    // Reading a loop's handles stops at the first one missing. A reader that stepped through the
    // declared count would take 20,000 × 4,294,967,295 steps here, and a list sized for one loop's
    // count would need 32 GiB, so this read does not return unless reading stops.
    let h = read("20000", &[]);
    assert_eq!(h.loops.len(), 20_000);
    assert!(h.loops.iter().all(|l| l.sources.is_empty()));
    // The import reads such a hatch too.
    let r = open(&declaring("300", &[]), &points());
    assert_eq!(r.document.layers[0].children().unwrap().len(), 1, "{:?}", r.warnings);
}

/// A solid hatch: a loop of a line and a spline edge (`fit` its fit data, if any), followed by
/// `source` (the loop's source-object count and handles), and a square hole.
fn spline_edged_hatch(fit: &[(i32, &'static str)], source: &[(i32, &'static str)]) -> Vec<(i32, &'static str)> {
    let mut e = vec![(0, "HATCH"), (62, "1"), (10, "0"), (20, "0"), (30, "0"), (2, "SOLID"), (70, "1"), (71, "1"), (91, "2")];
    e.extend([(92, "1"), (93, "2"), (72, "1"), (10, "0"), (20, "0"), (11, "100"), (21, "0")]);
    e.extend([(72, "4"), (94, "3"), (73, "0"), (74, "0"), (95, "8"), (96, "4")]);
    e.extend(["0", "0", "0", "0", "1", "1", "1", "1"].map(|k| (40, k)));
    e.extend([(10, "100"), (20, "0"), (10, "100"), (20, "100"), (10, "0"), (20, "100"), (10, "0"), (20, "0")]);
    e.extend_from_slice(fit);
    e.extend_from_slice(source);
    e.extend([(92, "2"), (72, "0"), (73, "1"), (93, "4"), (10, "40"), (20, "20"), (10, "60"), (20, "20")]);
    e.extend([(10, "60"), (20, "40"), (10, "40"), (20, "40"), (97, "0"), (75, "0"), (76, "1"), (98, "0")]);
    e
}

#[test]
fn hatch_spline_edges_with_or_without_fit_data() {
    // Before DXF 2010 a spline edge has no fit data, so a 97 right after it is the loop's own
    // count of source objects; from 2010 on it has a fit count, here 0, before that.
    let source = [(97, "1"), (330, "1F")];
    for fit in [&[][..], &[(97, "0")][..]] {
        let r = open(&entities(&spline_edged_hatch(fit, &source)), &points());
        let [hatch] = &r.document.layers[0].children().unwrap()[..] else { panic!("fit data {fit:?}: the hatch is lost") };
        let NodeKind::Compound { children, .. } = &hatch.kind else { panic!("{:?}", hatch.kind) };
        assert_eq!(children.len(), 2, "the outline and the hole, fit data {fit:?}");
        // The spline edge peaks three quarters of the way up its control polygon.
        let b = bounds(hatch);
        assert!((b.width() - 100.0).abs() < 1e-6 && (b.height() - 75.0).abs() < 1e-6, "{b:?}");
    }
    // Fit points after the count are still read (and ignored when there are control points).
    let fit = [(97, "2"), (11, "100"), (21, "0"), (11, "0"), (21, "0")];
    let r = open(&entities(&spline_edged_hatch(&fit, &source)), &points());
    assert_eq!(r.document.layers[0].children().unwrap().len(), 1);
}

#[test]
fn text_and_multiline_text() {
    let tables = [(0, "TABLE"), (2, "STYLE"), (0, "STYLE"), (2, "Notes"), (3, "DejaVuSans.ttf"), (0, "ENDTAB")];
    let e = [
        (0, "TEXT"),
        (10, "10"),
        (20, "10"),
        (40, "7"),
        (1, "Room %%c20"),
        (50, "90"),
        (7, "Notes"),
        (0, "MTEXT"),
        (10, "100"),
        (20, "100"),
        (40, "3.5"),
        (71, "2"),
        (3, "{\\fArial|b0;First}"),
        (1, "\\PSecond"),
    ];
    let doc = open(&drawing(&[], &tables, &[], &e), &points()).document;
    let [single, multi] = &leaves(&doc)[..] else { panic!() };
    let h = height(&doc);
    let t = text_of(single);
    assert_eq!(t.plain_text(), "Room ⌀20");
    let st = t.first_style();
    assert!((st.size * crate::cap_height(&st) - 7.0).abs() < 1e-9, "a 7-unit cap height is type with capitals 7 pt high: {}", st.size);
    assert_eq!(st.font_family, "DejaVuSans");
    // Turned a quarter counter-clockwise, its baseline starting at the insertion point.
    let origin = t.xf * Point::ZERO;
    assert!(origin.distance(Point::new(10.0, h - 10.0)) < 1e-9, "{origin:?}");
    let along = t.xf * Point::new(1.0, 0.0) - origin;
    assert!(along.x.abs() < 1e-9 && (along.y + 1.0).abs() < 1e-9, "{along:?}");
    let m = text_of(multi);
    assert_eq!(m.plain_text(), "First\nSecond");
    assert_eq!(m.para.justify, Justify::Center, "attached top centre");
    assert_eq!(m.first_style().font_family, "Arial");
    // Top attachment: the first baseline one cap height below the insertion point.
    let o = m.xf * Point::ZERO;
    assert!(o.distance(Point::new(100.0, h - 100.0 + 3.5)) < 1e-9, "{o:?}");
    let leading = m.first_style().leading.unwrap();
    assert!((leading - 3.5 * 5.0 / 3.0).abs() < 1e-9, "{leading}");
}

/// Text is set at the size at which the capitals of its font are as high as the drawing says,
/// measured on the outline of a capital of the default font.
#[test]
fn text_is_set_with_capitals_as_high_as_the_drawing_says() {
    let e = [(0, "TEXT"), (10, "10"), (20, "10"), (40, "7"), (1, "Gap")];
    let doc = open(&entities(&e), &points()).document;
    let [text] = &leaves(&doc)[..] else { panic!() };
    let st = text_of(text).first_style();
    assert_eq!(st.font_family, vectorcraft_doc::CharStyle::default().font_family);
    let capitals = crate::tests::capital_height(&st);
    assert!((capitals - 7.0).abs() < 0.07, "{capitals} at {} pt", st.size);
}

#[test]
fn multiline_text_wider_than_its_column_is_reported() {
    // Two words 3.5 high are over 10 wide: in a column as wide (41), in one of two columns (75, 48),
    // and in a block.
    let columns: &[(i32, &str)] = &[(75, "1"), (76, "2"), (48, "10"), (49, "5")];
    let none: &[(i32, &str)] = &[];
    for (width, columns, over) in [("10", none, true), ("500", none, false), ("0", none, false), ("500", columns, true)] {
        let mut e = vec![(0, "MTEXT"), (10, "100"), (20, "100"), (40, "3.5"), (41, width), (1, "First words")];
        e.extend(columns);
        let insert = [(0, "INSERT"), (2, "Note"), (10, "0"), (20, "0")];
        let mut block = vec![(0, "BLOCK"), (2, "Note"), (70, "0"), (10, "0"), (20, "0")];
        block.extend(&e);
        block.push((0, "ENDBLK"));
        for r in [open(&entities(&e), &points()), open(&drawing(&[], &[], &block, &insert), &points())] {
            assert_eq!(r.warnings.iter().any(|w| w.contains("its own line breaks")), over, "{width}, {columns:?}: {:?}", r.warnings);
        }
    }
}

#[test]
fn a_caret_line_feed_keeps_mtext_paragraphs_separate() {
    let e = [(0, "MTEXT"), (10, "0"), (20, "0"), (40, "3.5"), (1, "First^JSecond^J^JFourth")];
    let r = open(&entities(&e), &points());
    let nodes = leaves(&r.document);
    let [node] = &nodes[..] else { panic!("expected a single text object") };
    let NodeKind::Text(t) = &node.kind else { panic!("not text: {:?}", node.kind) };
    assert_eq!(t.plain_text(), "First\nSecond\n\nFourth");
}

/// An empty last paragraph takes a line: text attached by its middle or bottom starts as high as with words
/// in that line.
#[test]
fn an_empty_last_paragraph_counts_in_the_height_of_mtext() {
    let leading = 3.5 * 5.0 / 3.0;
    for (attach, up) in [("1", -3.5), ("4", (leading - 3.5) / 2.0), ("7", leading)] {
        for (words, want) in [("First^J", "First\n"), ("First^JSecond", "First\nSecond")] {
            let e = [(0, "MTEXT"), (10, "100"), (20, "100"), (40, "3.5"), (71, attach), (1, words)];
            let doc = open(&entities(&e), &points()).document;
            let [node] = &leaves(&doc)[..] else { panic!("expected a single text object") };
            let t = text_of(node);
            assert_eq!(t.plain_text(), want);
            let at = t.xf * Point::ZERO;
            assert!(at.distance(Point::new(100.0, height(&doc) - 100.0 - up)) < 1e-9, "{words}, attached at {attach}: {at:?}");
        }
    }
}

#[test]
fn multiline_text_with_a_tab_is_measured_at_its_own_size() {
    // At about 5 pt (capitals 3.5 high), the 36 pt tab stop alone exceeds 30 units. At 10 pt scaled
    // back by half, the stop would be at 18 units and leave room for the b.
    let e = [(0, "MTEXT"), (10, "0"), (20, "0"), (40, "3.5"), (41, "30"), (1, "a^Ib")];
    let r = open(&entities(&e), &points());
    assert!(r.warnings.iter().any(|w| w.contains("its own line breaks")), "{:?}", r.warnings);
}

#[test]
fn multiline_text_past_the_measuring_limit_is_reported() {
    // Texts of 1,000 bytes that fit their column: the fifth goes past the 4 KB that tests allow.
    let words = "word ".repeat(200);
    let one = [(0, "MTEXT"), (10, "0"), (20, "0"), (40, "1"), (41, "100000"), (1, words.as_str())];
    for (texts, over) in [(4, false), (5, true)] {
        let r = open(&entities(&one.repeat(texts)), &points());
        assert_eq!(leaves(&r.document).len(), texts);
        assert_eq!(r.warnings.iter().any(|w| w.contains("only 1 MB in all")), over, "{:?}", r.warnings);
        assert!(!r.warnings.iter().any(|w| w.contains("its own line breaks")), "{:?}", r.warnings);
    }
}

/// Where the first line's baseline starts and ends, in document coordinates.
fn baseline_ends(t: &TextObject) -> (Point, Point) {
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    let l = &layout.lines[0];
    (t.xf * Point::new(l.x0, l.baseline), t.xf * Point::new(l.x1, l.baseline))
}

#[test]
fn fit_and_aligned_text_span_their_two_points() {
    // Millimetres: red lines at x = 10 and 90, fit and aligned text between them, and the same
    // text left-justified for its natural size.
    let e = [
        (0, "LINE"),
        (62, "1"),
        (10, "10"),
        (20, "0"),
        (11, "10"),
        (21, "60"),
        (0, "LINE"),
        (62, "1"),
        (10, "90"),
        (20, "0"),
        (11, "90"),
        (21, "60"),
        (0, "TEXT"),
        (10, "10"),
        (20, "40"),
        (40, "5"),
        (1, "FIT BETWEEN"),
        (72, "5"),
        (11, "90"),
        (21, "40"),
        (0, "TEXT"),
        (10, "10"),
        (20, "10"),
        (40, "5"),
        (41, "0.8"),
        (1, "ALIGNED"),
        (72, "3"),
        (11, "90"),
        (21, "10"),
        (0, "TEXT"),
        (10, "10"),
        (20, "25"),
        (40, "5"),
        (1, "FIT BETWEEN"),
        (0, "TEXT"),
        (10, "10"),
        (20, "50"),
        (40, "5"),
        (41, "0.8"),
        (1, "ALIGNED"),
    ];
    let o = ImportOptions { center: false, ..ImportOptions::default() };
    let doc = open(&drawing(&[(9, "$INSUNITS"), (70, "4")], &[], &[], &e), &o).document;
    let [left, right, fit, aligned, fit_natural, aligned_natural] = &leaves(&doc)[..] else { panic!() };
    let (x10, x90) = (bounds(left).center().x, bounds(right).center().x);
    for n in [fit, aligned] {
        let (a, b) = baseline_ends(text_of(n));
        assert!((a.x - x10).abs() < 1e-3 && (b.x - x90).abs() < 1e-3, "{a:?} to {b:?}, not {x10} to {x90}");
        assert!((a.y - b.y).abs() < 1e-9, "level");
    }
    // Fit keeps its height and stretches across.
    let (st, natural) = (text_of(fit).first_style(), text_of(fit_natural).first_style());
    assert_eq!(st.size, natural.size);
    assert!(st.h_scale > 100.0, "{}", st.h_scale);
    // Aligned grows as a whole, its width factor kept.
    let (a, b) = baseline_ends(text_of(aligned_natural));
    let k = (x90 - x10) / (b.x - a.x);
    let (st, natural) = (text_of(aligned).first_style(), text_of(aligned_natural).first_style());
    assert!((st.size - natural.size * k).abs() < 1e-6 && k > 2.0, "{} vs {} × {k}", st.size, natural.size);
    assert!((st.h_scale - 80.0).abs() < 1e-9 && (natural.h_scale - 80.0).abs() < 1e-9);
}

#[test]
fn fit_and_aligned_text_without_a_second_point_keep_their_size() {
    for h in ["3", "5"] {
        let e = [
            (0, "TEXT"),
            (10, "10"),
            (20, "10"),
            (40, "7"),
            (1, "Gap"),
            (72, h),
            (0, "TEXT"),
            (10, "10"),
            (20, "30"),
            (40, "7"),
            (1, "Gap"),
            (72, h),
            (11, "10"),
            (21, "30"),
        ];
        let doc = open(&entities(&e), &points()).document;
        let top = height(&doc);
        for (n, y) in leaves(&doc).iter().zip([10.0, 30.0]) {
            let t = text_of(n);
            let st = t.first_style();
            assert!((st.size * crate::cap_height(&st) - 7.0).abs() < 1e-9 && st.h_scale == 100.0, "{} at {}%", st.size, st.h_scale);
            assert!((t.xf * Point::ZERO).distance(Point::new(10.0, top - y)) < 1e-9);
        }
    }
}

#[test]
fn fit_and_aligned_text_scale_within_limits() {
    // A span a billion units long and one a millionth of a unit long.
    let e = [
        (0, "TEXT"),
        (10, "0"),
        (20, "0"),
        (40, "7"),
        (1, "X"),
        (72, "5"),
        (11, "1e9"),
        (21, "0"),
        (0, "TEXT"),
        (10, "0"),
        (20, "10"),
        (40, "7"),
        (1, "X"),
        (72, "3"),
        (11, "1e-6"),
        (21, "10"),
    ];
    let doc = open(&entities(&e), &points()).document;
    let [fit, aligned] = &leaves(&doc)[..] else { panic!() };
    let st = text_of(fit).first_style();
    assert!((st.size * crate::cap_height(&st) - 7.0).abs() < 1e-9 && (st.h_scale - 10_000.0).abs() < 1e-6, "{} at {}%", st.size, st.h_scale);
    let st = text_of(aligned).first_style();
    assert!((st.size * crate::cap_height(&st) - 0.07).abs() < 1e-9 && st.h_scale == 100.0, "{} at {}%", st.size, st.h_scale);
}

#[test]
fn fit_attributes_span_their_two_points() {
    let inserts = [
        (0, "INSERT"),
        (66, "1"),
        (2, "Door"),
        (10, "0"),
        (20, "0"),
        (0, "ATTRIB"),
        (10, "10"),
        (20, "20"),
        (40, "7"),
        (1, "D-01"),
        (2, "TAG"),
        (70, "0"),
        (72, "5"),
        (74, "0"),
        (11, "90"),
        (21, "20"),
        (0, "SEQEND"),
    ];
    let doc = open(&with_door(DOOR_LINE, &inserts), &points()).document;
    let tag = leaves(&doc).into_iter().find(|n| matches!(n.kind, NodeKind::Text(_))).unwrap();
    let (a, b) = baseline_ends(text_of(&tag));
    assert!((a.x - 10.0).abs() < 1e-3 && (b.x - 90.0).abs() < 1e-3, "{a:?} to {b:?}");
    let st = text_of(&tag).first_style();
    assert!((st.size * crate::cap_height(&st) - 7.0).abs() < 1e-9, "capitals 7 units high: {}", st.size);
}

/// A block "Door" (base point 5, 5) holding `block_art`, and `inserts`.
fn with_door(block_art: &[(i32, &'static str)], inserts: &[(i32, &'static str)]) -> Vec<u8> {
    let mut blocks = vec![(0, "BLOCK"), (8, "0"), (2, "Door"), (70, "0"), (10, "5"), (20, "5"), (3, "Door")];
    blocks.extend_from_slice(block_art);
    blocks.push((0, "ENDBLK"));
    let tables = [(0, "TABLE"), (2, "LAYER"), (0, "LAYER"), (2, "Doors"), (70, "0"), (62, "5"), (6, "CONTINUOUS"), (0, "ENDTAB")];
    drawing(&[], &tables, &blocks, inserts)
}

/// A red line 10 units along x from the base point, on layer 0.
const DOOR_LINE: &[(i32, &str)] = &[(0, "LINE"), (8, "0"), (62, "1"), (10, "5"), (20, "5"), (11, "15"), (21, "5")];

#[test]
fn inserts_become_symbol_instances_with_their_transform() {
    let inserts = [(0, "INSERT"), (8, "Doors"), (2, "Door"), (10, "100"), (20, "50"), (41, "2"), (42, "3"), (50, "90")];
    let doc = open(&with_door(DOOR_LINE, &inserts), &points()).document;
    assert_eq!(doc.symbols.len(), 1);
    assert_eq!(doc.symbols[0].name, "Door");
    let [inst] = &leaves(&doc)[..] else { panic!() };
    let NodeKind::SymbolInstance { symbol, xf } = &inst.kind else { panic!("{:?}", inst.kind) };
    assert_eq!(symbol, "Door");
    assert_eq!(doc.layers[0].name.as_deref(), Some("Doors"));
    // Scaled 2 and turned a quarter: from the insertion point 20 units up.
    let art = &doc.symbols[0].art;
    let pts: Vec<Point> = path_points(art).iter().map(|p| *xf * *p).collect();
    let h = height(&doc);
    let (a, b) = (pts.first().unwrap(), pts.last().unwrap());
    assert!(a.distance(Point::new(100.0, h - 50.0)) < 1e-9, "{a:?}");
    assert!(b.distance(Point::new(100.0, h - 70.0)) < 1e-9, "{b:?}");
    assert_eq!(stroke_rgb(art), [255, 0, 0, 255], "the block's own colour");
}

#[test]
fn an_insert_is_measured_clicked_and_marqueed_by_its_blocks_art() {
    let inserts = [(0, "INSERT"), (8, "Doors"), (2, "Door"), (10, "100"), (20, "50"), (41, "2"), (42, "3"), (50, "90")];
    let doc = open(&with_door(DOOR_LINE, &inserts), &points()).document;
    let [inst] = &leaves(&doc)[..] else { panic!() };
    let h = height(&doc);
    // The line, 20 units up from the insertion point: a box with no width at x 100. The 20 × 20
    // square placed by the insert's transform would be a 60 × 40 box from x 70 to 130.
    let b = doc.bounds_of(&[inst.id], false).unwrap();
    assert!(close(b, Rect::new(100.0, h - 70.0, 100.0, h - 50.0), 1e-9), "{b:?}");
    // A click 25 pt right of the line, inside that square's box, selects nothing; one on the line
    // selects the insert.
    let hit = |x: f64| vectorcraft_doc::hit::hit_test(&doc, Point::new(x, h - 60.0), vectorcraft_doc::hit::HitOptions::default()).map(|h| h.leaf);
    assert_eq!(hit(125.0), None);
    assert_eq!(hit(100.0), Some(inst.id));
    // A marquee beside the line leaves it out; one across it takes it.
    let marquee = |r: Rect| vectorcraft_doc::hit::marquee(&doc, r, None, false);
    assert!(marquee(Rect::new(115.0, h - 65.0, 125.0, h - 55.0)).is_empty());
    assert_eq!(marquee(Rect::new(90.0, h - 62.0, 110.0, h - 58.0)), vec![inst.id]);
}

#[test]
fn by_block_colours_make_a_symbol_per_look() {
    // The block's line takes the insert's colour: red and green make two symbols; a third red
    // insert reuses the first.
    let by_block: &[(i32, &str)] = &[(0, "LINE"), (8, "0"), (62, "0"), (10, "5"), (20, "5"), (11, "15"), (21, "5")];
    let inserts = [
        (0, "INSERT"),
        (2, "Door"),
        (62, "1"),
        (10, "0"),
        (20, "0"),
        (0, "INSERT"),
        (2, "Door"),
        (62, "3"),
        (10, "50"),
        (20, "0"),
        (0, "INSERT"),
        (2, "Door"),
        (62, "1"),
        (10, "100"),
        (20, "0"),
    ];
    let doc = open(&with_door(by_block, &inserts), &points()).document;
    let names: Vec<&str> = doc.symbols.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["Door", "Door 2"]);
    assert_eq!(stroke_rgb(&doc.symbols[0].art), [255, 0, 0, 255]);
    assert_eq!(stroke_rgb(&doc.symbols[1].art), [0, 255, 0, 255]);
    assert_eq!(leaves(&doc).len(), 3);
    // Layer 0 art takes the insert's layer's colour.
    let on_zero: &[(i32, &str)] = &[(0, "LINE"), (8, "0"), (10, "5"), (20, "5"), (11, "15"), (21, "5")];
    let inserts = [(0, "INSERT"), (8, "Doors"), (2, "Door"), (10, "0"), (20, "0"), (0, "INSERT"), (8, "Doors"), (2, "Door"), (10, "40"), (20, "0")];
    let doc = open(&with_door(on_zero, &inserts), &points()).document;
    assert_eq!(doc.symbols.len(), 1);
    assert_eq!(stroke_rgb(&doc.symbols[0].art), [0, 0, 255, 255], "layer Doors is blue");
    // Art with its own colour shares one symbol, whatever the inserts' colours.
    let inserts = [(0, "INSERT"), (2, "Door"), (62, "1"), (10, "0"), (20, "0"), (0, "INSERT"), (2, "Door"), (62, "3"), (10, "40"), (20, "0")];
    let doc = open(&with_door(&[(0, "LINE"), (8, "Doors"), (62, "4"), (10, "5"), (20, "5"), (11, "15"), (21, "5")], &inserts), &points()).document;
    assert_eq!(doc.symbols.len(), 1);
}

/// The dash pattern and weight of the stroke of `n` (a path) or its first loop (a compound path).
fn dash_and_weight(n: &Node) -> (Vec<f64>, f64) {
    let n = match &n.kind {
        NodeKind::Path { .. } => n,
        _ => n.children().and_then(|c| c.first()).map(|c| &**c).unwrap_or_else(|| panic!("no path: {:?}", n.kind)),
    };
    let s = n.appearance.stroke().unwrap_or_else(|| panic!("no stroke: {:?}", n.appearance));
    (s.dash.as_ref().map(|d| d.pattern.clone()).unwrap_or_default(), s.width)
}

/// The strokes of `inst`'s symbol's art (and of the symbols it places): each path's dash
/// pattern and weight, in paint order.
fn instance_strokes(doc: &Document, inst: &Node) -> Vec<(Vec<f64>, f64)> {
    let NodeKind::SymbolInstance { symbol, .. } = &inst.kind else { panic!("{:?}", inst.kind) };
    let art = &doc.symbols.iter().find(|s| &s.name == symbol).unwrap().art;
    let mut out = vec![];
    let mut walk = vec![art.clone()];
    while let Some(n) = walk.pop() {
        match &n.kind {
            NodeKind::Path { .. } => out.push(dash_and_weight(&n)),
            NodeKind::SymbolInstance { .. } => out.extend(instance_strokes(doc, &n)),
            _ => walk.extend(n.children().into_iter().flatten().rev().cloned()),
        }
    }
    out
}

#[test]
fn scaled_inserts_scale_their_blocks_dashes_and_polyline_widths() {
    let tables = [(0, "TABLE"), (2, "LTYPE"), (0, "LTYPE"), (2, "DASHED"), (73, "2"), (40, "15"), (49, "10"), (49, "-5"), (0, "ENDTAB")];
    // "Mark": a dashed line with a 0.5 mm lineweight and a polyline 2 units wide. "Pair" places
    // "Mark" at scale 1, so the scale of an insert of "Pair" reaches it.
    let blocks = [
        (0, "BLOCK"),
        (8, "0"),
        (2, "Mark"),
        (70, "0"),
        (10, "0"),
        (20, "0"),
        (0, "LINE"),
        (8, "0"),
        (6, "DASHED"),
        (370, "50"),
        (10, "0"),
        (20, "0"),
        (11, "100"),
        (21, "0"),
        (0, "LWPOLYLINE"),
        (8, "0"),
        (90, "2"),
        (70, "0"),
        (43, "2"),
        (10, "0"),
        (20, "10"),
        (10, "100"),
        (20, "10"),
        (0, "ENDBLK"),
        (0, "BLOCK"),
        (8, "0"),
        (2, "Pair"),
        (70, "0"),
        (10, "0"),
        (20, "0"),
        (0, "INSERT"),
        (8, "0"),
        (2, "Mark"),
        (10, "0"),
        (20, "0"),
        (0, "ENDBLK"),
    ];
    let inserts = [
        (0, "INSERT"),
        (2, "Mark"),
        (10, "0"),
        (20, "0"),
        (0, "INSERT"),
        (2, "Mark"),
        (10, "0"),
        (20, "100"),
        (41, "10"),
        (42, "10"),
        (0, "INSERT"),
        (2, "Pair"),
        (10, "0"),
        (20, "300"),
        (41, "10"),
        (42, "10"),
        (0, "INSERT"),
        (2, "Mark"),
        (10, "0"),
        (20, "500"),
        (41, "10"),
        (42, "10"),
    ];
    let doc = open(&drawing(&[], &tables, &blocks, &inserts), &points()).document;
    let insts = leaves(&doc);
    let [one, ten, nested, ten_again] = &insts[..] else { panic!("{insts:?}") };
    let at_one = instance_strokes(&doc, one);
    let [(dash, lw), (no_dash, width)] = &at_one[..] else { panic!("{at_one:?}") };
    assert!(dash.len() >= 2 && no_dash.is_empty() && *width > 0.0, "{at_one:?}");
    // Instances leave the strokes in their art as they are, so the art carries the insert's scale.
    let tenfold: Vec<f64> = dash.iter().map(|v| v * 10.0).collect();
    for inst in [ten, nested] {
        let got = instance_strokes(&doc, inst);
        let [(d, w_lw), (_, w)] = &got[..] else { panic!("{got:?}") };
        assert_eq!(d.len(), tenfold.len());
        assert!(d.iter().zip(&tenfold).all(|(a, b)| (a - b).abs() < 1e-9), "dashes {d:?}, want {tenfold:?}");
        assert!((w - width * 10.0).abs() < 1e-9, "polyline width {w}, want {}", width * 10.0);
        assert!((w_lw - lw).abs() < 1e-12, "a lineweight is a physical width: {w_lw}, want {lw}");
    }
    // The copies still land where their inserts put them.
    let NodeKind::SymbolInstance { symbol, xf } = &ten.kind else { panic!() };
    let art = &doc.symbols.iter().find(|s| &s.name == symbol).unwrap().art;
    let line = art.children().and_then(|c| c.first()).unwrap();
    let end = *xf * *path_points(line).last().unwrap();
    assert!(end.distance(Point::new(1000.0, height(&doc) - 100.0)) < 1e-6, "{end:?}");
    // Inserts at one scale share a symbol.
    let symbol_of = |n: &Node| if let NodeKind::SymbolInstance { symbol, .. } = &n.kind { symbol.clone() } else { panic!() };
    assert_eq!(symbol_of(ten), symbol_of(ten_again));
    assert_ne!(symbol_of(one), symbol_of(ten));
}

/// A polyline's width and a linetype's dashes, scaled by `$LTSCALE`, come in within the range a
/// document takes.
#[test]
fn polyline_widths_and_dashes_are_kept_in_range() {
    let max = vectorcraft_doc::MAX_COORD;
    let tables = [(0, "TABLE"), (2, "LTYPE"), (0, "LTYPE"), (2, "DASHED"), (73, "2"), (40, "15"), (49, "10"), (49, "-5"), (0, "ENDTAB")];
    for (ltscale, width, dash, want) in [("2", "3", [20.0, 10.0], 3.0), ("1000000", "9000000", [max, max], max)] {
        let e = [
            (0, "LINE"),
            (6, "DASHED"),
            (10, "0"),
            (20, "0"),
            (11, "100"),
            (21, "0"),
            (0, "LWPOLYLINE"),
            (90, "2"),
            (70, "0"),
            (43, width),
            (10, "0"),
            (20, "10"),
            (10, "100"),
            (20, "10"),
        ];
        let doc = open(&drawing(&[(9, "$LTSCALE"), (40, ltscale)], &tables, &[], &e), &points()).document;
        let art = leaves(&doc);
        let [line, wide] = &art[..] else { panic!("{art:?}") };
        assert_eq!(dash_and_weight(line).0, dash);
        assert_eq!(dash_and_weight(wide), (vec![], want));
    }
}

#[test]
fn dashes_on_a_hidden_layer_leave_a_block_one_symbol_for_every_scale() {
    let tables = [
        (0, "TABLE"),
        (2, "LTYPE"),
        (0, "LTYPE"),
        (2, "DASHED"),
        (73, "2"),
        (40, "15"),
        (49, "10"),
        (49, "-5"),
        (0, "ENDTAB"),
        (0, "TABLE"),
        (2, "LAYER"),
        (0, "LAYER"),
        (2, "Off"),
        (70, "0"),
        (62, "-1"),
        (0, "ENDTAB"),
    ];
    // "Mark": a solid line, and a dashed line on a hidden layer, which is not drawn.
    let blocks = [
        (0, "BLOCK"),
        (8, "0"),
        (2, "Mark"),
        (70, "0"),
        (10, "0"),
        (20, "0"),
        (0, "LINE"),
        (8, "0"),
        (10, "0"),
        (20, "0"),
        (11, "100"),
        (21, "0"),
        (0, "LINE"),
        (8, "Off"),
        (6, "DASHED"),
        (10, "0"),
        (20, "10"),
        (11, "100"),
        (21, "10"),
        (0, "ENDBLK"),
    ];
    let inserts = [(0, "INSERT"), (2, "Mark"), (10, "0"), (20, "0"), (0, "INSERT"), (2, "Mark"), (10, "0"), (20, "100"), (41, "10"), (42, "10")];
    let doc = open(&drawing(&[], &tables, &blocks, &inserts), &points()).document;
    assert_eq!(leaves(&doc).len(), 2);
    assert_eq!(doc.symbols.len(), 1, "{:?}", doc.symbols.iter().map(|s| &s.name).collect::<Vec<_>>());
}

#[test]
fn a_dashed_pattern_hatch_leaves_a_block_one_symbol_for_every_scale() {
    let tables = [(0, "TABLE"), (2, "LTYPE"), (0, "LTYPE"), (2, "DASHED"), (73, "2"), (40, "15"), (49, "10"), (49, "-5"), (0, "ENDTAB")];
    // "Mark": a pattern hatch in a dashed linetype, whose lines are drawn without it.
    let mut blocks = vec![(0, "BLOCK"), (8, "0"), (2, "Mark"), (70, "0"), (10, "0"), (20, "0")];
    blocks.extend([
        (0, "HATCH"),
        (8, "0"),
        (6, "DASHED"),
        (10, "0"),
        (20, "0"),
        (30, "0"),
        (2, "ANSI31"),
        (70, "0"),
        (71, "0"),
        (91, "1"),
        (92, "2"),
        (72, "0"),
        (73, "1"),
        (93, "4"),
        (10, "0"),
        (20, "0"),
        (10, "100"),
        (20, "0"),
        (10, "100"),
        (20, "50"),
        (10, "0"),
        (20, "50"),
        (97, "0"),
        (75, "0"),
        (76, "1"),
        (78, "1"),
        (53, "0"),
        (43, "0"),
        (44, "5"),
        (45, "0"),
        (46, "10"),
        (79, "0"),
        (98, "0"),
        (0, "ENDBLK"),
    ]);
    let inserts = [(0, "INSERT"), (2, "Mark"), (10, "0"), (20, "0"), (0, "INSERT"), (2, "Mark"), (10, "0"), (20, "100"), (41, "10"), (42, "10")];
    let doc = open(&drawing(&[], &tables, &blocks, &inserts), &points()).document;
    assert_eq!(leaves(&doc).len(), 2);
    assert_eq!(doc.symbols.len(), 1, "{:?}", doc.symbols.iter().map(|s| &s.name).collect::<Vec<_>>());
}

#[test]
fn a_block_first_seen_at_the_nesting_limit_still_scales_its_dashes_when_placed_shallow() {
    let tables = [(0, "TABLE"), (2, "LTYPE"), (0, "LTYPE"), (2, "DASHED"), (73, "2"), (40, "15"), (49, "10"), (49, "-5"), (0, "ENDTAB")];
    // "Root" first places the anonymous block "*P" through a chain of anonymous blocks
    // *C1 > *C2 > ... deep enough that the scale check reaches "*P" but not "*D" inside it, then
    // places "*P" directly. "*P" has a solid line and places "*D", a dashed line. Anonymous
    // blocks are drawn as groups, so the direct placement draws "*D".
    let mut blocks: Vec<(i32, &'static str)> = vec![(0, "BLOCK"), (8, "0"), (2, "*D"), (70, "1"), (10, "0"), (20, "0")];
    blocks.extend([(0, "LINE"), (8, "0"), (6, "DASHED"), (10, "0"), (20, "0"), (11, "100"), (21, "0"), (0, "ENDBLK")]);
    blocks.extend([(0, "BLOCK"), (8, "0"), (2, "*P"), (70, "1"), (10, "0"), (20, "0")]);
    blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "10"), (11, "100"), (21, "10")]);
    blocks.extend([(0, "INSERT"), (8, "0"), (2, "*D"), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    let chain = 6;
    for i in 1..=chain {
        let name: &'static str = Box::leak(format!("*C{i}").into_boxed_str());
        let next: &'static str = if i == chain { "*P" } else { Box::leak(format!("*C{}", i + 1).into_boxed_str()) };
        blocks.extend([(0, "BLOCK"), (8, "0"), (2, name), (70, "1"), (10, "0"), (20, "0")]);
        blocks.extend([(0, "INSERT"), (8, "0"), (2, next), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    }
    blocks.extend([(0, "BLOCK"), (8, "0"), (2, "Root"), (70, "0"), (10, "0"), (20, "0")]);
    blocks.extend([(0, "INSERT"), (8, "0"), (2, "*C1"), (10, "0"), (20, "0")]);
    blocks.extend([(0, "INSERT"), (8, "0"), (2, "*P"), (10, "0"), (20, "200"), (0, "ENDBLK")]);
    let dashes = |scale: &'static str| {
        let top = [(0, "INSERT"), (2, "Root"), (10, "0"), (20, "0"), (41, scale), (42, scale)];
        let doc = open(&drawing(&[], &tables, &blocks, &top), &points()).document;
        let [root] = &leaves(&doc)[..] else { panic!("{:?}", leaves(&doc)) };
        instance_strokes(&doc, root).into_iter().map(|(d, _)| d).filter(|d| !d.is_empty()).collect::<Vec<_>>()
    };
    let (at_one, at_ten) = (dashes("1"), dashes("10"));
    assert!(!at_one.is_empty(), "the direct placement of Inner draws Dash");
    assert_eq!(at_one.len(), at_ten.len());
    for (one, ten) in at_one.iter().zip(&at_ten) {
        let want: Vec<f64> = one.iter().map(|v| v * 10.0).collect();
        assert_eq!(ten.len(), want.len());
        assert!(ten.iter().zip(&want).all(|(a, b)| (a - b).abs() < 1e-9), "dashes {ten:?}, want {want:?}");
    }
}

#[test]
fn repeated_inserts_of_a_block_past_the_nesting_limit_are_scale_checked_once() {
    // "Deep" nests a solid line ten blocks down, past the nesting limit, and the drawing places
    // it 1,000 times at one scale.
    let mut blocks: Vec<(i32, &'static str)> = vec![];
    for i in 1..=10 {
        let name: &'static str = Box::leak(format!("N{i}").into_boxed_str());
        let next: &'static str = Box::leak(format!("N{}", i + 1).into_boxed_str());
        blocks.extend([(0, "BLOCK"), (8, "0"), (2, name), (70, "0"), (10, "0"), (20, "0")]);
        blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "1"), (21, "0")]);
        blocks.extend([(0, "INSERT"), (8, "0"), (2, next), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    }
    blocks.extend([(0, "BLOCK"), (8, "0"), (2, "N11"), (70, "0"), (10, "0"), (20, "0")]);
    blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "1"), (21, "0"), (0, "ENDBLK")]);
    let mut top: Vec<(i32, &'static str)> = vec![];
    for _ in 0..1000 {
        top.extend([(0, "INSERT"), (2, "N1"), (10, "0"), (20, "0"), (41, "2"), (42, "2")]);
    }
    build::SCALED_LOOK_ITEMS.with(|n| n.set(0));
    let r = open(&drawing(&[], &[], &blocks, &top), &points());
    let looked = build::SCALED_LOOK_ITEMS.with(std::cell::Cell::get);
    assert_eq!(leaves(&r.document).len(), 1000);
    assert!(looked < 100, "{looked} items looked at");
}

#[test]
fn a_block_placed_too_deep_to_draw_its_dashes_shares_one_symbol_across_scales() {
    let tables = [(0, "TABLE"), (2, "LTYPE"), (0, "LTYPE"), (2, "DASHED"), (73, "2"), (40, "15"), (49, "10"), (49, "-5"), (0, "ENDTAB")];
    // "Mark" has a solid line and places a dashed line four blocks down (D1 > D2 > D3 > Dash).
    // The drawing places "Mark" directly at scale 2, where its dashes are drawn, then through
    // W1 > W2 > W3 > W4 at scales 2 and 3, where the dashes are past the nesting limit, then
    // directly again at scale 1.
    let mut blocks: Vec<(i32, &'static str)> = vec![(0, "BLOCK"), (8, "0"), (2, "Dash"), (70, "0"), (10, "0"), (20, "0")];
    blocks.extend([(0, "LINE"), (8, "0"), (6, "DASHED"), (10, "0"), (20, "0"), (11, "100"), (21, "0"), (0, "ENDBLK")]);
    let mut chain = |names: &[&'static str], last: &'static str| {
        for (i, name) in names.iter().enumerate() {
            let next = names.get(i + 1).copied().unwrap_or(last);
            blocks.extend([(0, "BLOCK"), (8, "0"), (2, *name), (70, "0"), (10, "0"), (20, "0")]);
            blocks.extend([(0, "INSERT"), (8, "0"), (2, next), (10, "0"), (20, "0"), (0, "ENDBLK")]);
        }
    };
    chain(&["D1", "D2", "D3"], "Dash");
    chain(&["W1", "W2", "W3", "W4"], "Mark");
    // Anonymous blocks are drawn into whatever places them, so each placement of "*A1" looks
    // "Mark" up again at depth 4.
    chain(&["*A1", "*A2", "*A3", "*A4"], "Mark");
    blocks.extend([(0, "BLOCK"), (8, "0"), (2, "Mark"), (70, "0"), (10, "0"), (20, "0")]);
    blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "10"), (11, "100"), (21, "10")]);
    blocks.extend([(0, "INSERT"), (8, "0"), (2, "D1"), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    let insert = |block: &'static str, scale: &'static str| [(0, "INSERT"), (2, block), (10, "0"), (20, "0"), (41, scale), (42, scale)];
    let top: Vec<(i32, &str)> = [insert("Mark", "2"), insert("W1", "2"), insert("W1", "3"), insert("Mark", "1")].concat();
    let doc = open(&drawing(&[], &tables, &blocks, &top), &points()).document;
    let names: Vec<&str> = doc.symbols.iter().map(|s| s.name.as_str()).collect();
    // The deep placements share one "W4" and one "Mark" whatever their scale; the direct ones
    // have a "Mark" each, drawn at their scale.
    assert_eq!(names.iter().filter(|n| n.starts_with("W4")).count(), 1, "{names:?}");
    assert_eq!(names.iter().filter(|n| n.starts_with("Mark")).count(), 3, "{names:?}");
    let insts = leaves(&doc);
    let [at_two, _, _, at_one] = &insts[..] else { panic!("{insts:?}") };
    for (inst, scale) in [(at_two, 2.0), (at_one, 1.0)] {
        let dashes: Vec<Vec<f64>> = instance_strokes(&doc, inst).into_iter().map(|(d, _)| d).filter(|d| !d.is_empty()).collect();
        assert_eq!(dashes.len(), 1, "the direct placement at scale {scale} draws its dashed line: {dashes:?}");
    }
    // Placements that alternate between the two depths look at the blocks once per depth.
    let top: Vec<(i32, &str)> = (0..500).flat_map(|_| [insert("Mark", "1"), insert("*A1", "2")]).flatten().collect();
    build::SCALED_LOOK_ITEMS.with(|n| n.set(0));
    let doc = open(&drawing(&[], &tables, &blocks, &top), &points()).document;
    let looked = build::SCALED_LOOK_ITEMS.with(std::cell::Cell::get);
    assert_eq!(leaves(&doc).len(), 1000);
    assert!(looked < 100, "{looked} items looked at");
}

#[test]
fn a_block_cut_off_by_the_nesting_limit_keeps_the_art_a_shallower_placement_draws() {
    let tables = [(0, "TABLE"), (2, "LTYPE"), (0, "LTYPE"), (2, "DASHED"), (73, "2"), (40, "15"), (49, "10"), (49, "-5"), (0, "ENDTAB")];
    // "S" has a solid line and places "D1", which has a solid line and places a dashed line. The
    // anonymous chain *B2 > ... > *B8 places "S" one level deeper than *B3 > ... > *B8 does: too
    // deep to draw "D1", where the shallower placement draws "D1" but not its dashed line.
    let mut blocks: Vec<(i32, &'static str)> = vec![(0, "BLOCK"), (8, "0"), (2, "Dash"), (70, "0"), (10, "0"), (20, "0")];
    blocks.extend([(0, "LINE"), (8, "0"), (6, "DASHED"), (10, "0"), (20, "0"), (11, "100"), (21, "0"), (0, "ENDBLK")]);
    blocks.extend([(0, "BLOCK"), (8, "0"), (2, "D1"), (70, "0"), (10, "0"), (20, "0")]);
    blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "20"), (11, "100"), (21, "20")]);
    blocks.extend([(0, "INSERT"), (8, "0"), (2, "Dash"), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    blocks.extend([(0, "BLOCK"), (8, "0"), (2, "S"), (70, "0"), (10, "0"), (20, "0")]);
    blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "10"), (11, "100"), (21, "10")]);
    blocks.extend([(0, "INSERT"), (8, "0"), (2, "D1"), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    let chain = 8;
    for i in 1..=chain {
        let name: &'static str = Box::leak(format!("*B{i}").into_boxed_str());
        let next: &'static str = if i == chain { "S" } else { Box::leak(format!("*B{}", i + 1).into_boxed_str()) };
        blocks.extend([(0, "BLOCK"), (8, "0"), (2, name), (70, "1"), (10, "0"), (20, "0")]);
        blocks.extend([(0, "INSERT"), (8, "0"), (2, next), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    }
    let insert = |block: &'static str| [(0, "INSERT"), (2, block), (10, "0"), (20, "0")];
    let top: Vec<(i32, &str)> = [insert("*B2"), insert("*B3")].concat();
    let doc = open(&drawing(&[], &tables, &blocks, &top), &points()).document;
    let names: Vec<&str> = doc.symbols.iter().map(|s| s.name.as_str()).collect();
    let insts = leaves(&doc);
    let [deep, shallow] = &insts[..] else { panic!("{names:?}: {insts:?}") };
    assert_eq!(instance_strokes(&doc, deep).len(), 1, "{names:?}: the deeper placement draws only the line of S");
    let strokes = instance_strokes(&doc, shallow);
    assert_eq!(strokes.len(), 2, "{names:?}: the shallower placement draws the lines of S and D1: {strokes:?}");
}

#[test]
fn a_dashed_block_cut_off_by_the_nesting_limit_keeps_its_art_for_a_shallow_placement_at_the_same_scale() {
    let tables = [(0, "TABLE"), (2, "LTYPE"), (0, "LTYPE"), (2, "DASHED"), (73, "2"), (40, "15"), (49, "10"), (49, "-5"), (0, "ENDTAB")];
    // "P" has a dashed line and places "C", which has a solid line. The anonymous chain
    // *B1 > ... > *B7 places "P" at scale 10 too deep to draw "C"; the drawing places "P" at
    // scale 1, the chain, then "P" at scale 10.
    let mut blocks: Vec<(i32, &'static str)> = vec![(0, "BLOCK"), (8, "0"), (2, "C"), (70, "0"), (10, "0"), (20, "0")];
    blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "10"), (11, "100"), (21, "10"), (0, "ENDBLK")]);
    blocks.extend([(0, "BLOCK"), (8, "0"), (2, "P"), (70, "0"), (10, "0"), (20, "0")]);
    blocks.extend([(0, "LINE"), (8, "0"), (6, "DASHED"), (10, "0"), (20, "0"), (11, "100"), (21, "0")]);
    blocks.extend([(0, "INSERT"), (8, "0"), (2, "C"), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    let chain = 7;
    for i in 1..=chain {
        let name: &'static str = Box::leak(format!("*B{i}").into_boxed_str());
        blocks.extend([(0, "BLOCK"), (8, "0"), (2, name), (70, "1"), (10, "0"), (20, "0")]);
        if i == chain {
            blocks.extend([(0, "INSERT"), (8, "0"), (2, "P"), (10, "0"), (20, "0"), (41, "10"), (42, "10"), (0, "ENDBLK")]);
        } else {
            let next: &'static str = Box::leak(format!("*B{}", i + 1).into_boxed_str());
            blocks.extend([(0, "INSERT"), (8, "0"), (2, next), (10, "0"), (20, "0"), (0, "ENDBLK")]);
        }
    }
    let top = [
        (0, "INSERT"),
        (2, "P"),
        (10, "0"),
        (20, "0"),
        (0, "INSERT"),
        (2, "*B1"),
        (10, "0"),
        (20, "200"),
        (0, "INSERT"),
        (2, "P"),
        (10, "0"),
        (20, "400"),
        (41, "10"),
        (42, "10"),
    ];
    let doc = open(&drawing(&[], &tables, &blocks, &top), &points()).document;
    let names: Vec<&str> = doc.symbols.iter().map(|s| s.name.as_str()).collect();
    let insts = leaves(&doc);
    let [first, deep, last] = &insts[..] else { panic!("{names:?}: {insts:?}") };
    assert_eq!(instance_strokes(&doc, first).len(), 2, "{names:?}");
    assert_eq!(instance_strokes(&doc, deep).len(), 1, "{names:?}: the deep placement draws only the dashed line");
    assert_eq!(instance_strokes(&doc, last).len(), 2, "{names:?}: the shallow placement at scale 10 draws the line of C");
}

#[test]
fn a_dashed_block_placed_inside_its_own_child_keeps_its_art_for_a_direct_placement_at_the_same_scale() {
    let tables = [(0, "TABLE"), (2, "LTYPE"), (0, "LTYPE"), (2, "DASHED"), (73, "2"), (40, "15"), (49, "10"), (49, "-5"), (0, "ENDTAB")];
    // "P" has a dashed line and places *A, which has a solid line and places "P". The drawing
    // places "P" at scale 1, *A at scale 10, then "P" at scale 10.
    let mut blocks: Vec<(i32, &'static str)> = vec![(0, "BLOCK"), (8, "0"), (2, "P"), (70, "0"), (10, "0"), (20, "0")];
    blocks.extend([(0, "LINE"), (8, "0"), (6, "DASHED"), (10, "0"), (20, "0"), (11, "100"), (21, "0")]);
    blocks.extend([(0, "INSERT"), (8, "0"), (2, "*A"), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    blocks.extend([(0, "BLOCK"), (8, "0"), (2, "*A"), (70, "1"), (10, "0"), (20, "0")]);
    blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "10"), (11, "100"), (21, "10")]);
    blocks.extend([(0, "INSERT"), (8, "0"), (2, "P"), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    let top = [
        (0, "INSERT"),
        (2, "P"),
        (10, "0"),
        (20, "0"),
        (0, "INSERT"),
        (2, "*A"),
        (10, "0"),
        (20, "200"),
        (41, "10"),
        (42, "10"),
        (0, "INSERT"),
        (2, "P"),
        (10, "0"),
        (20, "400"),
        (41, "10"),
        (42, "10"),
    ];
    let doc = open(&drawing(&[], &tables, &blocks, &top), &points()).document;
    let names: Vec<&str> = doc.symbols.iter().map(|s| s.name.as_str()).collect();
    let insts = leaves(&doc);
    let last = insts.last().unwrap_or_else(|| panic!("{names:?}"));
    assert_eq!(instance_strokes(&doc, last).len(), 2, "{names:?}: the direct placement at scale 10 draws the line of *A");
}

#[test]
fn a_block_whose_dashes_are_in_an_ancestor_shares_one_symbol_across_its_scales() {
    let tables = [(0, "TABLE"), (2, "LTYPE"), (0, "LTYPE"), (2, "DASHED"), (73, "2"), (40, "15"), (49, "10"), (49, "-5"), (0, "ENDTAB")];
    // "P" has a solid line and places "D"; "D" has a dashed line and places "P". The drawing
    // places "P", then "D" at scales 2 and 3, inside which "P" leaves out "D" and its dashes.
    let mut blocks: Vec<(i32, &'static str)> = vec![(0, "BLOCK"), (8, "0"), (2, "P"), (70, "0"), (10, "0"), (20, "0")];
    blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "10"), (11, "100"), (21, "10")]);
    blocks.extend([(0, "INSERT"), (8, "0"), (2, "D"), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    blocks.extend([(0, "BLOCK"), (8, "0"), (2, "D"), (70, "0"), (10, "0"), (20, "0")]);
    blocks.extend([(0, "LINE"), (8, "0"), (6, "DASHED"), (10, "0"), (20, "0"), (11, "100"), (21, "0")]);
    blocks.extend([(0, "INSERT"), (8, "0"), (2, "P"), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    let top = [
        (0, "INSERT"),
        (2, "P"),
        (10, "0"),
        (20, "0"),
        (0, "INSERT"),
        (2, "D"),
        (10, "0"),
        (20, "200"),
        (41, "2"),
        (42, "2"),
        (0, "INSERT"),
        (2, "D"),
        (10, "0"),
        (20, "400"),
        (41, "3"),
        (42, "3"),
    ];
    let doc = open(&drawing(&[], &tables, &blocks, &top), &points()).document;
    let names: Vec<&str> = doc.symbols.iter().map(|s| s.name.as_str()).collect();
    // One "P" placed directly, and one for its solid art inside "D" at either scale.
    assert_eq!(names.iter().filter(|n| n.starts_with('P')).count(), 2, "{names:?}");
}

#[test]
fn a_block_reaching_dashes_by_two_ancestors_in_turn_is_scale_checked_once_for_each() {
    let tables = [(0, "TABLE"), (2, "LTYPE"), (0, "LTYPE"), (2, "DASHED"), (73, "2"), (40, "15"), (49, "10"), (49, "-5"), (0, "ENDTAB")];
    // "P" has a solid line and places *A1 and *A2, each with a dashed line and an insert of "P".
    // Inside *A1, "P" reaches dashes only through *A2, and inside *A2 only through *A1. The drawing
    // places *A1 and *A2 in turn.
    let mut blocks: Vec<(i32, &'static str)> = vec![(0, "BLOCK"), (8, "0"), (2, "P"), (70, "0"), (10, "0"), (20, "0")];
    blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "10"), (11, "100"), (21, "10")]);
    blocks.extend([(0, "INSERT"), (8, "0"), (2, "*A1"), (10, "0"), (20, "0")]);
    blocks.extend([(0, "INSERT"), (8, "0"), (2, "*A2"), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    for a in ["*A1", "*A2"] {
        blocks.extend([(0, "BLOCK"), (8, "0"), (2, a), (70, "1"), (10, "0"), (20, "0")]);
        blocks.extend([(0, "LINE"), (8, "0"), (6, "DASHED"), (10, "0"), (20, "0"), (11, "100"), (21, "0")]);
        blocks.extend([(0, "INSERT"), (8, "0"), (2, "P"), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    }
    let insert = |block: &'static str| [(0, "INSERT"), (2, block), (10, "0"), (20, "0")];
    let top: Vec<(i32, &str)> = (0..500).flat_map(|_| [insert("*A1"), insert("*A2")]).flatten().collect();
    build::SCALED_LOOK_ITEMS.with(|n| n.set(0));
    let r = open(&drawing(&[], &tables, &blocks, &top), &points());
    let looked = build::SCALED_LOOK_ITEMS.with(std::cell::Cell::get);
    assert!(looked < 100, "{looked} items looked at");
    assert!(!r.warnings.iter().any(|w| w.contains("too much work")), "{:?}", r.warnings);
}

#[test]
fn blocks_placing_each_other_share_one_symbol_shallow_and_near_the_nesting_limit() {
    // "A" and "B" each have a solid line and place each other. The drawing places "B", then "A",
    // then the anonymous chain *C1 > ... > *C6, which places "A" six levels deep: "A" and "B"
    // still draw there, and the copy of "A" inside "B" is left out in both placements.
    let mut blocks: Vec<(i32, &'static str)> = vec![];
    for (name, other) in [("A", "B"), ("B", "A")] {
        blocks.extend([(0, "BLOCK"), (8, "0"), (2, name), (70, "0"), (10, "0"), (20, "0")]);
        blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "100"), (21, "0")]);
        blocks.extend([(0, "INSERT"), (8, "0"), (2, other), (10, "0"), (20, "10"), (0, "ENDBLK")]);
    }
    let chain = 6;
    for i in 1..=chain {
        let name: &'static str = Box::leak(format!("*C{i}").into_boxed_str());
        let next: &'static str = if i == chain { "A" } else { Box::leak(format!("*C{}", i + 1).into_boxed_str()) };
        blocks.extend([(0, "BLOCK"), (8, "0"), (2, name), (70, "1"), (10, "0"), (20, "0")]);
        blocks.extend([(0, "INSERT"), (8, "0"), (2, next), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    }
    let insert = |block: &'static str| [(0, "INSERT"), (2, block), (10, "0"), (20, "0")];
    let top: Vec<(i32, &str)> = [insert("B"), insert("A"), insert("*C1")].concat();
    let doc = open(&drawing(&[], &[], &blocks, &top), &points()).document;
    let names: Vec<&str> = doc.symbols.iter().map(|s| s.name.as_str()).collect();
    // One "A" inside "B", which leaves out "B", and one for both placements of "A" itself.
    assert_eq!(names.iter().filter(|n| n.starts_with('A')).count(), 2, "{names:?}");
}

#[test]
fn a_block_placed_at_the_nesting_limit_first_leaves_its_partner_one_symbol() {
    // "A" and "B" each have a solid line and place each other. The anonymous chain *D1 > ... > *D7
    // places "A" seven levels deep, where it draws only its line; *C1 > ... > *C6 places "B" six
    // levels deep, where "B" draws "A", which leaves out "B". The drawing places the two chains,
    // then "B", which draws the same art.
    let mut blocks: Vec<(i32, &'static str)> = vec![];
    for (name, other) in [("A", "B"), ("B", "A")] {
        blocks.extend([(0, "BLOCK"), (8, "0"), (2, name), (70, "0"), (10, "0"), (20, "0")]);
        blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "100"), (21, "0")]);
        blocks.extend([(0, "INSERT"), (8, "0"), (2, other), (10, "0"), (20, "10"), (0, "ENDBLK")]);
    }
    for (prefix, chain, target) in [("D", 7, "A"), ("C", 6, "B")] {
        for i in 1..=chain {
            let name: &'static str = Box::leak(format!("*{prefix}{i}").into_boxed_str());
            let next: &'static str = if i == chain { target } else { Box::leak(format!("*{prefix}{}", i + 1).into_boxed_str()) };
            blocks.extend([(0, "BLOCK"), (8, "0"), (2, name), (70, "1"), (10, "0"), (20, "0")]);
            blocks.extend([(0, "INSERT"), (8, "0"), (2, next), (10, "0"), (20, "0"), (0, "ENDBLK")]);
        }
    }
    let insert = |block: &'static str| [(0, "INSERT"), (2, block), (10, "0"), (20, "0")];
    let top: Vec<(i32, &str)> = [insert("*D1"), insert("*C1"), insert("B")].concat();
    let doc = open(&drawing(&[], &[], &blocks, &top), &points()).document;
    let names: Vec<&str> = doc.symbols.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names.iter().filter(|n| n.starts_with('B')).count(), 1, "{names:?}");
}

#[test]
fn a_block_placing_its_anonymous_parent_shares_one_symbol_at_the_nesting_limit() {
    // "P" has a solid line and places *A; *A places "P". Inside *A, "P" leaves out *A at any
    // depth. The drawing places *A, then the chain *C1 > ... > *C6, which places *A six levels
    // deep, so "P" is seven levels deep there.
    let mut blocks: Vec<(i32, &'static str)> = vec![(0, "BLOCK"), (8, "0"), (2, "P"), (70, "0"), (10, "0"), (20, "0")];
    blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "100"), (21, "0")]);
    blocks.extend([(0, "INSERT"), (8, "0"), (2, "*A"), (10, "0"), (20, "10"), (0, "ENDBLK")]);
    blocks.extend([(0, "BLOCK"), (8, "0"), (2, "*A"), (70, "1"), (10, "0"), (20, "0")]);
    blocks.extend([(0, "INSERT"), (8, "0"), (2, "P"), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    let chain = 6;
    for i in 1..=chain {
        let name: &'static str = Box::leak(format!("*C{i}").into_boxed_str());
        let next: &'static str = if i == chain { "*A" } else { Box::leak(format!("*C{}", i + 1).into_boxed_str()) };
        blocks.extend([(0, "BLOCK"), (8, "0"), (2, name), (70, "1"), (10, "0"), (20, "0")]);
        blocks.extend([(0, "INSERT"), (8, "0"), (2, next), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    }
    let insert = |block: &'static str| [(0, "INSERT"), (2, block), (10, "0"), (20, "0")];
    let top: Vec<(i32, &str)> = [insert("*A"), insert("*C1")].concat();
    let doc = open(&drawing(&[], &[], &blocks, &top), &points()).document;
    let names: Vec<&str> = doc.symbols.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(leaves(&doc).len(), 2, "{names:?}");
    assert_eq!(names, ["P"]);
}

#[test]
fn a_block_reaching_other_ancestors_only_through_a_left_out_one_shares_one_symbol() {
    // "O" places "W1" and "W2", each of which places "P"; "P" has a solid line and places "O".
    // Inside either wrapper, "P" leaves out "O", and with it the other wrapper.
    let mut blocks: Vec<(i32, &'static str)> = vec![(0, "BLOCK"), (8, "0"), (2, "O"), (70, "0"), (10, "0"), (20, "0")];
    blocks.extend([(0, "INSERT"), (8, "0"), (2, "W1"), (10, "0"), (20, "0")]);
    blocks.extend([(0, "INSERT"), (8, "0"), (2, "W2"), (10, "0"), (20, "100"), (0, "ENDBLK")]);
    for w in ["W1", "W2"] {
        blocks.extend([(0, "BLOCK"), (8, "0"), (2, w), (70, "0"), (10, "0"), (20, "0")]);
        blocks.extend([(0, "INSERT"), (8, "0"), (2, "P"), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    }
    blocks.extend([(0, "BLOCK"), (8, "0"), (2, "P"), (70, "0"), (10, "0"), (20, "0")]);
    blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "100"), (21, "0")]);
    blocks.extend([(0, "INSERT"), (8, "0"), (2, "O"), (10, "0"), (20, "10"), (0, "ENDBLK")]);
    let top = [(0, "INSERT"), (2, "O"), (10, "0"), (20, "0")];
    let doc = open(&drawing(&[], &[], &blocks, &top), &points()).document;
    let names: Vec<&str> = doc.symbols.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names.iter().filter(|n| n.starts_with('P')).count(), 1, "{names:?}");
}

#[test]
fn a_block_placing_its_ancestors_only_on_a_hidden_layer_shares_one_symbol_under_each() {
    let tables = [(0, "TABLE"), (2, "LAYER"), (0, "LAYER"), (2, "Off"), (70, "0"), (62, "-1"), (0, "ENDTAB")];
    // "P" has a solid line and places "W1" and "W2" on a hidden layer; "W1" and "W2" each place
    // "P". The drawing places "W1" and "W2".
    let mut blocks: Vec<(i32, &'static str)> = vec![(0, "BLOCK"), (8, "0"), (2, "P"), (70, "0"), (10, "0"), (20, "0")];
    blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "100"), (21, "0")]);
    blocks.extend([(0, "INSERT"), (8, "Off"), (2, "W1"), (10, "0"), (20, "0")]);
    blocks.extend([(0, "INSERT"), (8, "Off"), (2, "W2"), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    for w in ["W1", "W2"] {
        blocks.extend([(0, "BLOCK"), (8, "0"), (2, w), (70, "0"), (10, "0"), (20, "0")]);
        blocks.extend([(0, "INSERT"), (8, "0"), (2, "P"), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    }
    let top = [(0, "INSERT"), (2, "W1"), (10, "0"), (20, "0"), (0, "INSERT"), (2, "W2"), (10, "0"), (20, "200")];
    let doc = open(&drawing(&[], &tables, &blocks, &top), &points()).document;
    let names: Vec<&str> = doc.symbols.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names.iter().filter(|n| n.starts_with('P')).count(), 1, "{names:?}");
}

#[test]
fn an_anonymous_block_is_scale_checked_with_the_layer_it_is_drawn_on() {
    let tables = [
        (0, "TABLE"),
        (2, "LTYPE"),
        (0, "LTYPE"),
        (2, "DASHED"),
        (73, "2"),
        (40, "15"),
        (49, "10"),
        (49, "-5"),
        (0, "ENDTAB"),
        (0, "TABLE"),
        (2, "LAYER"),
        (0, "LAYER"),
        (2, "Dashy"),
        (70, "0"),
        (62, "7"),
        (6, "DASHED"),
        (0, "ENDTAB"),
    ];
    // *D has a line on layer 0 in the layer's linetype. *P places *D on layer 0 with its own
    // color, lineweight and linetype, so *P alone does not look like it follows its insert.
    // "N" places *P on "Dashy", whose linetype *D's line takes. "M" places *P too, and the chain
    // *B1 > ... > *B6 places "M" where *D is past the nesting limit. The drawing places the
    // chain, then "N" at scales 1 and 10.
    let mut blocks: Vec<(i32, &'static str)> = vec![(0, "BLOCK"), (8, "0"), (2, "*D"), (70, "1"), (10, "0"), (20, "0")];
    blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "100"), (21, "0"), (0, "ENDBLK")]);
    blocks.extend([(0, "BLOCK"), (8, "0"), (2, "*P"), (70, "1"), (10, "0"), (20, "0")]);
    blocks.extend([(0, "INSERT"), (8, "0"), (6, "CONTINUOUS"), (62, "1"), (370, "25"), (2, "*D"), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    blocks.extend([(0, "BLOCK"), (8, "0"), (2, "N"), (70, "0"), (10, "0"), (20, "0")]);
    blocks.extend([(0, "INSERT"), (8, "Dashy"), (2, "*P"), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    blocks.extend([(0, "BLOCK"), (8, "0"), (2, "M"), (70, "0"), (10, "0"), (20, "0")]);
    blocks.extend([(0, "INSERT"), (8, "0"), (2, "*P"), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    let chain = 6;
    for i in 1..=chain {
        let name: &'static str = Box::leak(format!("*B{i}").into_boxed_str());
        let next: &'static str = if i == chain { "M" } else { Box::leak(format!("*B{}", i + 1).into_boxed_str()) };
        blocks.extend([(0, "BLOCK"), (8, "0"), (2, name), (70, "1"), (10, "0"), (20, "0")]);
        blocks.extend([(0, "INSERT"), (8, "0"), (2, next), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    }
    let top = [
        (0, "INSERT"),
        (2, "*B1"),
        (10, "0"),
        (20, "0"),
        (0, "INSERT"),
        (2, "N"),
        (10, "0"),
        (20, "200"),
        (0, "INSERT"),
        (2, "N"),
        (10, "0"),
        (20, "400"),
        (41, "10"),
        (42, "10"),
    ];
    let doc = open(&drawing(&[], &tables, &blocks, &top), &points()).document;
    let names: Vec<&str> = doc.symbols.iter().map(|s| s.name.as_str()).collect();
    let insts = leaves(&doc);
    let [.., one, ten] = &insts[..] else { panic!("{names:?}: {insts:?}") };
    let dashes = |n: &Node| instance_strokes(&doc, n).first().map(|s| s.0.clone()).unwrap_or_default();
    let (a, b) = (dashes(one), dashes(ten));
    assert!(!a.is_empty(), "{names:?}: N draws *D's line dashed");
    assert_eq!(b, a.iter().map(|v| v * 10.0).collect::<Vec<_>>(), "{names:?}: N at scale 10 scales its dashes");
}

#[test]
fn a_block_left_out_inside_itself_does_not_fix_the_scale_of_another_placement() {
    let tables = [(0, "TABLE"), (2, "LTYPE"), (0, "LTYPE"), (2, "DASHED"), (73, "2"), (40, "15"), (49, "10"), (49, "-5"), (0, "ENDTAB")];
    // "D" places "P" and has a dashed line; "P" has a solid line and places "D". Placed from "D",
    // the scan of "P" leaves "D" out; placed from "W", "P" draws "D" and its dashes.
    let blocks = [
        (0, "BLOCK"),
        (8, "0"),
        (2, "D"),
        (70, "0"),
        (10, "0"),
        (20, "0"),
        (0, "INSERT"),
        (8, "0"),
        (2, "P"),
        (10, "0"),
        (20, "0"),
        (0, "LINE"),
        (8, "0"),
        (6, "DASHED"),
        (10, "0"),
        (20, "0"),
        (11, "100"),
        (21, "0"),
        (0, "ENDBLK"),
        (0, "BLOCK"),
        (8, "0"),
        (2, "P"),
        (70, "0"),
        (10, "0"),
        (20, "0"),
        (0, "LINE"),
        (8, "0"),
        (10, "0"),
        (20, "10"),
        (11, "100"),
        (21, "10"),
        (0, "INSERT"),
        (8, "0"),
        (2, "D"),
        (10, "0"),
        (20, "0"),
        (0, "ENDBLK"),
        (0, "BLOCK"),
        (8, "0"),
        (2, "W"),
        (70, "0"),
        (10, "0"),
        (20, "0"),
        (0, "INSERT"),
        (8, "0"),
        (2, "P"),
        (10, "0"),
        (20, "0"),
        (0, "ENDBLK"),
    ];
    let dashes = |top: &[(i32, &'static str)]| {
        let doc = open(&drawing(&[], &tables, &blocks, top), &points()).document;
        let insts = leaves(&doc);
        let last = insts.last().unwrap_or_else(|| panic!("nothing placed"));
        instance_strokes(&doc, last).into_iter().map(|(d, _)| d).filter(|d| !d.is_empty()).collect::<Vec<_>>()
    };
    let w = |scale: &'static str| [(0, "INSERT"), (2, "W"), (10, "0"), (20, "0"), (41, scale), (42, scale)];
    let d_first = [(0, "INSERT"), (2, "D"), (10, "0"), (20, "500")];
    let at_one = dashes(&w("1"));
    let at_ten = dashes(&[&d_first[..], &w("10")[..]].concat());
    assert!(!at_one.is_empty() && at_one.len() == at_ten.len(), "{at_one:?} and {at_ten:?}");
    for (one, ten) in at_one.iter().zip(&at_ten) {
        let want: Vec<f64> = one.iter().map(|v| v * 10.0).collect();
        assert!(ten.len() == want.len() && ten.iter().zip(&want).all(|(a, b)| (a - b).abs() < 1e-9), "dashes {ten:?}, want {want:?}");
    }
}

#[test]
fn repeated_inserts_of_a_block_inside_itself_are_scale_checked_once() {
    // "Loop" has 1,000 solid lines and places itself; the drawing places it 1,000 times.
    let mut blocks: Vec<(i32, &'static str)> = vec![(0, "BLOCK"), (8, "0"), (2, "Loop"), (70, "0"), (10, "0"), (20, "0")];
    for _ in 0..1000 {
        blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "1"), (21, "0")]);
    }
    blocks.extend([(0, "INSERT"), (8, "0"), (2, "Loop"), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    let top: Vec<(i32, &str)> = (0..1000).flat_map(|_| [(0, "INSERT"), (2, "Loop"), (10, "0"), (20, "0")]).collect();
    build::SCALED_LOOK_ITEMS.with(|n| n.set(0));
    let r = open(&drawing(&[], &[], &blocks, &top), &points());
    let looked = build::SCALED_LOOK_ITEMS.with(std::cell::Cell::get);
    assert!(looked < 10_000, "{looked} items looked at");
    assert!(!r.warnings.iter().any(|w| w.contains("too much work")), "{:?}", r.warnings);
}

#[test]
fn a_block_inside_itself_placed_by_many_anonymous_blocks_is_scale_checked_once() {
    // "Loop" has 1,000 solid lines and places itself; 1,000 anonymous blocks each place "Loop",
    // and the drawing places each of them.
    let mut blocks: Vec<(i32, &'static str)> = vec![(0, "BLOCK"), (8, "0"), (2, "Loop"), (70, "0"), (10, "0"), (20, "0")];
    for _ in 0..1000 {
        blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "1"), (21, "0")]);
    }
    blocks.extend([(0, "INSERT"), (8, "0"), (2, "Loop"), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    let mut top: Vec<(i32, &'static str)> = vec![];
    for i in 0..1000 {
        let name: &'static str = Box::leak(format!("*H{i}").into_boxed_str());
        blocks.extend([(0, "BLOCK"), (8, "0"), (2, name), (70, "1"), (10, "0"), (20, "0")]);
        blocks.extend([(0, "INSERT"), (8, "0"), (2, "Loop"), (10, "0"), (20, "0"), (0, "ENDBLK")]);
        top.extend([(0, "INSERT"), (2, name), (10, "0"), (20, "0")]);
    }
    build::SCALED_LOOK_ITEMS.with(|n| n.set(0));
    let r = open(&drawing(&[], &[], &blocks, &top), &points());
    let looked = build::SCALED_LOOK_ITEMS.with(std::cell::Cell::get);
    assert!(looked < 10_000, "{looked} items looked at");
    assert!(!r.warnings.iter().any(|w| w.contains("too much work")), "{:?}", r.warnings);
}

#[test]
fn reusing_the_scale_check_of_a_block_inside_itself_again_and_again_stays_within_the_work_budget() {
    // C0 places C1 to C99, and each of them places C0; "P" places C0 20,000 times. Only the first
    // reuse of C0's check passes on the 100 blocks it went into.
    let mut blocks: Vec<(i32, &'static str)> = vec![(0, "BLOCK"), (8, "0"), (2, "C0"), (70, "0"), (10, "0"), (20, "0")];
    let names: Vec<&'static str> = (1..100).map(|i| &*Box::leak(format!("C{i}").into_boxed_str())).collect();
    for name in &names {
        blocks.extend([(0, "INSERT"), (8, "0"), (2, *name), (10, "0"), (20, "0")]);
    }
    blocks.push((0, "ENDBLK"));
    for name in &names {
        blocks.extend([(0, "BLOCK"), (8, "0"), (2, *name), (70, "0"), (10, "0"), (20, "0")]);
        blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "1"), (21, "0")]);
        blocks.extend([(0, "INSERT"), (8, "0"), (2, "C0"), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    }
    blocks.extend([(0, "BLOCK"), (8, "0"), (2, "P"), (70, "0"), (10, "0"), (20, "0")]);
    for _ in 0..20_000 {
        blocks.extend([(0, "INSERT"), (8, "0"), (2, "C0"), (10, "0"), (20, "0")]);
    }
    blocks.push((0, "ENDBLK"));
    let r = open(&drawing(&[], &[], &blocks, &[(0, "INSERT"), (2, "P"), (10, "0"), (20, "0")]), &points());
    assert!(!r.warnings.iter().any(|w| w.contains("too much work")), "{:?}", r.warnings);
}

#[test]
fn reusing_two_scale_checks_in_turn_stays_within_the_work_budget() {
    // A0 places A1 to A99 and B0 places B1 to B99, and each of those places its own 0 block.
    // "P" places A0 and B0 in turn, 10,000 times each.
    let mut blocks: Vec<(i32, &'static str)> = vec![];
    for family in ["A", "B"] {
        let head: &'static str = Box::leak(format!("{family}0").into_boxed_str());
        let names: Vec<&'static str> = (1..100).map(|i| &*Box::leak(format!("{family}{i}").into_boxed_str())).collect();
        blocks.extend([(0, "BLOCK"), (8, "0"), (2, head), (70, "0"), (10, "0"), (20, "0")]);
        for name in &names {
            blocks.extend([(0, "INSERT"), (8, "0"), (2, *name), (10, "0"), (20, "0")]);
        }
        blocks.push((0, "ENDBLK"));
        for name in &names {
            blocks.extend([(0, "BLOCK"), (8, "0"), (2, *name), (70, "0"), (10, "0"), (20, "0")]);
            blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "1"), (21, "0")]);
            blocks.extend([(0, "INSERT"), (8, "0"), (2, head), (10, "0"), (20, "0"), (0, "ENDBLK")]);
        }
    }
    blocks.extend([(0, "BLOCK"), (8, "0"), (2, "P"), (70, "0"), (10, "0"), (20, "0")]);
    for _ in 0..10_000 {
        blocks.extend([(0, "INSERT"), (8, "0"), (2, "A0"), (10, "0"), (20, "0"), (0, "INSERT"), (8, "0"), (2, "B0"), (10, "0"), (20, "0")]);
    }
    blocks.push((0, "ENDBLK"));
    build::SCAN_TRAIL_MOST.with(|n| n.set(0));
    let r = open(&drawing(&[], &[], &blocks, &[(0, "INSERT"), (2, "P"), (10, "0"), (20, "0")]), &points());
    let most = build::SCAN_TRAIL_MOST.with(std::cell::Cell::get);
    assert!(!r.warnings.iter().any(|w| w.contains("too much work")), "{:?}", r.warnings);
    assert!(most < 1000, "the scan trail held {most} steps");
}

#[test]
fn a_block_inside_itself_at_the_nesting_limit_shares_its_symbol() {
    // "Loop" has a solid line and places itself. The anonymous chain *Y1 > ... > *Y7 places it
    // where its copy inside itself would also be past the nesting limit; the drawing places the
    // chain and "Loop" directly.
    let mut blocks: Vec<(i32, &'static str)> = vec![(0, "BLOCK"), (8, "0"), (2, "Loop"), (70, "0"), (10, "0"), (20, "0")];
    blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "10"), (21, "0")]);
    blocks.extend([(0, "INSERT"), (8, "0"), (2, "Loop"), (10, "20"), (20, "0"), (0, "ENDBLK")]);
    let chain = 7;
    for i in 1..=chain {
        let name: &'static str = Box::leak(format!("*Y{i}").into_boxed_str());
        let next: &'static str = if i == chain { "Loop" } else { Box::leak(format!("*Y{}", i + 1).into_boxed_str()) };
        blocks.extend([(0, "BLOCK"), (8, "0"), (2, name), (70, "1"), (10, "0"), (20, "0")]);
        blocks.extend([(0, "INSERT"), (8, "0"), (2, next), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    }
    let top = [(0, "INSERT"), (2, "*Y1"), (10, "0"), (20, "0"), (0, "INSERT"), (2, "Loop"), (10, "0"), (20, "100")];
    let doc = open(&drawing(&[], &[], &blocks, &top), &points()).document;
    let names: Vec<&str> = doc.symbols.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(leaves(&doc).len(), 2, "{names:?}");
    assert_eq!(names, ["Loop"]);
}

#[test]
fn reusing_the_scale_check_of_a_block_inside_itself_keeps_one_reference_to_it() {
    // C0 places C1 to C99, and each of them places C0; "P" places C0 2,000 times.
    let mut blocks: Vec<(i32, &'static str)> = vec![(0, "BLOCK"), (8, "0"), (2, "C0"), (70, "0"), (10, "0"), (20, "0")];
    let names: Vec<&'static str> = (1..100).map(|i| &*Box::leak(format!("C{i}").into_boxed_str())).collect();
    for name in &names {
        blocks.extend([(0, "INSERT"), (8, "0"), (2, *name), (10, "0"), (20, "0")]);
    }
    blocks.push((0, "ENDBLK"));
    for name in &names {
        blocks.extend([(0, "BLOCK"), (8, "0"), (2, *name), (70, "0"), (10, "0"), (20, "0")]);
        blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "1"), (21, "0")]);
        blocks.extend([(0, "INSERT"), (8, "0"), (2, "C0"), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    }
    blocks.extend([(0, "BLOCK"), (8, "0"), (2, "P"), (70, "0"), (10, "0"), (20, "0")]);
    for _ in 0..2000 {
        blocks.extend([(0, "INSERT"), (8, "0"), (2, "C0"), (10, "0"), (20, "0")]);
    }
    blocks.push((0, "ENDBLK"));
    build::SCAN_TRAIL_MOST.with(|n| n.set(0));
    open(&drawing(&[], &[], &blocks, &[(0, "INSERT"), (2, "P"), (10, "0"), (20, "0")]), &points());
    let most = build::SCAN_TRAIL_MOST.with(std::cell::Cell::get);
    assert!(most < 1000, "the scan trail held {most} steps");
}

#[test]
fn placing_a_block_inside_itself_many_times_stays_within_the_work_budget() {
    // C0 places C1 to C99, and each of them places C0; the drawing places C0 20,000 times.
    let mut blocks: Vec<(i32, &'static str)> = vec![(0, "BLOCK"), (8, "0"), (2, "C0"), (70, "0"), (10, "0"), (20, "0")];
    let names: Vec<&'static str> = (1..100).map(|i| &*Box::leak(format!("C{i}").into_boxed_str())).collect();
    for name in &names {
        blocks.extend([(0, "INSERT"), (8, "0"), (2, *name), (10, "0"), (20, "0")]);
    }
    blocks.push((0, "ENDBLK"));
    for name in &names {
        blocks.extend([(0, "BLOCK"), (8, "0"), (2, *name), (70, "0"), (10, "0"), (20, "0")]);
        blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "1"), (21, "0")]);
        blocks.extend([(0, "INSERT"), (8, "0"), (2, "C0"), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    }
    let top: Vec<(i32, &str)> = (0..20_000).flat_map(|_| [(0, "INSERT"), (2, "C0"), (10, "0"), (20, "0")]).collect();
    let r = open(&drawing(&[], &[], &blocks, &top), &points());
    assert!(!r.warnings.iter().any(|w| w.contains("too much work")), "{:?}", r.warnings);
    let c0 = r.document.symbols.iter().filter(|s| s.name.starts_with("C0")).count();
    assert_eq!(c0, 1, "every placement of C0 shares one symbol");
}

#[test]
fn few_scale_checks_are_kept_for_a_block_inside_itself_under_many_ancestors() {
    // "Loop" places K1 to K20, and each of them places "Loop"; the drawing places each K. Under
    // each K, the check of "Loop" leaves out a different ancestor.
    let mut blocks: Vec<(i32, &'static str)> = vec![(0, "BLOCK"), (8, "0"), (2, "Loop"), (70, "0"), (10, "0"), (20, "0")];
    let names: Vec<&'static str> = (1..=20).map(|i| &*Box::leak(format!("K{i}").into_boxed_str())).collect();
    for name in &names {
        blocks.extend([(0, "INSERT"), (8, "0"), (2, *name), (10, "0"), (20, "0")]);
    }
    blocks.push((0, "ENDBLK"));
    let mut top: Vec<(i32, &'static str)> = vec![];
    for name in &names {
        blocks.extend([(0, "BLOCK"), (8, "0"), (2, *name), (70, "0"), (10, "0"), (20, "0")]);
        blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "1"), (21, "0")]);
        blocks.extend([(0, "INSERT"), (8, "0"), (2, "Loop"), (10, "0"), (20, "0"), (0, "ENDBLK")]);
        top.extend([(0, "INSERT"), (2, *name), (10, "0"), (20, "0")]);
    }
    build::SCANS_HERE_MOST.with(|n| n.set(0));
    open(&drawing(&[], &[], &blocks, &top), &points());
    let most = build::SCANS_HERE_MOST.with(std::cell::Cell::get);
    assert!((1..=16).contains(&most), "{most} checks kept for one block and depth");
}

#[test]
fn a_block_past_the_nesting_limit_stays_out_after_a_direct_placement() {
    // The anonymous chain *Z1 > ... > *Z8 places "S" past the nesting limit. The drawing places
    // the chain, then "S" directly, then the chain again.
    let mut blocks: Vec<(i32, &'static str)> = vec![(0, "BLOCK"), (8, "0"), (2, "S"), (70, "0"), (10, "0"), (20, "0")];
    blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "10"), (21, "0"), (0, "ENDBLK")]);
    let chain = 8;
    for i in 1..=chain {
        let name: &'static str = Box::leak(format!("*Z{i}").into_boxed_str());
        let next: &'static str = if i == chain { "S" } else { Box::leak(format!("*Z{}", i + 1).into_boxed_str()) };
        blocks.extend([(0, "BLOCK"), (8, "0"), (2, name), (70, "1"), (10, "0"), (20, "0")]);
        blocks.extend([(0, "INSERT"), (8, "0"), (2, next), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    }
    let insert = |block: &'static str| [(0, "INSERT"), (2, block), (10, "0"), (20, "0")];
    let top: Vec<(i32, &str)> = [insert("*Z1"), insert("S"), insert("*Z1")].concat();
    let doc = open(&drawing(&[], &[], &blocks, &top), &points()).document;
    assert_eq!(leaves(&doc).len(), 1, "only the direct placement draws S: {:?}", leaves(&doc));
}

#[test]
fn a_block_inside_itself_placed_again_after_many_others_is_scale_checked_once() {
    // "Loop" places the anonymous blocks *W1 to *W20, and each of them places "Loop". The
    // drawing places each *W, then *W20 1,000 more times.
    let mut blocks: Vec<(i32, &'static str)> = vec![(0, "BLOCK"), (8, "0"), (2, "Loop"), (70, "0"), (10, "0"), (20, "0")];
    blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "1"), (21, "0")]);
    let names: Vec<&'static str> = (1..=20).map(|i| &*Box::leak(format!("*W{i}").into_boxed_str())).collect();
    for name in &names {
        blocks.extend([(0, "INSERT"), (8, "0"), (2, *name), (10, "0"), (20, "0")]);
    }
    blocks.push((0, "ENDBLK"));
    let mut top: Vec<(i32, &'static str)> = vec![];
    for name in &names {
        blocks.extend([(0, "BLOCK"), (8, "0"), (2, *name), (70, "1"), (10, "0"), (20, "0")]);
        blocks.extend([(0, "INSERT"), (8, "0"), (2, "Loop"), (10, "0"), (20, "0"), (0, "ENDBLK")]);
        top.extend([(0, "INSERT"), (2, *name), (10, "0"), (20, "0")]);
    }
    let first = top.len();
    for _ in 0..1000 {
        top.extend([(0, "INSERT"), (2, "*W20"), (10, "0"), (20, "0")]);
    }
    build::SCALED_LOOK_ITEMS.with(|n| n.set(0));
    open(&drawing(&[], &[], &blocks, &top[..first]), &points());
    let once = build::SCALED_LOOK_ITEMS.with(std::cell::Cell::get);
    build::SCALED_LOOK_ITEMS.with(|n| n.set(0));
    open(&drawing(&[], &[], &blocks, &top), &points());
    let again = build::SCALED_LOOK_ITEMS.with(std::cell::Cell::get);
    assert!(again < once + 1000, "{again} items looked at, {once} without the repeats");
}

#[test]
fn a_block_inside_itself_keeps_its_art_where_another_block_places_it() {
    // "Loop" has a solid line and places itself; "W" places "Loop". The drawing places "Loop",
    // then "W".
    let blocks = [
        (0, "BLOCK"),
        (8, "0"),
        (2, "Loop"),
        (70, "0"),
        (10, "0"),
        (20, "0"),
        (0, "LINE"),
        (8, "0"),
        (10, "0"),
        (20, "0"),
        (11, "10"),
        (21, "0"),
        (0, "INSERT"),
        (8, "0"),
        (2, "Loop"),
        (10, "20"),
        (20, "0"),
        (0, "ENDBLK"),
        (0, "BLOCK"),
        (8, "0"),
        (2, "W"),
        (70, "0"),
        (10, "0"),
        (20, "0"),
        (0, "INSERT"),
        (8, "0"),
        (2, "Loop"),
        (10, "0"),
        (20, "0"),
        (0, "ENDBLK"),
    ];
    let top = [(0, "INSERT"), (2, "Loop"), (10, "0"), (20, "0"), (0, "INSERT"), (2, "W"), (10, "0"), (20, "100")];
    let doc = open(&drawing(&[], &[], &blocks, &top), &points()).document;
    let insts = leaves(&doc);
    let [_, w] = &insts[..] else { panic!("{insts:?}") };
    assert!(!instance_strokes(&doc, w).is_empty(), "W draws the line of Loop");
    // Leaving out the copy of "Loop" inside itself cuts off nothing else, so both placements
    // share one symbol.
    let names: Vec<&str> = doc.symbols.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names.iter().filter(|n| n.starts_with("Loop")).count(), 1, "{names:?}");
}

#[test]
fn a_missing_block_past_the_nesting_limit_leaves_one_symbol_for_every_depth() {
    // "Big" has a solid line and places "Ghost", which the drawing does not define. The
    // anonymous chain *G1 > ... > *G7 places "Big" so that "Ghost" is past the nesting limit; the
    // drawing places the chain, then "Big" directly.
    let mut blocks: Vec<(i32, &'static str)> = vec![(0, "BLOCK"), (8, "0"), (2, "Big"), (70, "0"), (10, "0"), (20, "0")];
    blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "10"), (21, "0")]);
    blocks.extend([(0, "INSERT"), (8, "0"), (2, "Ghost"), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    let chain = 7;
    for i in 1..=chain {
        let name: &'static str = Box::leak(format!("*G{i}").into_boxed_str());
        let next: &'static str = if i == chain { "Big" } else { Box::leak(format!("*G{}", i + 1).into_boxed_str()) };
        blocks.extend([(0, "BLOCK"), (8, "0"), (2, name), (70, "1"), (10, "0"), (20, "0")]);
        blocks.extend([(0, "INSERT"), (8, "0"), (2, next), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    }
    let top = [(0, "INSERT"), (2, "*G1"), (10, "0"), (20, "0"), (0, "INSERT"), (2, "Big"), (10, "0"), (20, "100")];
    let doc = open(&drawing(&[], &[], &blocks, &top), &points()).document;
    let names: Vec<&str> = doc.symbols.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(leaves(&doc).len(), 2, "{names:?}");
    assert_eq!(names, ["Big"]);
}

#[test]
fn repeated_inserts_of_a_large_block_past_the_nesting_limit_stay_within_the_work_budget() {
    // "Big" has 2,000 solid lines; the anonymous chain *E1 > ... > *E8 places it past the nesting
    // limit, and the drawing places the chain 1,000 times.
    let mut blocks: Vec<(i32, &'static str)> = vec![(0, "BLOCK"), (8, "0"), (2, "Big"), (70, "0"), (10, "0"), (20, "0")];
    for _ in 0..2000 {
        blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "1"), (21, "0")]);
    }
    blocks.push((0, "ENDBLK"));
    let chain = 8;
    for i in 1..=chain {
        let name: &'static str = Box::leak(format!("*E{i}").into_boxed_str());
        let next: &'static str = if i == chain { "Big" } else { Box::leak(format!("*E{}", i + 1).into_boxed_str()) };
        blocks.extend([(0, "BLOCK"), (8, "0"), (2, name), (70, "1"), (10, "0"), (20, "0")]);
        blocks.extend([(0, "INSERT"), (8, "0"), (2, next), (10, "0"), (20, "0"), (0, "ENDBLK")]);
    }
    let top: Vec<(i32, &str)> = (0..1000).flat_map(|_| [(0, "INSERT"), (2, "*E1"), (10, "0"), (20, "0")]).collect();
    let r = open(&drawing(&[], &[], &blocks, &top), &points());
    assert!(!r.warnings.iter().any(|w| w.contains("too much work")), "{:?}", r.warnings);
}

#[test]
fn the_scale_check_of_blocks_stops_at_the_work_budget() {
    // "Outer" places "Leaf" 1,100 times, each in its own color, and "Leaf" has 1,000 solid
    // lines that take their insert's color: 1,100,000 items to look at, past the 1,000,000
    // tests import with.
    let mut blocks: Vec<(i32, &'static str)> = vec![(0, "BLOCK"), (8, "0"), (2, "Leaf"), (70, "0"), (10, "0"), (20, "0")];
    for _ in 0..1000 {
        blocks.extend([(0, "LINE"), (8, "0"), (62, "0"), (10, "0"), (20, "0"), (11, "1"), (21, "0")]);
    }
    blocks.extend([(0, "ENDBLK"), (0, "BLOCK"), (8, "0"), (2, "Outer"), (70, "0"), (10, "0"), (20, "0")]);
    for i in 0..1100 {
        let color: &'static str = Box::leak((i + 1).to_string().into_boxed_str());
        blocks.extend([(0, "INSERT"), (8, "0"), (2, "Leaf"), (420, color), (10, "0"), (20, "0")]);
    }
    blocks.push((0, "ENDBLK"));
    let top = [(0, "INSERT"), (2, "Outer"), (10, "0"), (20, "0")];
    build::SCALED_LOOK_ITEMS.with(|n| n.set(0));
    let r = open(&drawing(&[], &[], &blocks, &top), &points());
    let looked = build::SCALED_LOOK_ITEMS.with(std::cell::Cell::get);
    assert!(looked <= 1_000_000, "{looked} items looked at");
    assert!(r.warnings.iter().any(|w| w.contains("too much work")), "{:?}", r.warnings);
}

#[test]
fn text_in_a_dashed_block_inserted_at_a_tiny_scale_is_kept() {
    let tables = [(0, "TABLE"), (2, "LTYPE"), (0, "LTYPE"), (2, "DASHED"), (73, "2"), (40, "15"), (49, "10"), (49, "-5"), (0, "ENDTAB")];
    // "Inner" draws a dashed line and a label; "Outer" places it at 1e-7, and the drawing places
    // "Outer" at 1e-7, so "Inner"'s symbol is drawn at 1e-14.
    let blocks = [
        (0, "BLOCK"),
        (8, "0"),
        (2, "Inner"),
        (70, "0"),
        (10, "0"),
        (20, "0"),
        (0, "LINE"),
        (8, "0"),
        (6, "DASHED"),
        (10, "0"),
        (20, "0"),
        (11, "100"),
        (21, "0"),
        (0, "TEXT"),
        (8, "0"),
        (10, "0"),
        (20, "10"),
        (40, "5"),
        (1, "Label"),
        (0, "ENDBLK"),
        (0, "BLOCK"),
        (8, "0"),
        (2, "Outer"),
        (70, "0"),
        (10, "0"),
        (20, "0"),
        (0, "INSERT"),
        (8, "0"),
        (2, "Inner"),
        (10, "0"),
        (20, "0"),
        (41, "1e-7"),
        (42, "1e-7"),
        (0, "ENDBLK"),
    ];
    let top = [(0, "INSERT"), (2, "Outer"), (10, "0"), (20, "0"), (41, "1e-7"), (42, "1e-7")];
    let doc = open(&drawing(&[], &tables, &blocks, &top), &points()).document;
    let mut texts = vec![];
    for s in &doc.symbols {
        s.art.walk(&mut |n| {
            if let NodeKind::Text(t) = &n.kind {
                texts.push(t.plain_text());
            }
        });
    }
    assert_eq!(texts, ["Label"]);
}

#[test]
fn a_dashed_block_at_a_tiny_scale_in_a_huge_fitted_drawing_keeps_a_finite_instance() {
    let tables = [(0, "TABLE"), (2, "LTYPE"), (0, "LTYPE"), (2, "DASHED"), (73, "2"), (40, "15"), (49, "10"), (49, "-5"), (0, "ENDTAB")];
    // "G0" draws a line 1e12 long and "G1" to "G6" each place the one before at 1e12, so the
    // drawing spans about 1e96 and fits at about 6e-94 points per unit. "D0" draws a dashed line,
    // "D1" places it at 1e-4 and "D2" to "D5" each place the one before at 1e-12, so "D0" is drawn
    // at about 6e-158 points per unit: the square of that is below the smallest normal number.
    let mut blocks: Vec<(i32, &'static str)> = vec![];
    blocks.extend([(0, "BLOCK"), (8, "0"), (2, "G0"), (70, "0"), (10, "0"), (20, "0")]);
    blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "1e12"), (21, "1e12"), (0, "ENDBLK")]);
    blocks.extend([(0, "BLOCK"), (8, "0"), (2, "D0"), (70, "0"), (10, "0"), (20, "0")]);
    blocks.extend([(0, "LINE"), (8, "0"), (6, "DASHED"), (10, "0"), (20, "0"), (11, "100"), (21, "0"), (0, "ENDBLK")]);
    let names = |p: &str, i: usize| -> &'static str { Box::leak(format!("{p}{i}").into_boxed_str()) };
    for (p, from, to) in [("G", 1, 6), ("D", 1, 5)] {
        for i in from..=to {
            let scale = match (p, i) {
                ("G", _) => "1e12",
                (_, 1) => "1e-4",
                _ => "1e-12",
            };
            blocks.extend([(0, "BLOCK"), (8, "0"), (2, names(p, i)), (70, "0"), (10, "0"), (20, "0")]);
            blocks.extend([(0, "INSERT"), (8, "0"), (2, names(p, i - 1)), (10, "0"), (20, "0"), (41, scale), (42, scale), (0, "ENDBLK")]);
        }
    }
    let top = [
        (0, "INSERT"),
        (2, "G6"),
        (10, "0"),
        (20, "0"),
        (41, "1e12"),
        (42, "1e12"),
        (0, "INSERT"),
        (2, "D5"),
        (10, "0"),
        (20, "0"),
        (41, "1e-12"),
        (42, "1e-12"),
    ];
    let o = ImportOptions { fit: true, center: false, ..ImportOptions::default() };
    let doc = open(&drawing(&[], &tables, &blocks, &top), &o).document;
    let mut instances = vec![];
    let mut collect = |n: &Node| {
        if let NodeKind::SymbolInstance { symbol, xf } = &n.kind {
            instances.push((symbol.clone(), *xf));
        }
    };
    doc.walk(&mut collect);
    for s in &doc.symbols {
        s.art.walk(&mut collect);
    }
    assert!(instances.iter().any(|(symbol, _)| symbol == "D0"), "{instances:?}");
    for (symbol, xf) in &instances {
        assert!(xf.is_finite(), "{symbol}: {xf:?}");
    }
}

#[test]
fn many_by_block_looks_import_in_linear_time() {
    let by_block: &[(i32, &str)] = &[(0, "LINE"), (8, "0"), (62, "0"), (10, "5"), (20, "5"), (11, "15"), (21, "5")];
    let n = 4000;
    let mut inserts: Vec<(i32, &'static str)> = vec![];
    for i in 0..n {
        let colour: &'static str = Box::leak((i + 1).to_string().into_boxed_str());
        inserts.extend([(0, "INSERT"), (2, "Door"), (420, colour), (10, "0"), (20, "0")]);
    }
    let text = with_door(by_block, &inserts);
    build::SYMBOL_NAMES_TRIED.with(|t| t.set(0));
    let doc = open(&text, &points()).document;
    let tried = build::SYMBOL_NAMES_TRIED.with(std::cell::Cell::get);
    let mut names: Vec<&str> = doc.symbols.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names.len(), n);
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), n, "names stay unique");
    // Each symbol after the first tries its label and then the next free suffix.
    assert!(tried < 2 * n, "{tried} names tried for {n} symbols");
}

#[test]
fn array_inserts_attributes_and_dimensions() {
    let inserts = [
        (0, "INSERT"),
        (66, "1"),
        (2, "Door"),
        (10, "0"),
        (20, "0"),
        (70, "3"),
        (71, "2"),
        (44, "20"),
        (45, "30"),
        (0, "ATTRIB"),
        (10, "0"),
        (20, "-10"),
        (40, "2"),
        (1, "D-01"),
        (2, "TAG"),
        (70, "0"),
        (0, "ATTRIB"),
        (10, "0"),
        (20, "-20"),
        (40, "2"),
        (1, "hidden"),
        (2, "NOTE"),
        (70, "1"),
        (0, "SEQEND"),
    ];
    let doc = open(&with_door(DOOR_LINE, &inserts), &points()).document;
    let all = leaves(&doc);
    let instances: Vec<Point> =
        all.iter().filter_map(|n| if let NodeKind::SymbolInstance { xf, .. } = &n.kind { Some(*xf * Point::ZERO) } else { None }).collect();
    assert_eq!(instances.len(), 6, "3 columns × 2 rows");
    let xs: std::collections::BTreeSet<i64> = instances.iter().map(|p| p.x.round() as i64).collect();
    assert_eq!(xs.len(), 3, "columns 20 apart: {instances:?}");
    let texts: Vec<String> = all.iter().filter_map(|n| if let NodeKind::Text(t) = &n.kind { Some(t.plain_text()) } else { None }).collect();
    assert_eq!(texts, ["D-01"], "invisible attributes stay out");
    // A dimension draws its anonymous block as art, not a symbol.
    let blocks = [(0, "BLOCK"), (2, "*D1"), (70, "1"), (10, "0"), (20, "0"), (0, "LINE"), (10, "0"), (20, "0"), (11, "50"), (21, "0"), (0, "ENDBLK")];
    let dims = [(0, "DIMENSION"), (2, "*D1"), (10, "0"), (20, "0")];
    let doc = open(&drawing(&[], &[], &blocks, &dims), &points()).document;
    assert!(doc.symbols.is_empty());
    assert_eq!(bounds(&leaves(&doc)[0]).width(), 50.0);
}

#[test]
fn nested_array_inserts_of_nothing_stop_at_the_work_budget() {
    let block = |name: &'static str, inner: Option<&'static str>| {
        let mut b = vec![(0, "BLOCK"), (2, name), (70, "1"), (10, "0"), (20, "0")];
        if let Some(i) = inner {
            b.extend([(0, "INSERT"), (2, i), (10, "0"), (20, "0"), (70, "300"), (44, "1")]);
        }
        b.push((0, "ENDBLK"));
        b
    };
    let mut blocks = block("*A", Some("*B"));
    blocks.extend(block("*B", Some("*C")));
    blocks.extend(block("*C", None));
    let top = [(0, "INSERT"), (2, "*A"), (10, "0"), (20, "0"), (70, "300"), (44, "1")];
    let r = open(&drawing(&[], &[], &blocks, &top), &points());
    assert!(r.warnings.iter().any(|w| w.contains("too much work")), "{:?}", r.warnings);
}

#[test]
fn an_array_of_a_large_anonymous_block_stops_at_the_path_element_budget() {
    // A 2,000-vertex polyline in *U1, placed in a 100 × 10 array: 2,000,000 path elements when
    // every cell is copied, twice the budget tests import with.
    let mut owned: Vec<(i32, String)> = vec![(0, "BLOCK".into()), (2, "*U1".into()), (70, "1".into()), (10, "0".into()), (20, "0".into())];
    owned.extend([(0, "LWPOLYLINE".into()), (90, "2000".into()), (70, "0".into())]);
    for i in 0..2000 {
        owned.extend([(10, i.to_string()), (20, (i % 2).to_string())]);
    }
    owned.push((0, "ENDBLK".into()));
    let blocks: Vec<(i32, &str)> = owned.iter().map(|(c, v)| (*c, v.as_str())).collect();
    let inserts = [(0, "INSERT"), (2, "*U1"), (10, "0"), (20, "0"), (70, "100"), (71, "10"), (44, "2000"), (45, "2")];
    let r = open(&drawing(&[], &[], &blocks, &inserts), &points());
    let mut elements = 0;
    r.document.walk(|n| {
        if let NodeKind::Path { path, .. } = &n.kind {
            elements += path.to_bezpath().elements().len();
        }
    });
    assert!(elements > 0);
    assert!(elements <= 1_000_000, "{elements} path elements");
    assert!(r.warnings.iter().any(|w| w.contains("path points")), "{:?}", r.warnings);
}

#[test]
fn blocks_inside_themselves_are_left_out_without_hanging() {
    let blocks = [
        (0, "BLOCK"),
        (2, "Loop"),
        (10, "0"),
        (20, "0"),
        (0, "LINE"),
        (10, "0"),
        (20, "0"),
        (11, "10"),
        (21, "0"),
        (0, "INSERT"),
        (2, "Loop"),
        (10, "20"),
        (20, "0"),
        (0, "ENDBLK"),
    ];
    let r = open(&drawing(&[], &[], &blocks, &[(0, "INSERT"), (2, "Loop"), (10, "0"), (20, "0")]), &points());
    assert!(r.warnings.iter().any(|w| w.contains("inside themselves")), "{:?}", r.warnings);
    assert_eq!(r.document.symbols.len(), 1);
}

#[test]
fn layers_keep_their_state_colour_lineweight_and_linetype() {
    let tables = [
        (0, "TABLE"),
        (2, "LTYPE"),
        (0, "LTYPE"),
        (2, "DASHED"),
        (73, "2"),
        (40, "15"),
        (49, "10"),
        (49, "-5"),
        (0, "ENDTAB"),
        (0, "TABLE"),
        (2, "LAYER"),
        (0, "LAYER"),
        (2, "Hidden"),
        (70, "0"),
        (62, "-3"),
        (6, "DASHED"),
        (370, "50"),
        (0, "LAYER"),
        (2, "Frozen"),
        (70, "1"),
        (62, "2"),
        (0, "LAYER"),
        (2, "Locked"),
        (70, "4"),
        (62, "1"),
        (420, "16744448"),
        (290, "0"),
        (0, "ENDTAB"),
    ];
    let line = |layer: &'static str| [(0, "LINE"), (8, layer), (10, "0"), (20, "0"), (11, "100"), (21, "0")];
    let e: Vec<(i32, &str)> = [line("Hidden"), line("Frozen"), line("Locked"), line("Unlisted")].concat();
    let doc = open(&drawing(&[], &tables, &[], &e), &points()).document;
    let names: Vec<&str> = doc.layers.iter().filter_map(|l| l.name.as_deref()).collect();
    assert_eq!(names, ["Hidden", "Frozen", "Locked", "Unlisted"]);
    let [hidden, frozen, locked, plain] = &doc.layers[..] else { panic!() };
    assert!(!hidden.visible && !frozen.visible && locked.visible && plain.visible);
    assert!(locked.locked && !hidden.locked);
    assert!(matches!(locked.kind, NodeKind::Layer { printable: false, .. }));
    let first = |l: &Arc<Node>| l.children().unwrap()[0].clone();
    // Colour 3 (green) and a 0.5 mm dashed line from the layer.
    let h = first(hidden);
    assert_eq!(stroke_rgb(&h), [0, 255, 0, 255]);
    let st = h.appearance.stroke().unwrap();
    assert!((st.width - 0.5 * 72.0 / 25.4).abs() < 1e-9);
    assert_eq!(st.dash.as_ref().unwrap().pattern, [10.0, 5.0]);
    assert_eq!(stroke_rgb(&first(frozen)), [255, 255, 0, 255]);
    assert_eq!(stroke_rgb(&first(locked)), [255, 128, 0, 255], "true colour wins over the index");
    // Merge Layers: one layer.
    let merged = open(&drawing(&[], &tables, &[], &e), &ImportOptions { merge_layers: true, ..points() }).document;
    assert_eq!(merged.layers.len(), 1);
    assert_eq!(merged.layers[0].children().unwrap().len(), 4);
}

/// A LAYER table: each layer's name, flags (1 frozen, 4 locked), colour (negative: off) and
/// whether it plots.
fn layer_table(layers: &[(&'static str, &'static str, &'static str, bool)]) -> Vec<(i32, &'static str)> {
    let mut t = vec![(0, "TABLE"), (2, "LAYER")];
    for &(name, flags, color, plot) in layers {
        t.extend([(0, "LAYER"), (2, name), (70, flags), (62, color), (290, if plot { "1" } else { "0" })]);
    }
    t.push((0, "ENDTAB"));
    t
}

/// A line from the origin to (`x`, `y`) on `layer`.
fn line_on(layer: &'static str, x: &'static str, y: &'static str) -> [(i32, &'static str); 6] {
    [(0, "LINE"), (8, layer), (10, "0"), (20, "0"), (11, x), (21, y)]
}

fn merged() -> ImportOptions {
    ImportOptions { merge_layers: true, ..points() }
}

/// Whether layer `l` prints.
fn prints(l: &Node) -> bool {
    matches!(l.kind, NodeKind::Layer { printable: true, .. })
}

/// Part of the warning that art on layers that do not plot is merged with art that does.
const PLOT_LOST: &str = "loses that setting";

#[test]
fn merged_layers_keep_hidden_and_locked_art_hidden_and_locked() {
    let tables = layer_table(&[("Off", "0", "-3", true), ("Frozen", "1", "2", true), ("Locked", "4", "1", true)]);
    let blocks = [(0, "BLOCK"), (2, "Mark"), (10, "0"), (20, "0"), (0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "5"), (21, "5"), (0, "ENDBLK")];
    let mut e = [line_on("Off", "300", "200"), line_on("frozen", "20", "0"), line_on("Locked", "30", "0"), line_on("Unlisted", "40", "10")].concat();
    e.extend([(0, "INSERT"), (8, "Off"), (2, "Mark"), (10, "0"), (20, "0")]);
    let bytes = drawing(&[], &tables, &blocks, &e);
    let r = open(&bytes, &merged());
    let [layer] = &r.document.layers[..] else { panic!("{} layers", r.document.layers.len()) };
    assert!(layer.visible && !layer.locked && prints(layer), "the merged layer itself is shown, unlocked and prints");
    let states: Vec<(bool, bool)> = layer.children().unwrap().iter().map(|n| (n.visible, n.locked)).collect();
    // In drawing order: off, frozen, locked, a layer the table doesn't list, and an insert on Off.
    assert_eq!(states, [(false, false), (false, false), (true, true), (true, false), (false, false)]);
    assert!(!r.warnings.iter().any(|w| w.contains(PLOT_LOST)), "{:?}", r.warnings);
    // The artboard takes in hidden art, merged or not.
    let apart = open(&bytes, &points()).document;
    assert_eq!(r.document.artboards[0].rect, apart.artboards[0].rect);
}

#[test]
fn a_merged_layer_prints_when_some_of_its_art_does() {
    let tables = layer_table(&[("Plots", "0", "1", true), ("Notes", "0", "2", false), ("OffNotes", "0", "-2", false), ("OffPlots", "0", "-1", true)]);
    let import = |layers: &[&'static str]| {
        let e: Vec<(i32, &str)> = layers.iter().flat_map(|&l| line_on(l, "50", "20")).collect();
        let r = open(&drawing(&[], &tables, &[], &e), &merged());
        (prints(&r.document.layers[0]), r.warnings.iter().any(|w| w.contains(PLOT_LOST)))
    };
    assert_eq!(import(&["Notes", "OffNotes"]), (false, false), "none of the art plots");
    assert_eq!(import(&["Plots", "Notes"]), (true, true), "art that does not plot loses that");
    assert_eq!(import(&["Plots", "OffNotes"]), (true, false), "the art that does not plot is hidden");
    assert_eq!(import(&["OffPlots", "Notes"]), (true, true), "hidden art on a layer that plots counts too");
}

#[test]
fn merged_block_art_takes_the_states_of_its_inserts_layer() {
    let tables = layer_table(&[("Plots", "0", "1", true), ("Notes", "0", "2", false), ("Off", "0", "-3", true)]);
    let mut blocks = vec![];
    for (name, layer) in [("Note", "Notes"), ("Part", "Plots"), ("*U1", "Plots")] {
        blocks.extend([(0, "BLOCK"), (2, name), (10, "0"), (20, "0")]);
        blocks.extend(line_on(layer, "50", "20"));
        if name == "*U1" {
            blocks.extend(line_on("Off", "90", "20"));
        }
        blocks.push((0, "ENDBLK"));
    }
    // Blocks inserted at the origin, each on a layer.
    let import = |inserts: &[(&'static str, &'static str)]| {
        let e: Vec<(i32, &str)> = inserts.iter().flat_map(|&(block, layer)| [(0, "INSERT"), (8, layer), (2, block), (10, "0"), (20, "0")]).collect();
        open(&drawing(&[], &tables, &blocks, &e), &merged())
    };
    let printing = |inserts: &[(&'static str, &'static str)]| {
        let r = import(inserts);
        (prints(&r.document.layers[0]), r.warnings.iter().any(|w| w.contains(PLOT_LOST)))
    };
    // The layer of the insert decides the printing and the warning, not that of the block's art.
    assert_eq!(printing(&[("Note", "Plots")]), (true, false), "the insert plots");
    assert_eq!(printing(&[("Part", "Notes")]), (false, false), "the insert does not plot");
    assert_eq!(printing(&[("Part", "Notes"), ("Note", "Plots")]), (true, true), "one insert plots");
    // Art on a hidden layer inside a block is left out: only the line 50 wide is there, shown.
    let r = import(&[("*U1", "Plots")]);
    let art: Vec<(bool, f64)> = leaves(&r.document).iter().map(|n| (n.visible, bounds(n).width().round())).collect();
    assert_eq!(art, [(true, 50.0)]);
}

#[test]
fn entity_colours_lineweights_and_transparency() {
    let e = [
        (0, "LINE"),
        (62, "30"),
        (370, "100"),
        (440, "33554559"),
        (10, "0"),
        (20, "0"),
        (11, "10"),
        (21, "0"),
        (0, "LINE"),
        (62, "5"),
        (420, "65280"),
        (370, "0"),
        (10, "0"),
        (20, "10"),
        (11, "10"),
        (21, "10"),
    ];
    let doc = open(&entities(&e), &points()).document;
    let [a, b] = &leaves(&doc)[..] else { panic!() };
    assert_eq!(stroke_rgb(a), [255, 127, 0, 255], "index 30 is orange");
    assert!((a.appearance.stroke().unwrap().width - 72.0 / 25.4).abs() < 1e-9, "1 mm");
    assert!((a.opacity - 127.0 / 255.0).abs() < 1e-6);
    assert_eq!(stroke_rgb(b), [0, 255, 0, 255]);
    assert_eq!(b.appearance.stroke().unwrap().width, 0.25, "lineweight 0 is the thinnest line");
    // Scale Lineweights: at 1 pt = 10 units (a tenth of 1:1 in millimetres) they shrink too.
    let o = ImportOptions { unit: Some(Unit::Points), scale: Some(10.0), scale_lineweights: true, ..ImportOptions::default() };
    let doc = open(&drawing(&[(9, "$INSUNITS"), (70, "4")], &[], &[], &e), &o).document;
    let w = leaves(&doc)[0].appearance.stroke().unwrap().width;
    let k = 0.1 / (72.0 / 25.4);
    assert!((w - 72.0 / 25.4 * k).abs() < 1e-9, "{w}");
}

#[test]
fn fit_and_centre_place_the_art_on_the_artboard() {
    let doc = open(&entities(LINE), &ImportOptions { fit: true, ..ImportOptions::default() }).document;
    let board = doc.artboards[0].rect;
    assert_eq!((board.width(), board.height()), (792.0, 612.0), "landscape letter for wide art");
    let b = bounds(&leaves(&doc)[0]);
    assert!((b.width() - 792.0).abs() < 1e-6 && (b.center().y - 306.0).abs() < 1e-6, "{b:?}");
    let o = ImportOptions { fit: true, fit_to: (200.0, 100.0), center: false, ..ImportOptions::default() };
    let b = bounds(&leaves(&open(&entities(LINE), &o).document)[0]);
    assert!(close(b, Rect::new(0.0, 0.0, 200.0, 100.0), 1e-6), "bottom-left: {b:?}");
    // Centred at a ratio, the artboard is the art's bounds.
    let doc = open(&entities(LINE), &ImportOptions { unit: Some(Unit::Points), scale: Some(1.0), ..ImportOptions::default() }).document;
    assert!(close(bounds(&leaves(&doc)[0]), doc.artboards[0].rect, 1e-9));
    // Art too large for the canvas at the scale asked for says so.
    let o = ImportOptions { unit: Some(Unit::Meters), scale: Some(0.001), ..ImportOptions::default() };
    let e = import(&entities(LINE), &o).unwrap_err();
    assert!(e.contains("canvas"), "{e}");
    let e = import(&entities(LINE), &ImportOptions { scale: Some(-1.0), ..ImportOptions::default() }).unwrap_err();
    assert!(e.contains("scale"), "{e}");
}

#[test]
fn paper_layouts() {
    let mut e = LINE.to_vec();
    e.extend([(0, "CIRCLE"), (67, "1"), (10, "0"), (20, "0"), (40, "5")]);
    let bytes = entities(&e);
    assert_eq!(info(&bytes).unwrap().layouts, ["Model", "Layout1"]);
    let model = leaves(&open(&bytes, &points()).document);
    assert_eq!(model.len(), 1);
    assert_eq!(bounds(&model[0]).width(), 100.0, "model space holds the line");
    let paper = leaves(&open(&bytes, &ImportOptions { layout: Some("layout1".into()), ..points() }).document);
    assert_eq!(bounds(&paper[0]).width(), 10.0, "the paper layout holds the circle");
    let e = import(&bytes, &ImportOptions { layout: Some("Sheet".into()), ..points() }).unwrap_err();
    assert!(e.contains("Model, Layout1"), "{e}");
}

#[test]
fn binary_dwg_damaged_and_foreign_files() {
    let mut binary = BINARY_SENTINEL.to_vec();
    binary.extend([0u8; 40]);
    assert!(is_dxf(&binary));
    let e = import(&binary, &ImportOptions::default()).unwrap_err();
    assert!(e.contains("binary DXF") && e.contains("damaged"), "{e}");
    // A binary DXF opens as its ASCII form does.
    let ascii = entities(LINE);
    let tags = craft_dxf::parse(&ascii).unwrap();
    let r = open(&craft_dxf::write_binary(&tags, true).unwrap(), &points());
    assert_eq!(leaves(&r.document).len(), 1);
    let e = import(b"AC1032\x00\x00\x00", &ImportOptions::default()).unwrap_err();
    assert!(e.contains("DWG"), "{e}");
    for junk in [&b""[..], b"hello", b"<svg/>", b"999\nnote\n"] {
        assert!(import(junk, &ImportOptions::default()).is_err(), "{junk:?}");
        assert!(!is_dxf(junk), "{junk:?}");
    }
    assert!(is_dxf(b"999\nwritten by hand\n  0\nSECTION\n  2\nHEADER\n"));
    // A file cut off in the middle keeps what came before.
    let mut cut = entities(LINE);
    cut.truncate(cut.len() - 30);
    cut.extend(b"\nnot a code\n");
    let r = open(&cut, &points());
    assert_eq!(leaves(&r.document).len(), 1);
    assert!(r.warnings.iter().any(|w| w.contains("damaged")), "{:?}", r.warnings);
    // Hostile numbers are dropped; unknown entities are listed.
    let e =
        [(0, "CIRCLE"), (10, "1e999"), (20, "NaN"), (40, "1e300"), (0, "XLINE"), (10, "0"), (0, "LINE"), (10, "0"), (20, "0"), (11, "1"), (21, "1")];
    let r = open(&entities(&e), &points());
    assert!(r.warnings.iter().any(|w| w.contains("1 XLINE")), "{:?}", r.warnings);
}

#[test]
fn drawings_the_export_writes_read_back() {
    let mut doc = Document::new(200.0, 100.0);
    let layer = doc.layers[0].id;
    let id = doc.alloc_id();
    let rect = shapes::rectangle(Rect::new(20.0, 20.0, 120.0, 70.0));
    let blue = Appearance::basic(Paint::None, Paint::solid(Color::rgb8(0, 0, 255)), 2.0);
    doc.insert(Some(layer), 0, Node::path(id, rect, blue)).unwrap();
    let id = doc.alloc_id();
    let circle = shapes::ellipse(Rect::new(140.0, 20.0, 180.0, 60.0));
    doc.insert(Some(layer), 1, Node::path(id, circle, Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), Paint::None, 0.0))).unwrap();
    for version in [crate::DxfVersion::R12, crate::DxfVersion::R2000, crate::DxfVersion::R2018] {
        let opts = crate::DxfOptions { version, unit: Unit::Points, region: doc.artboards[0].rect, ..crate::DxfOptions::default() };
        let out = crate::export(&doc, &opts).unwrap();
        let back = open(&out.bytes, &points());
        let art = leaves(&back.document);
        // Same place on the artboard (the export's origin is the artboard's bottom-left).
        let shift = Affine::translate((0.0, 100.0 - height(&back.document)));
        let all = art.iter().filter_map(|n| n.geometric_bounds()).map(|b| shift.transform_rect_bbox(b)).reduce(|a, b| a.union(b)).unwrap();
        assert!(close(all, Rect::new(20.0, 20.0, 180.0, 70.0), 0.1), "{version:?}: {all:?}");
        let stroked = art.iter().find(|n| n.appearance.stroke().is_some_and(|s| !s.paint.is_none())).unwrap();
        assert_eq!(stroke_rgb(stroked), [0, 0, 255, 255], "{version:?}");
        if version >= crate::DxfVersion::R2000 {
            assert!(art.iter().any(|n| n.appearance.fill().is_some_and(|f| !f.paint.is_none())), "{version:?}: the fill comes back as a hatch");
            let w = stroked.appearance.stroke().unwrap().width;
            assert!((w - 2.0).abs() < 0.2, "{version:?}: lineweight {w}");
        }
    }
}

/// Red fills: a rectangle with a blue stroke, a circle, a turned ellipse, a freeform, a shape with a
/// round corner, a circle of 0.4 pt, and a square with a hole and a subpath without an area.
pub(super) fn filled_shapes() -> Document {
    let mut doc = Document::new(200.0, 100.0);
    let layer = doc.layers[0].id;
    let mut turned = shapes::ellipse(Rect::new(-20.0, -8.0, 20.0, 8.0)).to_bezpath();
    turned.apply_affine(Affine::new([0.8, 0.6, -0.6, 0.8, 90.0, 25.0]));
    let svg = |d: &str| kurbo::BezPath::from_svg(d).unwrap();
    let fills = [
        shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 40.0)).to_bezpath(),
        shapes::ellipse(Rect::new(40.0, 10.0, 60.0, 30.0)).to_bezpath(),
        turned,
        svg("M20 60 C40 40 60 90 80 60 C90 45 50 30 20 60 Z"),
        svg("M100 60 L120 60 C131.0457 60 140 68.9543 140 80 L100 80 Z"),
        shapes::ellipse(Rect::new(150.0, 40.0, 150.4, 40.4)).to_bezpath(),
        svg("M150 60 L170 60 L170 80 L150 80 Z M155 65 L160 65 Z M156 70 L164 70 L164 76 L156 76 Z"),
    ];
    for (i, bp) in fills.iter().enumerate() {
        let stroke = if i == 0 { Paint::solid(Color::rgb8(0, 0, 255)) } else { Paint::None };
        let look = Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), stroke, 2.0);
        let mut n = Node::path(doc.alloc_id(), craft_geom::PathData::from_bezpath(bp), look);
        let NodeKind::Path { rule, .. } = &mut n.kind else { panic!("a path") };
        *rule = FillRule::EvenOdd;
        doc.insert(Some(layer), i, n).unwrap();
    }
    doc
}

/// How many paths `doc` has, how many of them have a stroke, and how many have curves.
pub(super) fn paths_strokes_and_curves(doc: &Document) -> [usize; 3] {
    let all = leaves(doc);
    let stroked = all.iter().filter(|n| n.appearance.stroke().is_some_and(|s| !s.paint.is_none())).count();
    let is_curved = |n: &&Node| n.path_data().unwrap().to_bezpath().segments().any(|s| matches!(s, kurbo::PathSeg::Cubic(_)));
    [all.len(), stroked, all.iter().filter(is_curved).count()]
}

/// Each fill the export writes, an outline and a hatch, reads back as one path with the curves of the
/// outline, however often the drawing is saved.
#[test]
fn saving_again_adds_no_outlines_to_fills() {
    let o = ImportOptions { center: true, ..points() };
    for version in [crate::DxfVersion::R13, crate::DxfVersion::R2000, crate::DxfVersion::R2018] {
        let mut doc = filled_shapes();
        for save in 1..=3 {
            let opts = crate::DxfOptions { version, unit: Unit::Points, region: doc.artboards[0].rect, ..crate::DxfOptions::default() };
            doc = open(&crate::export(&doc, &opts).unwrap().bytes, &o).document;
            // The rectangle's stroke and the subpath without an area are paths of their own, and the last
            // fill has two subpaths.
            assert_eq!(paths_strokes_and_curves(&doc), [10, 2, 5], "{version:?}, save {save}");
        }
    }
}

/// The fills of a drawing at 1:10 in millimeters, and those in a block, read back as one path too.
#[test]
fn fills_in_scaled_drawings_and_blocks_read_back_without_outlines() {
    let mut doc = filled_shapes();
    let opts = crate::DxfOptions { unit: Unit::Millimeters, scale: 10.0, region: doc.artboards[0].rect, ..crate::DxfOptions::default() };
    let o = ImportOptions { unit: Some(Unit::Millimeters), scale: Some(10.0), ..ImportOptions::default() };
    assert_eq!(paths_strokes_and_curves(&open(&crate::export(&doc, &opts).unwrap().bytes, &o).document), [10, 2, 5]);

    let art = Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap();
    let mut group = Node::group(vectorcraft_doc::NodeId(1000), std::mem::take(art));
    group.name = Some("Part".into());
    art.push(Arc::new(group));
    let opts = crate::DxfOptions { group_blocks: true, unit: Unit::Points, region: doc.artboards[0].rect, ..crate::DxfOptions::default() };
    let back = open(&crate::export(&doc, &opts).unwrap().bytes, &points()).document;
    let [part] = &back.symbols[..] else { panic!("one block") };
    let mut drawn = Document::new(200.0, 100.0);
    Arc::make_mut(&mut drawn.layers[0]).children_mut().unwrap().push(part.art.clone());
    assert_eq!(paths_strokes_and_curves(&drawn), [10, 2, 5]);
}

/// An open segment in a fill, which the export writes as a line between the outlines and the hatch,
/// stays a line after the fill.
#[test]
fn a_line_between_a_fills_outlines_and_its_hatch_stays_a_line() {
    let mut doc = Document::new(200.0, 100.0);
    let layer = doc.layers[0].id;
    let fill = kurbo::BezPath::from_svg("M10 10 L60 10 L60 60 L10 60 Z M20 20 L40 20 M80 10 L90 10 L90 20 L80 20 Z").unwrap();
    let red = Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), Paint::None, 0.0);
    let id = doc.alloc_id();
    doc.insert(Some(layer), 0, Node::path(id, craft_geom::PathData::from_bezpath(&fill), red)).unwrap();
    let NodeKind::Path { rule, .. } = &mut Arc::make_mut(&mut Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap()[0]).kind else {
        panic!("a path")
    };
    *rule = FillRule::EvenOdd;
    let o = ImportOptions { center: true, ..points() };
    for save in 1..=2 {
        let opts = crate::DxfOptions { unit: Unit::Points, region: doc.artboards[0].rect, ..crate::DxfOptions::default() };
        doc = open(&crate::export(&doc, &opts).unwrap().bytes, &o).document;
        let art = doc.layers[0].children().unwrap();
        let [fill, line] = &art[..] else { panic!("save {save}: {} objects", art.len()) };
        assert!(matches!(&fill.kind, NodeKind::Compound { children, .. } if children.len() == 2), "save {save}: {:?}", fill.kind);
        assert_eq!(fill_rgb(fill), [255, 0, 0, 255], "save {save}");
        assert_eq!(stroke_rgb(line), [255, 0, 0, 255], "save {save}");
    }
}

/// Outlines stay separate when their geometry or appearance differs from the export's fill outlines,
/// when the layer has a custom lineweight or linetype, or when the hatch uses association, source
/// handles, a different island style or edge loops.
#[test]
fn a_line_around_a_hatch_that_is_not_its_fills_outline_stays() {
    let mut table = vec![(0, "TABLE"), (2, "LAYER"), (0, "LAYER"), (2, "Heavy"), (62, "7"), (370, "100"), (0, "ENDTAB")];
    let square = |layer: &'static str, color: &'static str, weight: &'static str, right: &'static str| {
        let mut e = vec![(0, "LWPOLYLINE"), (8, layer), (62, color), (370, weight), (90, "4"), (70, "1")];
        e.extend([(10, "0"), (20, "0"), (10, right), (20, "0"), (10, right), (20, "100"), (10, "0"), (20, "100")]);
        e
    };
    let hatch = |layer: &'static str, associative: &'static str| {
        let mut e = vec![(0, "HATCH"), (8, layer), (62, "1"), (10, "0"), (20, "0"), (30, "0"), (2, "SOLID"), (70, "1"), (71, associative)];
        e.extend([(91, "1"), (92, "3"), (72, "0"), (73, "1"), (93, "4")]);
        e.extend([(10, "0"), (20, "0"), (10, "100"), (20, "0"), (10, "100"), (20, "100"), (10, "0"), (20, "100")]);
        e.extend([(97, "0"), (75, "0"), (76, "1"), (98, "0")]);
        e
    };
    // The square's hatch with its last corner, (0, 100), cut off.
    let mut cut = hatch("0", "0");
    let corners = cut.iter().position(|p| *p == (93, "4")).unwrap();
    cut[corners] = (93, "5");
    cut.splice(corners + 7..corners + 9, [(10, "2"), (20, "100"), (10, "0"), (20, "98")]);
    // A block's art on layer 0 takes the lineweight of the layer that its insert is on.
    let mut block = vec![(0, "BLOCK"), (2, "B"), (10, "0"), (20, "0")];
    block.extend(square("0", "1", "-1", "100"));
    block.extend(hatch("0", "0"));
    block.push((0, "ENDBLK"));
    for (tables, layer, paths) in [(&table[..], "Heavy", 2), (&table[..0], "0", 1)] {
        let doc = open(&drawing(&[], tables, &block, &[(0, "INSERT"), (8, layer), (2, "B"), (10, "0"), (20, "0")]), &points()).document;
        let [symbol] = &doc.symbols[..] else { panic!("one block") };
        let mut found = 0;
        symbol.art.walk(&mut |n| found += usize::from(n.children().is_none()));
        assert_eq!(found, paths, "a block on layer {layer}");
    }
    table.splice(table.len() - 1.., [(0, "LAYER"), (2, "Dashed"), (62, "7"), (370, "-3"), (6, "DASHED"), (0, "ENDTAB")]);

    let mut source = square("0", "1", "-1", "100");
    source.insert(1, (5, "AB"));
    let mut sourced = hatch("0", "0");
    let sources = sourced.iter().position(|p| *p == (97, "0")).unwrap();
    sourced.splice(sources..=sources, [(97, "1"), (330, "AB")]);

    let mut outer = hatch("0", "0");
    let style = outer.iter().position(|p| *p == (75, "0")).unwrap();
    outer[style] = (75, "1");

    let mut edged = hatch("0", "0");
    let start = edged.iter().position(|p| *p == (92, "3")).unwrap();
    let end = edged.iter().position(|p| *p == (97, "0")).unwrap();
    let mut edges = vec![(92, "1"), (93, "4")];
    for (x, y, end_x, end_y) in [("0", "0", "100", "0"), ("100", "0", "100", "100"), ("100", "100", "0", "100"), ("0", "100", "0", "0")] {
        edges.extend([(72, "1"), (10, x), (20, y), (11, end_x), (21, end_y)]);
    }
    edged.splice(start..end, edges);

    let cases = [
        ("an area with a corner cut off", square("0", "1", "-1", "100"), cut, 2),
        ("the outline of a fill", square("0", "1", "-1", "100"), hatch("0", "0"), 1),
        ("another color", square("0", "3", "-1", "100"), hatch("0", "0"), 2),
        ("a lineweight of its own", square("0", "1", "50", "100"), hatch("0", "0"), 2),
        ("its layer's lineweight", square("Heavy", "1", "-1", "100"), hatch("Heavy", "0"), 2),
        ("another area", square("0", "1", "-1", "101"), hatch("0", "0"), 2),
        ("an associative hatch", square("0", "1", "-1", "100"), hatch("0", "1"), 2),
        ("a hatch with a source handle", source, sourced, 2),
        ("an outer-style hatch", square("0", "1", "-1", "100"), outer, 2),
        ("a hatch with line edges", square("0", "1", "-1", "100"), edged, 2),
        ("its layer's dashed linetype", square("Dashed", "1", "-1", "100"), hatch("Dashed", "0"), 2),
    ];
    for (what, line, area, paths) in cases {
        let doc = open(&drawing(&[], &table, &[], &[line, area].concat()), &points()).document;
        let art = leaves(&doc);
        assert_eq!(art.len(), paths, "{what}");
        let filled = art.iter().filter(|n| n.path_data().is_some() && n.appearance.fill().is_some_and(|f| !f.paint.is_none())).count();
        assert_eq!(filled, 1, "{what}");
    }
}

/// A circle and its inscribed octagonal hatch stay separate with or without a drawing unit.
#[test]
fn a_circle_around_an_inscribed_octagonal_hatch_stays() {
    let circle = [(0, "CIRCLE"), (8, "0"), (62, "1"), (370, "-1"), (10, "50"), (20, "50"), (40, "50")];
    let mut hatch = vec![(0, "HATCH"), (8, "0"), (62, "1"), (370, "-1"), (10, "0"), (20, "0"), (30, "0")];
    hatch.extend([(2, "SOLID"), (70, "1"), (71, "0"), (91, "1"), (92, "3"), (72, "0"), (73, "1"), (93, "8")]);
    for (x, y) in [
        ("100", "50"),
        ("85.355339", "85.355339"),
        ("50", "100"),
        ("14.644661", "85.355339"),
        ("0", "50"),
        ("14.644661", "14.644661"),
        ("50", "0"),
        ("85.355339", "14.644661"),
    ] {
        hatch.extend([(10, x), (20, y)]);
    }
    hatch.extend([(97, "0"), (75, "0"), (76, "1"), (98, "0")]);
    let art = [&circle[..], &hatch].concat();
    let mm = [(9, "$INSUNITS"), (70, "4")];
    for (what, header) in [("unitless", &[][..]), ("millimeters", &mm[..])] {
        let doc = open(&drawing(header, &[], &[], &art), &ImportOptions::default()).document;
        assert_eq!(leaves(&doc).len(), 2, "{what}");
    }
}

/// The hatch of a regular polygon in a circle or an ellipse stays apart from it in a unitless drawing,
/// wherever its first corner is.
#[test]
fn a_regular_polygon_hatch_in_a_circle_or_an_ellipse_stays() {
    let tau = std::f64::consts::TAU;
    let circle = [(0, "CIRCLE"), (8, "0"), (62, "1"), (370, "-1"), (10, "50"), (20, "50"), (40, "50")];
    let mut ellipse = vec![(0, "ELLIPSE"), (8, "0"), (62, "1"), (370, "-1"), (10, "50"), (20, "50"), (11, "50"), (21, "0")];
    ellipse.extend([(40, "0.5"), (41, "0"), (42, "6.283185307179586")]);
    for (what, outline, ratio) in [("a circle", &circle[..], 1.0), ("an ellipse", &ellipse[..], 0.5)] {
        for (sides, first) in [(16, 0.0), (16, 0.1), (20, 0.0), (24, 0.05), (32, 0.0)] {
            let corners: Vec<[String; 2]> = (0..sides)
                .map(|i| tau * f64::from(i) / f64::from(sides) + first)
                .map(|at| [format!("{:.6}", 50.0 + 50.0 * at.cos()), format!("{:.6}", 50.0 + 50.0 * ratio * at.sin())])
                .collect();
            let count = sides.to_string();
            let mut art = outline.to_vec();
            art.extend([(0, "HATCH"), (8, "0"), (62, "1"), (370, "-1"), (10, "0"), (20, "0"), (30, "0"), (2, "SOLID"), (70, "1"), (71, "0")]);
            art.extend([(91, "1"), (92, "3"), (72, "0"), (73, "1"), (93, count.as_str())]);
            art.extend(corners.iter().flat_map(|[x, y]| [(10, x.as_str()), (20, y.as_str())]));
            art.extend([(97, "0"), (75, "0"), (76, "1"), (98, "0")]);
            let doc = open(&entities(&art), &ImportOptions::default()).document;
            assert_eq!(leaves(&doc).len(), 2, "{sides} sides from {first} in {what}");
        }
    }
}

/// Circles and ellipses of a unitless drawing at another scale than the import's read back as one path
/// each, those of the app's own shapes and those that were imported before.
#[test]
fn circles_in_a_unitless_drawing_at_another_scale_read_back_without_outlines() {
    let mut doc = Document::new(200.0, 100.0);
    let layer = doc.layers[0].id;
    let sizes = [(2.0, 2.0), (4.0, 4.0), (6.0, 6.0), (10.0, 10.0), (20.0, 20.0), (4.0, 3.0), (20.0, 8.0)];
    for (i, (rx, ry)) in sizes.into_iter().enumerate() {
        let (x, y) = (25.0 + 45.0 * (i % 4) as f64, if i < 4 { 25.0 } else { 70.0 });
        let shape = shapes::ellipse(Rect::new(x - rx, y - ry, x + rx, y + ry));
        let id = doc.alloc_id();
        doc.insert(Some(layer), i, Node::path(id, shape, Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), Paint::None, 0.0))).unwrap();
    }
    let at_scale = ImportOptions { unit: Some(Unit::Millimeters), scale: Some(50.0), ..ImportOptions::default() };
    for save in 1..=3 {
        let opts = crate::DxfOptions { unit: Unit::Millimeters, scale: 50.0, region: doc.artboards[0].rect, ..crate::DxfOptions::default() };
        let out = crate::export(&doc, &opts).unwrap().bytes;
        assert_eq!(paths_strokes_and_curves(&open(&out, &points()).document), [7, 0, 7], "save {save}");
        // The next save is of the circles as they were read, at the size they had.
        doc = open(&out, &at_scale).document;
        assert_eq!(paths_strokes_and_curves(&doc), [7, 0, 7], "save {save} at its scale");
    }
}

/// A layer with the weight of the drawing's `$LWDEFAULT` has the default lineweight, and art on layer 0
/// in a block joins only when every layer does.
#[test]
fn a_layer_at_the_drawings_own_default_lineweight_has_plain_lines() {
    let art = |layer: &'static str| {
        let square = [(10, "0"), (20, "0"), (10, "100"), (20, "0"), (10, "100"), (20, "100"), (10, "0"), (20, "100")];
        let mut e = vec![(0, "LWPOLYLINE"), (8, layer), (62, "1"), (370, "-1"), (90, "4"), (70, "1")];
        e.extend(square);
        e.extend([(0, "HATCH"), (8, layer), (62, "1"), (370, "-1"), (10, "0"), (20, "0"), (30, "0"), (2, "SOLID"), (70, "1"), (71, "0")]);
        e.extend([(91, "1"), (92, "3"), (72, "0"), (73, "1"), (93, "4")]);
        e.extend(square);
        e.extend([(97, "0"), (75, "0"), (76, "1"), (98, "0")]);
        e
    };
    let table = [(0, "TABLE"), (2, "LAYER"), (0, "LAYER"), (2, "Walls"), (62, "7"), (6, "CONTINUOUS"), (370, "50"), (0, "ENDTAB")];
    let mut block = vec![(0, "BLOCK"), (2, "B"), (10, "0"), (20, "0")];
    block.extend(art("0"));
    block.push((0, "ENDBLK"));
    let insert = [(0, "INSERT"), (8, "0"), (2, "B"), (10, "0"), (20, "0")];
    for (default, paths) in [("50", 1), ("25", 2)] {
        let header = [(9, "$LWDEFAULT"), (370, default)];
        let doc = open(&drawing(&header, &table, &[], &art("Walls")), &points()).document;
        assert_eq!(leaves(&doc).len(), paths, "a layer of 50 with a default of {default}");
        // The insert is on layer 0, which has plain lines, and `Walls` still counts.
        let doc = open(&drawing(&header, &table, &block, &insert), &points()).document;
        let [symbol] = &doc.symbols[..] else { panic!("one block") };
        let mut found = 0;
        symbol.art.walk(&mut |n| found += usize::from(n.children().is_none()));
        assert_eq!(found, paths, "a block with a default of {default}");
    }
}

/// A binary DXF holds the groups of the ASCII one, with 1-byte (R12, R13) and 2-byte group codes and
/// with escaped (before 2007) and UTF-8 text, and opens as the same drawing.
#[test]
fn a_binary_export_reads_back_as_the_ascii_one() {
    let mut doc = Document::new(200.0, 100.0);
    let layer = doc.layers[0].id;
    Arc::make_mut(&mut doc.layers[0]).name = Some("Größe".into());
    let id = doc.alloc_id();
    let rect = shapes::rectangle(Rect::new(20.0, 20.0, 120.0, 70.0));
    let look = Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), Paint::solid(Color::rgb8(0, 0, 255)), 2.0);
    doc.insert(Some(layer), 0, Node::path(id, rect, look)).unwrap();
    for version in [crate::DxfVersion::R12, crate::DxfVersion::R13, crate::DxfVersion::R2004, crate::DxfVersion::R2018] {
        let ascii = crate::DxfOptions { version, unit: Unit::Points, region: doc.artboards[0].rect, ..crate::DxfOptions::default() };
        let binary = crate::DxfOptions { binary: true, ..ascii.clone() };
        let (ascii, binary) = (crate::export(&doc, &ascii).unwrap(), crate::export(&doc, &binary).unwrap());
        assert!(ascii.bytes.starts_with(b"  0"), "{version:?}: ASCII by default");
        assert!(binary.bytes.starts_with(BINARY_SENTINEL), "{version:?}");
        assert_eq!(craft_dxf::parse(&binary.bytes).unwrap(), craft_dxf::parse(&ascii.bytes).unwrap(), "{version:?}");
        assert_eq!(binary.warnings, ascii.warnings, "{version:?}");
        let (want, got) = (open(&ascii.bytes, &points()), open(&binary.bytes, &points()));
        let art = |r: &Imported| leaves(&r.document).iter().map(bounds).collect::<Vec<_>>();
        assert!(!art(&want).is_empty(), "{version:?}");
        assert_eq!(art(&got), art(&want), "{version:?}");
        let layers = |r: &Imported| r.document.layers.iter().map(|l| l.name.clone()).collect::<Vec<_>>();
        assert_eq!(layers(&got), layers(&want), "{version:?}");
        assert_eq!(got.warnings, want.warnings, "{version:?}");
    }
}

#[test]
fn a_lone_segment_reads_back_from_the_line_the_export_writes() {
    let mut doc = Document::new(200.0, 100.0);
    let layer = doc.layers[0].id;
    let mut b = kurbo::BezPath::new();
    b.move_to((20.0, 30.0));
    b.line_to((120.0, 70.0));
    let id = doc.alloc_id();
    let black = Appearance::basic(Paint::None, Paint::solid(Color::rgb8(0, 0, 0)), 1.0);
    doc.insert(Some(layer), 0, Node::path(id, craft_geom::PathData::from_bezpath(&b), black)).unwrap();
    for version in crate::DxfVersion::ALL.into_iter().filter(|v| v.r2000()) {
        let opts = crate::DxfOptions { version, unit: Unit::Points, region: doc.artboards[0].rect, ..crate::DxfOptions::default() };
        let out = crate::export(&doc, &opts).unwrap();
        assert!(std::str::from_utf8(&out.bytes).unwrap().contains("\nLINE\n"), "{version:?}");
        let back = open(&out.bytes, &points());
        let art = leaves(&back.document);
        assert_eq!(art.len(), 1, "{version:?}");
        let path = art[0].path_data().unwrap();
        assert_eq!(path.subpaths.len(), 1, "{version:?}");
        assert!(!path.subpaths[0].closed, "{version:?}");
        let shift = Affine::translate((0.0, 100.0 - height(&back.document)));
        let points = path_points(&art[0]);
        assert_eq!(points.len(), 17, "{version:?}: one segment");
        let ends = [shift * points[0], shift * points[16]];
        assert!(ends[0].distance(Point::new(20.0, 30.0)) < 1e-6 && ends[1].distance(Point::new(120.0, 70.0)) < 1e-6, "{version:?}: {ends:?}");
    }
}

/// Text in a font that is missing is set at the size its height is 0.7 of: the font that stands
/// in for it, whose capitals are not 0.7 of its size high, is not measured, so the size does not
/// depend on which font that is.
#[test]
fn text_in_a_missing_font_is_set_at_the_size_its_height_is_seven_tenths_of() {
    let font = format!("{}.ttf", crate::tests::MISSING_FAMILY);
    let tables = [(0, "TABLE"), (2, "STYLE"), (0, "STYLE"), (2, "Notes"), (3, font.as_str()), (0, "ENDTAB")];
    let e = [(0, "TEXT"), (10, "10"), (20, "10"), (40, "7"), (1, "Gap"), (7, "Notes")];
    let doc = open(&drawing(&[], &tables, &[], &e), &points()).document;
    let [text] = &leaves(&doc)[..] else { panic!() };
    let st = text_of(text).first_style();
    assert_eq!(st.font_family, crate::tests::MISSING_FAMILY);
    assert!((st.size * 0.7 - 7.0).abs() < 1e-9, "{}", st.size);
    let capitals = crate::tests::capital_height(&st);
    assert!((capitals - 7.0).abs() > 0.07, "the stand-in's capitals: {capitals} at {} pt", st.size);
}

/// Type comes back from a drawing the export wrote at the size it had: both measure the capitals
/// of the font it is set in, and both take 0.7 for a font that gives no cap height and for one
/// that is missing.
#[test]
fn type_keeps_its_size_through_export_and_import() {
    use vectorcraft_text::test_fonts::{HEIGHTLESS_FAMILY, height_font};
    vectorcraft_text::FontDb::global().add_font(height_font(false).unwrap());
    let default = vectorcraft_doc::CharStyle::default().font_family;
    for family in [default.as_str(), HEIGHTLESS_FAMILY, crate::tests::MISSING_FAMILY] {
        let mut doc = Document::new(200.0, 100.0);
        let style = vectorcraft_doc::CharStyle { size: 20.0, font_family: family.into(), ..Default::default() };
        let id = doc.alloc_id();
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), 0, Node::new(id, NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 50.0), "Plan A", style))))).unwrap();
        let opts = crate::DxfOptions {
            preserve: crate::Preserve::Editability,
            unit: Unit::Points,
            region: doc.artboards[0].rect,
            ..crate::DxfOptions::default()
        };
        let out = crate::export(&doc, &opts).unwrap();
        let back = leaves(&open(&out.bytes, &points()).document);
        let [text] = &back[..] else { panic!("{family}: {back:?}") };
        let st = text_of(text).first_style();
        assert_eq!(st.font_family, family);
        assert!((st.size - 20.0).abs() < 1e-6, "{family}: {}", st.size);
    }
}

#[test]
fn closed_control_point_splines_stay_closed_through_export_and_import() {
    // (explicitly closed, ends where it starts): coincident endpoints alone do not close a path.
    let cases = [(true, true), (true, false), (false, true), (false, false)];
    let mut doc = Document::new(200.0, 100.0);
    let layer = doc.layers[0].id;
    for (i, &(closed, returns)) in cases.iter().enumerate() {
        let mut b = kurbo::BezPath::new();
        b.move_to((20.0, 20.0));
        b.curve_to((80.0, 0.0), (80.0, 80.0), (20.0, 80.0));
        if returns {
            b.curve_to((0.0, 80.0), (0.0, 20.0), (20.0, 20.0));
        }
        if closed {
            b.close_path();
        }
        let id = doc.alloc_id();
        let black = Appearance::basic(Paint::None, Paint::solid(Color::rgb8(0, 0, 0)), 1.0);
        doc.insert(Some(layer), i, Node::path(id, craft_geom::PathData::from_bezpath(&b), black)).unwrap();
    }
    for version in crate::DxfVersion::ALL.into_iter().filter(|v| *v >= crate::DxfVersion::R13) {
        let opts = crate::DxfOptions { version, unit: Unit::Points, region: doc.artboards[0].rect, ..crate::DxfOptions::default() };
        let out = crate::export(&doc, &opts).unwrap();
        let text = std::str::from_utf8(&out.bytes).unwrap();
        assert_eq!(text.matches("\nSPLINE\n").count(), cases.len(), "{version:?}: curves are written as SPLINE entities");
        let back = leaves(&open(&out.bytes, &points()).document);
        assert_eq!(back.len(), cases.len(), "{version:?}");
        for (n, &(closed, returns)) in back.iter().zip(&cases) {
            let path = n.path_data().unwrap();
            assert_eq!(path.subpaths.len(), 1, "{version:?}");
            assert_eq!(path.subpaths[0].closed, closed, "{version:?}: closed {closed}, returns {returns}");
        }
    }
}

#[test]
fn info_lists_layers_layouts_and_version() {
    let tables = [(0, "TABLE"), (2, "LAYER"), (0, "LAYER"), (2, "0"), (62, "7"), (0, "LAYER"), (2, "Walls"), (62, "1"), (0, "ENDTAB")];
    let i = info(&drawing(&[(9, "$ACADVER"), (1, "AC1015"), (9, "$INSUNITS"), (70, "6")], &tables, &[], LINE)).unwrap();
    assert_eq!(i.version, "2000");
    assert_eq!(i.units, "Meters");
    assert_eq!((i.unit, i.scale), (Unit::Meters, 1.0));
    assert_eq!(i.layers, ["0", "Walls"]);
    assert_eq!(i.layouts, ["Model"]);
    assert!(info(b"not a drawing").is_err());
}

#[test]
fn entities_extruded_along_minus_z_are_mirrored() {
    let e = [(0, "CIRCLE"), (10, "50"), (20, "0"), (40, "10"), (210, "0"), (220, "0"), (230, "-1")];
    let doc = open(&entities(&e), &points()).document;
    let b = bounds(&leaves(&doc)[0]);
    assert!((b.center().x + 50.0).abs() < 1e-6, "the centre's x is mirrored: {b:?}");
}

/// A drawing with one paper block record (handle `A`) and a LAYOUT object per name.
fn with_layouts(names: &[String]) -> Vec<u8> {
    let mut s = String::from(
        "  0\nSECTION\n  2\nTABLES\n  0\nTABLE\n  2\nBLOCK_RECORD\n  0\nBLOCK_RECORD\n  5\nA\n  2\n*Paper_Space\n  0\nENDTAB\n  0\nENDSEC\n  0\nSECTION\n  2\nOBJECTS\n",
    );
    for n in names {
        s.push_str(&format!("  0\nLAYOUT\n100\nAcDbLayout\n  1\n{n}\n330\nA\n"));
    }
    s.push_str("  0\nENDSEC\n  0\nEOF\n");
    s.into_bytes()
}

#[test]
fn many_paper_layouts_are_read_in_linear_time() {
    let names: Vec<String> = (0..10_000).map(|i| format!("L{i}")).collect();
    let bytes = with_layouts(&names);
    reader::LAYOUT_NAME_COMPARISONS.with(|c| c.set(0));
    let info = info(&bytes).unwrap();
    let compared = reader::LAYOUT_NAME_COMPARISONS.with(std::cell::Cell::get);
    assert_eq!(info.layouts.len(), names.len() + 1);
    assert!(compared <= names.len(), "layout de-duplication compared {compared} names for {} layouts", names.len());
}

#[test]
fn paper_layout_names_are_unique_ignoring_case() {
    let names = ["Layout1", "LAYOUT1", "Other"].map(String::from);
    let info = info(&with_layouts(&names)).unwrap();
    assert_eq!(info.layouts, ["Model", "Layout1", "Other"]);
}

#[test]
fn many_array_inserts_of_a_missing_block_stay_bounded() {
    let one = [(0, "INSERT"), (8, "0"), (2, "NOPE"), (10, "0"), (20, "0"), (70, "100"), (71, "100"), (44, "1"), (45, "1")];
    let e: Vec<(i32, &str)> = (0..3000).flat_map(|_| one).collect();
    let bytes = entities(&e);
    let tags = craft_dxf::parse(&bytes).unwrap();
    let d = reader::Drawing::read(craft_dxf::model::Document::read(&tags));
    let model = d.layout("Model").or(d.layouts.first()).unwrap();
    let mut conv = entity::Converter::default();
    let items = conv.items(&d.layout_records(model));
    assert_eq!(items.len(), 3000);
    let total: usize = items.iter().map(|i| if let entity::Geom::Insert(ins) = &i.geom { ins.cells.len() } else { 0 }).sum();
    assert!(total <= 2_000_000 + 3000, "total cells materialised: {total}");
    assert!(conv.warnings.iter().any(|w| w.contains("array inserts")), "{:?}", conv.warnings);
}

#[test]
fn dashed_lines_past_the_dash_budget_are_drawn_solid() {
    // 600 lines of a two-length linetype: 1,200 dash lengths, past the 1,000 tests import with.
    let tables = [(0, "TABLE"), (2, "LTYPE"), (0, "LTYPE"), (2, "DASHED"), (73, "2"), (40, "15"), (49, "10"), (49, "-5"), (0, "ENDTAB")];
    let line = [(0, "LINE"), (6, "DASHED"), (10, "0"), (20, "0"), (11, "100"), (21, "0")];
    let e: Vec<(i32, &str)> = (0..600).flat_map(|_| line).collect();
    let r = open(&drawing(&[], &tables, &[], &e), &points());
    let (mut dashed, mut solid, mut kept) = (0, 0, 0);
    r.document.walk(|n| {
        if let NodeKind::Path { .. } = n.kind {
            match n.appearance.stroke().and_then(|s| s.dash.as_ref()) {
                Some(d) => {
                    dashed += 1;
                    kept += d.pattern.len();
                }
                None => solid += 1,
            }
        }
    });
    assert_eq!(dashed + solid, 600);
    assert!(dashed > 0 && solid > 0, "{dashed} dashed, {solid} solid");
    assert!(kept <= 1_000, "{kept} dash lengths kept");
    assert!(r.warnings.iter().any(|w| w.contains("drawn solid")), "{:?}", r.warnings);
}

/// The bytes of text in the document's text objects.
fn text_bytes(doc: &Document) -> usize {
    let mut bytes = 0;
    doc.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            bytes += t.runs.iter().map(|r| r.text.len()).sum::<usize>();
        }
    });
    bytes
}

#[test]
fn text_copied_into_array_cells_stops_at_the_text_budget() {
    // 1,000 characters of text in an anonymous block placed 10 × 10: 100 KB of copies, past the
    // 64 KB tests import with.
    let long = "x".repeat(1000);
    let blocks =
        [(0, "BLOCK"), (2, "*U1"), (70, "1"), (10, "0"), (20, "0"), (0, "TEXT"), (10, "0"), (20, "0"), (40, "1"), (1, long.as_str()), (0, "ENDBLK")];
    let insert = [(0, "INSERT"), (2, "*U1"), (10, "0"), (20, "0"), (70, "10"), (71, "10"), (44, "1"), (45, "1")];
    let r = open(&drawing(&[], &[], &blocks, &insert), &points());
    let bytes = text_bytes(&r.document);
    assert!(bytes > 0, "some copies are kept");
    assert!(bytes <= 64 << 10, "{bytes} bytes of text");
    assert!(r.warnings.iter().any(|w| w.contains("64 MB of text")), "{:?}", r.warnings);
}

#[test]
fn a_text_style_naming_an_overlong_font_family_takes_the_default() {
    let family = "F".repeat(10_000);
    let tables = [(0, "TABLE"), (2, "STYLE"), (0, "STYLE"), (2, "Big"), (3, "x.ttf"), (1001, "ACAD"), (1000, family.as_str()), (0, "ENDTAB")];
    let e = [(0, "TEXT"), (10, "0"), (20, "0"), (40, "1"), (1, "Hi"), (7, "Big")];
    let doc = open(&drawing(&[], &tables, &[], &e), &points()).document;
    let mut families = vec![];
    doc.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            families.extend(t.runs.iter().map(|r| r.style.font_family.clone()));
        }
    });
    assert_eq!(families, [vectorcraft_doc::CharStyle::default().font_family]);
}

#[test]
fn symbol_instances_of_a_long_block_name_stop_at_the_text_budget() {
    // A 1,000-byte block name placed 10 × 10: each instance keeps its own copy of the name.
    let name = "N".repeat(1000);
    let blocks = [(0, "BLOCK"), (2, name.as_str()), (10, "0"), (20, "0"), (0, "LINE"), (10, "0"), (20, "0"), (11, "1"), (21, "0"), (0, "ENDBLK")];
    let insert = [(0, "INSERT"), (2, name.as_str()), (10, "0"), (20, "0"), (70, "10"), (71, "10"), (44, "2"), (45, "2")];
    let r = open(&drawing(&[], &[], &blocks, &insert), &points());
    let mut instances = 0;
    r.document.walk(|n| {
        if let NodeKind::SymbolInstance { .. } = n.kind {
            instances += 1;
        }
    });
    assert!(instances > 0 && instances < 100, "{instances} instances");
    assert!(r.warnings.iter().any(|w| w.contains("64 MB of text")), "{:?}", r.warnings);
}

#[test]
fn arrays_of_blocks_of_hidden_art_stop_at_the_work_budget() {
    // 500 lines on a hidden layer in an anonymous block placed 50 × 50: they make nothing, but
    // each placement looks at all of them (1,250,000 items, past the 1,000,000 tests import with).
    let tables = [(0, "TABLE"), (2, "LAYER"), (0, "LAYER"), (2, "Off"), (70, "0"), (62, "-1"), (0, "ENDTAB")];
    let mut blocks = vec![(0, "BLOCK"), (2, "*U1"), (70, "1"), (10, "0"), (20, "0")];
    for _ in 0..500 {
        blocks.extend([(0, "LINE"), (8, "Off"), (10, "0"), (20, "0"), (11, "1"), (21, "0")]);
    }
    blocks.push((0, "ENDBLK"));
    let insert = [(0, "INSERT"), (2, "*U1"), (10, "0"), (20, "0"), (70, "50"), (71, "50"), (44, "1"), (45, "1")];
    let r = open(&drawing(&[], &tables, &blocks, &insert), &points());
    assert!(r.warnings.iter().any(|w| w.contains("too much work")), "{:?}", r.warnings);
}

#[test]
fn dashed_compound_paths_charge_every_copy_of_their_pattern() {
    // 100 pattern hatches of 9 loops in a two-length linetype: each keeps its dashes on the
    // compound path and on each loop, 2,000 dash lengths, past the 1,000 tests import with.
    let tables = [(0, "TABLE"), (2, "LTYPE"), (0, "LTYPE"), (2, "DASHED"), (73, "2"), (40, "15"), (49, "10"), (49, "-5"), (0, "ENDTAB")];
    let corners = ["0", "10", "20", "30", "40", "50", "60", "70", "80", "90"];
    let mut hatch = vec![(0, "HATCH"), (6, "DASHED"), (10, "0"), (20, "0"), (30, "0"), (2, "ANSI31"), (70, "0"), (71, "0"), (91, "9")];
    for i in 0..9 {
        let (a, b) = (corners[i], corners[i + 1]);
        hatch.extend([
            (92, "2"),
            (72, "0"),
            (73, "1"),
            (93, "4"),
            (10, a),
            (20, "0"),
            (10, b),
            (20, "0"),
            (10, b),
            (20, "5"),
            (10, a),
            (20, "5"),
            (97, "0"),
        ]);
    }
    hatch.extend([(75, "0"), (76, "1"), (98, "0")]);
    let e: Vec<(i32, &str)> = (0..100).flat_map(|_| hatch.iter().copied()).collect();
    let r = open(&drawing(&[], &tables, &[], &e), &points());
    let (mut compounds, mut kept) = (0, 0);
    r.document.walk(|n| {
        compounds += usize::from(matches!(n.kind, NodeKind::Compound { .. }));
        kept += n.appearance.stroke().and_then(|s| s.dash.as_ref()).map_or(0, |d| d.pattern.len());
    });
    assert_eq!(compounds, 100, "{:?}", r.warnings);
    assert!(kept > 0 && kept <= 1_000, "{kept} dash lengths kept");
    assert!(r.warnings.iter().any(|w| w.contains("drawn solid")), "{:?}", r.warnings);
}

#[test]
fn symbols_of_a_long_block_name_stop_at_the_text_budget() {
    // A 1,000-byte block name inserted in 100 colours its art takes: a symbol per colour, each
    // keeping its own copy of the name, past the 64 KB tests import with.
    let name = "N".repeat(1000);
    let blocks = [
        (0, "BLOCK"),
        (2, name.as_str()),
        (10, "0"),
        (20, "0"),
        (0, "LINE"),
        (8, "0"),
        (62, "0"),
        (10, "0"),
        (20, "0"),
        (11, "1"),
        (21, "0"),
        (0, "ENDBLK"),
    ];
    let colours: Vec<String> = (1..=100).map(|c| c.to_string()).collect();
    let inserts: Vec<(i32, &str)> =
        colours.iter().flat_map(|c| [(0, "INSERT"), (2, name.as_str()), (62, c.as_str()), (10, "0"), (20, "0")]).collect();
    let r = open(&drawing(&[], &[], &blocks, &inserts), &points());
    let mut bytes: usize = r.document.symbols.iter().map(|s| s.name.len()).sum();
    r.document.walk(|n| {
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            bytes += symbol.len();
        }
    });
    assert!(!r.document.symbols.is_empty());
    assert!(bytes <= 64 << 10, "{bytes} bytes of symbol names");
    assert!(r.warnings.iter().any(|w| w.contains("64 MB of text")), "{:?}", r.warnings);
}
