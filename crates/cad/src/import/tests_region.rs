//! Regions: solid-modeler data in text (ciphered or not, lines split over groups 1 and 3) and in
//! binary form (the ACDSDATA section) comes in as one filled path of the region's loops; lines,
//! circles, ellipses and spline edges keep their shape, coedge and edge senses are followed, a
//! body's transform is applied, and damaged data is left out without hanging.

use kurbo::{BezPath, Shape};
use vectorcraft_doc::{Document, Node, NodeKind, Unit};
use vectorcraft_geom::{FillRule, Point, Rect};

use super::*;

/// A curve an edge runs along.
#[derive(Clone)]
enum Curve {
    Line,
    /// A circle about the z axis (`-z`: clockwise) of this centre and radius.
    Circle {
        c: [f64; 2],
        r: f64,
        down: bool,
    },
    /// A curve record's text after its first three values.
    Raw(String),
}

/// An edge of a loop, from `a` to `b` as the loop runs it. `flip`: the edge is stored from `b`
/// to `a` and the coedge runs it reversed; `against`: the edge also runs against its curve.
#[derive(Clone)]
struct E {
    a: [f64; 2],
    b: [f64; 2],
    curve: Curve,
    flip: bool,
    against: bool,
}

fn line(a: [f64; 2], b: [f64; 2]) -> E {
    E { a, b, curve: Curve::Line, flip: false, against: false }
}

fn circle(c: [f64; 2], r: f64, down: bool) -> E {
    let p = [c[0] + r, c[1]];
    E { a: p, b: p, curve: Curve::Circle { c, r, down }, flip: false, against: false }
}

fn square(lo: f64, hi: f64) -> Vec<E> {
    vec![line([lo, lo], [hi, lo]), line([hi, lo], [hi, hi]), line([hi, hi], [lo, hi]), line([lo, hi], [lo, lo])]
}

/// Text data (version 700) of one face with `loops`, placed by `transform` (12 numbers and a
/// scale) when given.
fn sat(loops: &[Vec<E>], transform: Option<&str>) -> String {
    let mut recs: Vec<String> = vec![];
    let xf = if transform.is_some() { "$5" } else { "$-1" };
    recs.push(format!("body $-1 -1 $-1 $1 $-1 {xf}"));
    recs.push("lump $-1 -1 $-1 $-1 $2 $0".into());
    recs.push("shell $-1 -1 $-1 $-1 $-1 $3 $-1 $1".into());
    recs.push("face $-1 -1 $-1 $-1 $6 $2 $-1 $4 forward single".into());
    recs.push("plane-surface $-1 -1 $-1 0 0 0 0 0 1 1 0 0 forward_v I I I I".into());
    recs.push(format!("transform $-1 -1 $-1 {} no_rotate no_reflect no_shear", transform.unwrap_or("1 0 0 0 1 0 0 0 1 0 0 0 1")));
    let mut base = 6;
    for (l, edges) in loops.iter().enumerate() {
        let next_loop = if l + 1 < loops.len() { format!("${}", base + 1 + 7 * edges.len()) } else { "$-1".into() };
        recs.push(format!("loop $-1 -1 $-1 {next_loop} ${} $3", base + 1));
        let n = edges.len();
        for (j, e) in edges.iter().enumerate() {
            let at = |k: usize| base + 1 + 7 * k;
            let i = at(j);
            let (coedge, edge, sv, ev, sp, ep, cv) = (i, i + 1, i + 2, i + 3, i + 4, i + 5, i + 6);
            let (start, end) = if e.flip { (e.b, e.a) } else { (e.a, e.b) };
            let ev = if start == end { sv } else { ev };
            let sense = |r: bool| if r { "reversed" } else { "forward" };
            recs.push(format!("coedge $-1 -1 $-1 ${} ${} $-1 ${edge} {} ${base} $-1", at((j + 1) % n), at((j + n - 1) % n), sense(e.flip)));
            recs.push(format!("edge $-1 -1 $-1 ${sv} 0 ${ev} 1 ${coedge} ${cv} {} @7 unknown", sense(e.against)));
            recs.push(format!("vertex $-1 -1 $-1 ${edge} ${sp}"));
            recs.push(format!("vertex $-1 -1 $-1 ${edge} ${ep}"));
            recs.push(format!("point $-1 -1 $-1 {} {} 0", start[0], start[1]));
            recs.push(format!("point $-1 -1 $-1 {} {} 0", end[0], end[1]));
            recs.push(match &e.curve {
                Curve::Line => format!("straight-curve $-1 -1 $-1 {} {} 0 {} {} 0 I I", start[0], start[1], end[0] - start[0], end[1] - start[1]),
                Curve::Circle { c, r, down } => {
                    format!("ellipse-curve $-1 -1 $-1 {} {} 0 0 0 {} {r} 0 0 1 I I", c[0], c[1], if *down { -1 } else { 1 })
                }
                Curve::Raw(s) => s.clone(),
            });
        }
        base += 1 + 7 * n;
    }
    let mut s = String::from("700 0 1 0\n9 Synthetic 3 ASM 4 none\n1 9.9999999999999995e-07 1e-10\n");
    for r in recs {
        s.push_str(&r);
        s.push_str(" #\n");
    }
    s.push_str("End-of-ACIS-data\n");
    s
}

/// DXF's cipher of text data: each printable character mapped, a space after each caret.
fn encipher(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        let m = match c {
            ' ' | '\n' => c,
            '@'..='_' => char::from(159 - c as u8),
            c => char::from(c as u8 ^ 0x5F),
        };
        out.push(m);
        if m == '^' {
            out.push(' ');
        }
    }
    out
}

/// A drawing of `version` with `entities` and, when given, an ACDSDATA section.
fn drawing(version: &str, entities: &[(i32, String)], acds: &[(i32, String)]) -> Vec<u8> {
    let mut s = format!("  0\nSECTION\n  2\nHEADER\n  9\n$ACADVER\n  1\n{version}\n  0\nENDSEC\n  0\nSECTION\n  2\nENTITIES\n");
    let put = |pairs: &[(i32, String)], s: &mut String| {
        for (c, v) in pairs {
            s.push_str(&format!("{c:>3}\n{v}\n"));
        }
    };
    put(entities, &mut s);
    s.push_str("  0\nENDSEC\n");
    if !acds.is_empty() {
        s.push_str("  0\nSECTION\n  2\nACDSDATA\n");
        put(acds, &mut s);
        s.push_str("  0\nENDSEC\n");
    }
    s.push_str("  0\nEOF\n");
    s.into_bytes()
}

/// A REGION entity holding `lines` of text data (`split`: each line over 40 characters goes on
/// in group 3 from inside a word).
fn region_text(lines: &str, split: bool) -> Vec<(i32, String)> {
    let mut e = vec![
        (0, "REGION".to_string()),
        (5, "2A".into()),
        (8, "0".into()),
        (100, "AcDbEntity".into()),
        (100, "AcDbModelerGeometry".into()),
        (70, "1".into()),
    ];
    for l in lines.lines() {
        let b = l.as_bytes();
        let cut = (40..b.len()).find(|&i| !b[i - 1].is_ascii_whitespace() && !b[i].is_ascii_whitespace());
        if let Some(at) = cut.filter(|_| split) {
            e.push((1, l[..at].to_string()));
            e.push((3, l[at..].to_string()));
        } else {
            e.push((1, l.to_string()));
        }
    }
    e
}

fn points() -> ImportOptions {
    ImportOptions { unit: Some(Unit::Points), scale: Some(1.0), center: false, ..ImportOptions::default() }
}

/// Every leaf path of the document as one path, in document coordinates.
fn outline(doc: &Document) -> BezPath {
    let mut bp = BezPath::new();
    doc.walk(|n: &Node| {
        if let NodeKind::Path { path, .. } = &n.kind {
            bp.extend(path.to_bezpath());
        }
    });
    bp
}

/// Inside the path by the even-odd rule.
fn filled(bp: &BezPath, p: Point) -> bool {
    bp.winding(p) % 2 != 0
}

/// The region (drawing `x, y`) is filled at `inside` and not at `outside`.
fn check(doc: &Document, inside: &[[f64; 2]], outside: &[[f64; 2]]) {
    let h = doc.artboards[0].rect.height();
    let (bp, at) = (outline(doc), |p: &[f64; 2]| Point::new(p[0], h - p[1]));
    for p in inside {
        assert!(filled(&bp, at(p)), "{p:?} should be filled");
    }
    for p in outside {
        assert!(!filled(&bp, at(p)), "{p:?} should be empty");
    }
}

/// The only top-level object: filled, without a stroke.
fn filled_object(doc: &Document) -> Node {
    let [n] = &doc.layers[0].children().unwrap()[..] else { panic!("{:?}", doc.layers[0].children()) };
    assert!(n.appearance.fill().is_some_and(|f| !f.paint.is_none()), "regions are filled");
    assert!(n.appearance.stroke().is_none_or(|s| s.paint.is_none()), "regions have no stroke");
    n.as_ref().clone()
}

fn square_with_hole() -> Vec<Vec<E>> {
    vec![square(0.0, 100.0), vec![circle([50.0, 50.0], 20.0, true)]]
}

#[test]
fn ciphered_text_data_comes_in_as_a_filled_path_with_its_hole() {
    let text = encipher(&sat(&square_with_hole(), None));
    let r = import(&drawing("AC1015", &region_text(&text, false), &[]), &points()).unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let n = filled_object(&r.document);
    let NodeKind::Compound { rule, .. } = &n.kind else { panic!("{:?}", n.kind) };
    assert_eq!(*rule, FillRule::EvenOdd);
    assert!((n.geometric_bounds().unwrap().area() - 10_000.0).abs() < 1e-6);
    check(&r.document, &[[10.0, 10.0], [50.0, 75.0], [90.0, 50.0]], &[[50.0, 50.0], [60.0, 55.0], [110.0, 50.0]]);
    // The hole is a circle.
    let h = r.document.artboards[0].rect.height();
    let bp = outline(&r.document);
    let centre = Point::new(50.0, h - 50.0);
    let on_hole: Vec<f64> = bp.segments().map(|s| kurbo::ParamCurve::eval(&s, 0.5).distance(centre)).filter(|d| *d < 30.0).collect();
    assert!(!on_hole.is_empty() && on_hole.iter().all(|d| (d - 20.0).abs() < 1e-3), "{on_hole:?}");
}

#[test]
fn plain_text_split_over_groups_one_and_three_reads_alike() {
    let text = sat(&square_with_hole(), None);
    let r = import(&drawing("AC1021", &region_text(&text, true), &[]), &points()).unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    filled_object(&r.document);
    check(&r.document, &[[10.0, 10.0]], &[[50.0, 50.0]]);
    // Before version 700 a record starts with its attribute alone.
    let old: String = text.replacen("700 0 1 0", "400 0 1 0", 1).lines().map(|l| format!("{}\n", l.replacen(" $-1 -1 $-1 ", " $-1 ", 1))).collect();
    assert!(old.contains("body $-1 $1 $-1 $-1 #"), "{old}");
    let r = import(&drawing("AC1012", &region_text(&old, false), &[]), &points()).unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    check(&r.document, &[[10.0, 10.0]], &[[50.0, 50.0]]);
}

/// Binary data of the same records: tagged values, type names in parts.
fn sab(text: &str) -> Vec<u8> {
    let mut b = b"ACIS BinaryFile".to_vec();
    for v in [700u32, 0, 1, 0] {
        b.extend(v.to_le_bytes());
    }
    let string = |b: &mut Vec<u8>, tag: u8, s: &str| {
        b.push(tag);
        b.push(u8::try_from(s.len()).unwrap());
        b.extend(s.as_bytes());
    };
    string(&mut b, 0x07, "Synthetic");
    b.push(0x06);
    b.extend(1.0f64.to_le_bytes());
    for line in text.lines().skip(3) {
        if line.starts_with("End-of") {
            break;
        }
        let mut words = line.split_whitespace().peekable();
        let kind = words.next().unwrap();
        let parts: Vec<&str> = kind.split('-').collect();
        for (i, p) in parts.iter().enumerate() {
            string(&mut b, if i + 1 == parts.len() { 0x0D } else { 0x0E }, p);
        }
        while let Some(w) = words.next() {
            match w {
                "#" => {}
                "forward" | "forward_v" => b.push(0x0B),
                "reversed" | "reversed_v" => b.push(0x0A),
                "{" => b.push(0x0F),
                "}" => b.push(0x10),
                w if w.starts_with('$') => {
                    b.push(0x0C);
                    b.extend(w[1..].parse::<i32>().unwrap().to_le_bytes());
                }
                w if w.starts_with('@') => {
                    let s = words.next().unwrap();
                    string(&mut b, 0x07, s);
                }
                w => match w.parse::<f64>() {
                    Ok(v) => {
                        b.push(0x06);
                        b.extend(v.to_le_bytes());
                    }
                    Err(_) => string(&mut b, 0x07, w),
                },
            }
        }
        b.push(0x11);
    }
    for p in ["End", "of", "ASM"] {
        string(&mut b, 0x0E, p);
    }
    string(&mut b, 0x0D, "data");
    b
}

/// An ACDSDATA record holding `bytes` for the entity with handle 2A, in 50-byte chunks.
fn acds(bytes: &[u8]) -> Vec<(i32, String)> {
    let mut a = vec![
        (0, "ACDSRECORD".to_string()),
        (90, "1".into()),
        (2, "AcDbDs::ID".into()),
        (280, "10".into()),
        (320, "2A".into()),
        (2, "ASM_Data".into()),
        (280, "15".into()),
        (94, bytes.len().to_string()),
    ];
    for c in bytes.chunks(50) {
        a.push((310, c.iter().map(|b| format!("{b:02X}")).collect()));
    }
    a
}

/// Binary data for a synthetic square REGION with handle 2A.
pub(super) fn square_acds(lo: f64, hi: f64) -> Vec<(i32, String)> {
    acds(&sab(&sat(&[square(lo, hi)], None)))
}

#[test]
fn binary_data_in_the_acdsdata_section_reads_alike() {
    let bytes = sab(&sat(&square_with_hole(), None));
    let e = vec![(0, "REGION".to_string()), (5, "2A".into()), (8, "0".into()), (100, "AcDbModelerGeometry".into()), (290, "0".into())];
    // ASM's signature in place of ACIS's, as DXF 2018 may write it.
    let asm = [b"ASM BinaryFile4".as_slice(), &bytes[b"ACIS BinaryFile".len()..]].concat();
    for data in [&bytes, &asm] {
        let r = import(&drawing("AC1032", &e, &acds(data)), &points()).unwrap();
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        filled_object(&r.document);
        check(&r.document, &[[10.0, 10.0], [50.0, 75.0]], &[[50.0, 50.0]]);
    }
    // Without its data the region is left out and listed.
    let r = import(&drawing("AC1027", &e, &[]), &points()).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("1 REGION")), "{:?}", r.warnings);
    // Data shorter than its declared size is left out and listed too.
    let mut short = acds(&bytes);
    short[7].1 = (bytes.len() + 1).to_string();
    let r = import(&drawing("AC1032", &e, &short), &points()).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("1 REGION")), "{:?}", r.warnings);
    // A chunk with an odd number of digits or a character that is not a hex digit fails to read.
    let mut out = Vec::new();
    assert!(super::reader::hex_bytes("0aFf", &mut out));
    assert_eq!(out, [0x0A, 0xFF]);
    for hex in ["0aF", "0aZZ", "0 aF"] {
        assert!(!super::reader::hex_bytes(hex, &mut Vec::new()), "{hex}");
    }
    // Data longer than the limit is left out, unless its declared size cuts it within the limit.
    let sized = |len: usize, size: Option<usize>| super::reader::sized_region(vec![7; len], size, 8).map(|b| b.len());
    assert_eq!(sized(10, None), None);
    assert_eq!(sized(10, Some(9)), None);
    assert_eq!(sized(10, Some(11)), None);
    assert_eq!(sized(10, Some(5)), Some(5));
    assert_eq!(sized(8, None), Some(8));
}

/// A drawing the export writes (R2000, millimetres) with a region added to its entities.
#[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
fn exported_with_region() -> Vec<u8> {
    let d = Document::new(200.0, 200.0);
    let o =
        crate::DxfOptions { version: crate::DxfVersion::R2000, region: d.artboards[0].rect, unit: Unit::Millimeters, ..crate::DxfOptions::default() };
    let dxf = String::from_utf8(crate::export(&d, &o).unwrap().bytes).unwrap();
    let mut region = String::new();
    for (c, v) in region_text(&encipher(&sat(&square_with_hole(), None)), false) {
        let v = if c == 5 { "FFF0".to_string() } else { v };
        region.push_str(&format!("{c:>3}\n{v}\n"));
    }
    let at = dxf.find("ENTITIES\n").unwrap() + "ENTITIES\n".len();
    format!("{}{region}{}", &dxf[..at], &dxf[at..]).into_bytes()
}

/// The converter writes a region's data as text in a 2004 drawing and as binary data in the
/// ACDSDATA section of a 2013 one; both come in as the DXF does.
#[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
#[test]
fn regions_in_dwg_drawings_come_in_from_text_and_binary_data() {
    crate::dwg::allow_in_process();
    let dxf = exported_with_region();
    let o = ImportOptions { unit: Some(Unit::Millimeters), scale: Some(1.0), center: false, ..ImportOptions::default() };
    let want = import(&dxf, &o).unwrap();
    assert!(want.warnings.is_empty(), "{:?}", want.warnings);
    let want = filled_object(&want.document).geometric_bounds().unwrap();
    for version in ["AC1018", "AC1027"] {
        let dwg = craft_dwg::dxf_to_dwg_as(&dxf, version).unwrap();
        let back = craft_dwg::dwg_to_dxf(&dwg).unwrap();
        let binary = String::from_utf8_lossy(&back).contains("ACDSDATA");
        assert_eq!(binary, version == "AC1027", "{version}: the data's form");
        let r = import(&dwg, &o).unwrap();
        assert!(!r.warnings.iter().any(|w| w.contains("REGION")), "{version}: {:?}", r.warnings);
        let got = filled_object(&r.document).geometric_bounds().unwrap();
        assert!((got.area() - want.area()).abs() < 1e-6 && got.origin().distance(want.origin()) < 1e-6, "{version}: {got:?} {want:?}");
        let mm = 72.0 / 25.4;
        check_at(&r.document, mm, &[[10.0, 10.0], [50.0, 75.0]], &[[50.0, 50.0]]);
    }
}

/// [`check`] for art at `k` points per drawing unit.
#[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
fn check_at(doc: &Document, k: f64, inside: &[[f64; 2]], outside: &[[f64; 2]]) {
    let scale = |ps: &[[f64; 2]]| ps.iter().map(|p| [p[0] * k, p[1] * k]).collect::<Vec<_>>();
    check(doc, &scale(inside), &scale(outside));
}

#[test]
fn reversed_coedges_and_edges_run_their_curves_backwards() {
    // A quarter of a circle from (100, 0) to (0, 100): on a counter-clockwise circle run along
    // it, or on a clockwise one run against it, with the edge stored either way round.
    for (down, flip, against) in [(false, true, true), (true, false, true), (true, true, false), (false, false, false)] {
        let quarter = E { a: [100.0, 0.0], b: [0.0, 100.0], curve: Curve::Circle { c: [0.0, 0.0], r: 100.0, down }, flip, against };
        let flipped_line = E { flip: true, against: true, ..line([0.0, 100.0], [0.0, 0.0]) };
        let quadrant = vec![line([0.0, 0.0], [100.0, 0.0]), quarter, flipped_line];
        let r = import(&drawing("AC1015", &region_text(&sat(&[quadrant], None), false), &[]), &points()).unwrap();
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        // A quarter disc, not the three quarters the other way round.
        check(&r.document, &[[20.0, 20.0], [10.0, 50.0], [65.0, 65.0]], &[[80.0, 80.0], [-50.0, 50.0], [50.0, -50.0]]);
        let b = filled_object(&r.document).geometric_bounds().unwrap();
        assert!((b.width() - 100.0).abs() < 1e-6 && (b.height() - 100.0).abs() < 1e-6, "{down} {flip} {against}: {b:?}");
    }
}

#[test]
fn a_spline_edge_keeps_only_its_part_of_the_curve() {
    // A parabola from (0, 0) through (100, -50) to (200, 0); the edge runs its first half,
    // stored from its end and run reversed.
    let curve = "intcurve-curve $-1 -1 $-1 forward { exactcur 0 nubs 2 open 2 0 2 1 2 0 0 0 100 -100 0 200 0 0 0 } I I".to_string();
    let half = E { a: [0.0, 0.0], b: [100.0, -50.0], curve: Curve::Raw(curve), flip: true, against: true };
    let shape = vec![half, line([100.0, -50.0], [100.0, 50.0]), line([100.0, 50.0], [0.0, 0.0])];
    let r = import(&drawing("AC1015", &region_text(&sat(&[shape], None), false), &[]), &points()).unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let b = filled_object(&r.document).geometric_bounds().unwrap();
    assert!((b.width() - 100.0).abs() < 1e-6, "only the first half of the curve: {b:?}");
    assert!((b.height() - 100.0).abs() < 1e-6, "down to the curve's midpoint: {b:?}");
    // Below the chord from (0, 0) to (100, -50), above the curve.
    check(&r.document, &[[50.0, -30.0], [90.0, 0.0]], &[[50.0, -45.0], [150.0, 0.0]]);
}

#[test]
fn a_spline_edge_warns_when_an_endpoint_lies_on_separate_parts_of_its_curve() {
    // The first and last spans both pass through (0, 0), away from their ends.
    let curve = "intcurve-curve $-1 -1 $-1 forward { exactcur 0 nubs 1 open 4 0 2 1 1 2 1 3 2 -100 -100 0 100 100 0 -100 100 0 100 -100 0 } I I";
    for back in [false, true] {
        let (a, b) = if back { ([100.0, 100.0], [0.0, 0.0]) } else { ([0.0, 0.0], [100.0, 100.0]) };
        let edge = E { a, b, curve: Curve::Raw(curve.into()), flip: false, against: back };
        let shape = vec![edge, line(b, [100.0, 0.0]), line([100.0, 0.0], a)];
        let r = import(&drawing("AC1015", &region_text(&sat(&[shape], None), false), &[]), &points()).unwrap();
        assert_eq!(r.warnings, ["region edges on curves that cross themselves may come in along the wrong part of the curve"]);
        assert!(!outline(&r.document).elements().is_empty());
    }
}

#[test]
fn a_spline_edge_warns_when_an_endpoint_is_at_one_cubic_spans_crossing() {
    let curve = "intcurve-curve $-1 -1 $-1 forward { exactcur 0 nubs 3 open 2 0 3 1 3 36 -18 0 -28 26 0 -28 -26 0 36 18 0 } I I";
    let edge = E { a: [0.0, 0.0], b: [36.0, 18.0], curve: Curve::Raw(curve.into()), flip: false, against: false };
    let shape = vec![edge, line([36.0, 18.0], [36.0, 0.0]), line([36.0, 0.0], [0.0, 0.0])];
    let r = import(&drawing("AC1015", &region_text(&sat(&[shape], None), false), &[]), &points()).unwrap();
    assert_eq!(r.warnings, ["region edges on curves that cross themselves may come in along the wrong part of the curve"]);
    assert!(!outline(&r.document).elements().is_empty());
}

#[test]
fn a_closed_spline_edge_keeps_the_loop_at_one_cubic_spans_crossing() {
    // The curve crosses (0, 0) at 0.25 and 0.75; the loop reaches (-12, 0) at 0.5.
    let curve = "intcurve-curve $-1 -1 $-1 forward { exactcur 0 nubs 3 open 2 0 3 1 3 36 -18 0 -28 26 0 -28 -26 0 36 18 0 } I I";
    for back in [false, true] {
        let edge = E { a: [0.0, 0.0], b: [0.0, 0.0], curve: Curve::Raw(curve.into()), flip: false, against: back };
        let r = import(&drawing("AC1015", &region_text(&sat(&[vec![edge]], None), false), &[]), &points()).unwrap();
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        check(&r.document, &[[-6.0, 0.0]], &[[30.0, 0.0]]);
    }
}

#[test]
fn a_closed_spline_ring_warns_only_when_its_vertex_is_at_the_crossing() {
    // The first and third spans cross (0, 0) halfway along each; the seam is (-100, -100).
    let curve = "intcurve-curve $-1 -1 $-1 forward { exactcur 0 nubs 1 closed 5 0 2 1 1 2 1 3 1 4 2 -100 -100 0 100 100 0 -100 100 0 100 -100 0 -100 -100 0 } I I";
    for a in [[0.0, 0.0], [-100.0, -100.0]] {
        for back in [false, true] {
            let edge = E { a, b: a, curve: Curve::Raw(curve.into()), flip: false, against: back };
            let r = import(&drawing("AC1015", &region_text(&sat(&[vec![edge]], None), false), &[]), &points()).unwrap();
            if a == [0.0, 0.0] {
                assert_eq!(r.warnings, ["region edges on curves that cross themselves may come in along the wrong part of the curve"]);
            } else {
                assert!(r.warnings.is_empty(), "{:?}", r.warnings);
            }
            check(&r.document, &[[0.0, 50.0], [0.0, -50.0]], &[[75.0, 0.0], [-75.0, 0.0]]);
        }
    }
}

#[test]
fn spline_joints_and_a_closed_curves_seam_do_not_warn() {
    for (curve, a) in [
        ("intcurve-curve $-1 -1 $-1 forward { exactcur 0 nubs 1 open 3 0 2 1 1 2 2 0 0 0 100 0 0 100 100 0 } I I", [100.0, 0.0]),
        (
            "intcurve-curve $-1 -1 $-1 forward { exactcur 0 nubs 1 closed 5 0 2 1 1 2 1 3 1 4 2 0 0 0 100 0 0 100 100 0 0 100 0 0 0 0 } I I",
            [0.0, 0.0],
        ),
    ] {
        let edge = E { a, b: [100.0, 100.0], curve: Curve::Raw(curve.into()), flip: false, against: false };
        let shape = vec![edge, line([100.0, 100.0], [0.0, 100.0]), line([0.0, 100.0], a)];
        let r = import(&drawing("AC1015", &region_text(&sat(&[shape], None), false), &[]), &points()).unwrap();
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        assert!(!outline(&r.document).elements().is_empty());
    }
}

#[test]
fn a_transform_places_the_body() {
    // Twice the size, moved 1000 along x.
    let text = sat(&[square(0.0, 10.0)], Some("1 0 0 0 1 0 0 0 1 1000 0 0 2"));
    let r = import(&drawing("AC1015", &region_text(&text, false), &[]), &points()).unwrap();
    let b = filled_object(&r.document).geometric_bounds().unwrap();
    assert!((b.width() - 20.0).abs() < 1e-9 && (b.height() - 20.0).abs() < 1e-9, "{b:?}");
    let h = r.document.artboards[0].rect.height();
    assert!(Rect::new(b.x0, h - b.y1, b.x1, h - b.y0).contains(Point::new(1010.0, 10.0)), "{b:?}");
}

#[test]
fn missing_or_unreadable_body_transforms_leave_the_region_out() {
    let text = sat(&[square(0.0, 10.0)], Some("1 0 0 0 1 0 0 0 1 1000 0 0 2"));
    for damaged in [
        text.replacen("body $-1 -1 $-1 $1 $-1 $5", "body $-1 -1 $-1 $1 $-1 $99999", 1),
        text.replacen("body $-1 -1 $-1 $1 $-1 $5", "body $-1 -1 $-1 $1 $-1 $4", 1),
        text.replacen("1 0 0 0 1 0 0 0 1 1000 0 0 2 no_rotate", "1 0 0 0 1 0 0 0 1 1000 0 no_rotate", 1),
        text.replacen("1000 0 0 2 no_rotate", "1000 0 0 no_rotate", 1),
        text.replacen("1000 0 0 2 no_rotate", "1000 0 0 unreadable no_rotate", 1),
        text.replacen("1 0 0 0 1 0 0 0 1 1000", "1 unreadable 0 0 0 1 0 0 0 1 1000", 1),
    ] {
        assert_ne!(damaged, text);
        let r = import(&drawing("AC1015", &region_text(&damaged, false), &[]), &points()).unwrap();
        assert!(r.warnings.iter().any(|w| w.contains("1 REGION")), "{:?}", r.warnings);
        assert!(outline(&r.document).elements().is_empty());
    }
}

#[test]
fn missing_or_unreadable_edge_and_coedge_senses_leave_the_region_out() {
    let text = sat(&[square(0.0, 10.0)], None);
    for before in ["$8 forward $6", "$13 forward @7 unknown"] {
        assert!(text.contains(before), "{text}");
        for sense in ["", "unreadable"] {
            let damaged = text.replacen(before, &before.replace("forward", sense), 1);
            let r = import(&drawing("AC1015", &region_text(&damaged, false), &[]), &points()).unwrap();
            assert!(r.warnings.iter().any(|w| w.contains("1 REGION")), "{before} {sense}: {:?}", r.warnings);
            assert!(outline(&r.document).elements().is_empty());
        }
    }
}

#[test]
fn missing_curve_records_warn_when_edges_come_in_straight() {
    let text = sat(&square_with_hole(), None);
    let before = "$42 forward @7 unknown";
    assert!(text.contains(before), "{text}");
    let damaged = text.replacen(before, "$99999 forward @7 unknown", 1);
    let r = import(&drawing("AC1015", &region_text(&damaged, false), &[]), &points()).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("straight lines")), "{:?}", r.warnings);
    check(&r.document, &[[10.0, 10.0], [50.0, 50.0]], &[[110.0, 50.0]]);
}

#[test]
fn disconnected_edges_warn_even_when_the_coedge_ring_is_complete() {
    let mut edges = square(0.0, 100.0);
    edges[1].a[0] += 5.0;
    edges[1].b[0] += 5.0;
    let mut closing = square(0.0, 100.0);
    closing[3].b[0] += 5.0;
    for edges in [edges, closing] {
        let r = import(&drawing("AC1015", &region_text(&sat(&[edges], None), false), &[]), &points()).unwrap();
        assert!(r.warnings.iter().any(|w| w.contains("break off")), "{:?}", r.warnings);
        check(&r.document, &[[50.0, 50.0]], &[[110.0, 50.0]]);
    }
}

#[test]
fn unknown_curves_come_in_straight_and_damaged_data_is_left_out() {
    let mut edges = square(0.0, 100.0);
    edges[0].curve = Curve::Raw("helix-curve $-1 -1 $-1 0 0 0".into());
    let r = import(&drawing("AC1015", &region_text(&sat(&[edges], None), false), &[]), &points()).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("straight lines")), "{:?}", r.warnings);
    check(&r.document, &[[50.0, 50.0]], &[]);
    // A ring of coedges whose second points at itself ends there; a body pointing out of range
    // and text that isn't data are listed as left out.
    let ring = sat(&[square(0.0, 10.0)], None);
    assert!(ring.contains("coedge $-1 -1 $-1 $21 $7 $-1"));
    let ring = ring.replace("coedge $-1 -1 $-1 $21 $7 $-1", "coedge $-1 -1 $-1 $14 $7 $-1");
    let wild = sat(&[square(0.0, 10.0)], None).replace("body $-1 -1 $-1 $1", "body $-1 -1 $-1 $99999");
    let mut e = region_text(&ring, false);
    for text in [wild.as_str(), "not data", "700 0 1 0\n"] {
        e.extend(region_text(text, false));
    }
    let r = import(&drawing("AC1015", &e, &[]), &points()).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("3 REGION")), "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.contains("break off")), "{:?}", r.warnings);
    // The ring's two edges and the line that closes them.
    check(&r.document, &[[8.0, 2.0]], &[[2.0, 8.0]]);
    // A hole whose ring of coedges is missing is listed, not dropped quietly.
    let holed = sat(&[square(0.0, 100.0), square(40.0, 60.0)], None);
    assert!(holed.contains("loop $-1 -1 $-1 $-1 $36 $3"), "{holed}");
    let holed = holed.replace("loop $-1 -1 $-1 $-1 $36 $3", "loop $-1 -1 $-1 $-1 $99999 $3");
    let r = import(&drawing("AC1015", &region_text(&holed, false), &[]), &points()).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("break off")), "{:?}", r.warnings);
}

#[test]
fn shared_topology_chains_are_walked_within_a_limit() {
    // 100 lumps share one chain of 100 shells, each shell one chain of 100 faces: the first face
    // a square, the others without loops. That is 1,000,000 faces visited, over the limit of
    // records visited, though only 40,000 coedges.
    let one = sat(&[square(0.0, 10.0)], None);
    let mut recs: Vec<String> = one.lines().skip(3).take_while(|l| !l.starts_with("End-of")).map(str::to_string).collect();
    let (lumps, shells, faces) = (recs.len(), recs.len() + 100, recs.len() + 200);
    recs[0] = format!("body $-1 -1 $-1 ${lumps} $-1 $-1 #");
    let next = |i: usize, n: usize, at: usize| if i + 1 < n { format!("${}", at + i + 1) } else { "$-1".into() };
    for i in 0..100 {
        recs.push(format!("lump $-1 -1 $-1 {} ${shells} $0 #", next(i, 100, lumps)));
    }
    for i in 0..100 {
        recs.push(format!("shell $-1 -1 $-1 {} $-1 ${faces} $-1 ${lumps} #", next(i, 100, shells)));
    }
    for i in 0..100 {
        let lp = if i == 0 { "$6" } else { "$-1" };
        recs.push(format!("face $-1 -1 $-1 {} {lp} ${shells} $-1 $4 forward single #", next(i, 100, faces)));
    }
    let text = format!("{}\n{}\nEnd-of-ACIS-data\n", one.lines().take(3).collect::<Vec<_>>().join("\n"), recs.join("\n"));
    let r = import(&drawing("AC1015", &region_text(&text, false), &[]), &points()).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("1 REGION")), "{:?}", r.warnings);
    // One lump, shell and face of the same records come in.
    let small = text.replacen(&format!("lump $-1 -1 $-1 ${} ", lumps + 1), "lump $-1 -1 $-1 $-1 ", 1);
    let small = small.replacen(&format!("shell $-1 -1 $-1 ${} ", shells + 1), "shell $-1 -1 $-1 $-1 ", 1);
    let small = small.replacen(&format!("face $-1 -1 $-1 ${} ", faces + 1), "face $-1 -1 $-1 $-1 ", 1);
    let r = import(&drawing("AC1015", &region_text(&small, false), &[]), &points()).unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    check(&r.document, &[[5.0, 5.0]], &[[15.0, 5.0]]);
}

#[test]
fn broken_topology_chains_warn_when_the_next_record_is_missing_or_the_wrong_type() {
    let text = sat(&[square(0.0, 100.0), square(40.0, 60.0)], None);
    for (before, prefix) in [
        ("lump $-1 -1 $-1 $-1", "lump $-1 -1 $-1"),
        ("shell $-1 -1 $-1 $-1", "shell $-1 -1 $-1"),
        ("face $-1 -1 $-1 $-1", "face $-1 -1 $-1"),
        ("loop $-1 -1 $-1 $35", "loop $-1 -1 $-1"),
    ] {
        for next in ["$99999", "$4"] {
            assert!(text.contains(before), "{before}");
            let broken = text.replacen(before, &format!("{prefix} {next}"), 1);
            let r = import(&drawing("AC1015", &region_text(&broken, false), &[]), &points()).unwrap();
            assert!(r.warnings.iter().any(|w| w.contains("break off")), "{before} {next}: {:?}", r.warnings);
            check(&r.document, &[[10.0, 10.0]], &[[110.0, 10.0]]);
        }
    }
}

#[test]
fn shared_spline_loops_are_left_out_when_their_generated_outline_is_too_large() {
    // Many faces share one loop. Its degree-one spline follows a square with many knot spans,
    // so generated elements reach their limit well before topology visits do.
    let spans = 1024;
    let mut curve = format!("intcurve-curve $-1 -1 $-1 forward {{ exactcur 0 nubs 1 closed {} 0 2", spans + 1);
    for i in 1..spans {
        curve.push_str(&format!(" {i} 1"));
    }
    curve.push_str(&format!(" {spans} 2"));
    for i in 0..=spans {
        let t = (i % (spans / 4)) as f64 / (spans / 4) as f64;
        let (x, y) = match i / (spans / 4) {
            0 => (t, 0.0),
            1 => (1.0, t),
            2 => (1.0 - t, 1.0),
            _ => (0.0, 1.0 - t),
        };
        let (x, y) = if i == spans { (0.0, 0.0) } else { (x, y) };
        curve.push_str(&format!(" {x} {y} 0"));
    }
    curve.push_str(" } I I");
    let edge = E { a: [0.0, 0.0], b: [0.0, 0.0], curve: Curve::Raw(curve), flip: false, against: false };
    let one = sat(&[vec![edge]], None);
    let r = import(&drawing("AC1015", &region_text(&one, false), &[]), &points()).unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    check(&r.document, &[[0.5, 0.5]], &[[1.5, 0.5]]);
    let mut recs: Vec<String> = one.lines().skip(3).take_while(|l| !l.starts_with("End-of")).map(str::to_string).collect();
    let faces = recs.len();
    let count = super::build::MAX_ELEMENTS / (spans + 2) + 1;
    recs[2] = format!("shell $-1 -1 $-1 $-1 $-1 ${faces} $-1 $1 #");
    for i in 0..count {
        let next = if i + 1 < count { format!("${}", faces + i + 1) } else { "$-1".into() };
        recs.push(format!("face $-1 -1 $-1 {next} $6 $2 $-1 $4 forward single #"));
    }
    let text = format!("{}\n{}\nEnd-of-ACIS-data\n", one.lines().take(3).collect::<Vec<_>>().join("\n"), recs.join("\n"));
    let r = import(&drawing("AC1015", &region_text(&text, false), &[]), &points()).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("1 REGION")), "{:?}", r.warnings);
    assert!(outline(&r.document).elements().is_empty());
}
