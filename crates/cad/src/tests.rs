//! DXF output read back as group codes: versions, entities, colours, units, layers, type, images.

use std::sync::Arc;

use craft_geom::{Affine, ParamCurve, PathData, Point, Rect, Shape, SubPath, shapes};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, CharStyle, Dash, Document, ImageBlob, ImageObject, Node, NodeKind, TextObject, Unit};

use crate::*;

mod blocks;

type Pairs = Vec<(i32, String)>;

/// The `(code, value)` pairs of a DXF file.
fn pairs(dxf: &[u8]) -> Pairs {
    let text = std::str::from_utf8(dxf).expect("UTF-8");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len() % 2, 0, "group codes and values come in pairs");
    lines.chunks(2).map(|p| (p[0].trim().parse().expect("a group code"), p[1].to_string())).collect()
}

/// The objects of section `name`: each the pairs from its `0` code on.
fn section(p: &[(i32, String)], name: &str) -> Vec<Pairs> {
    let start = p.windows(2).position(|w| w[0] == (0, "SECTION".into()) && w[1] == (2, name.into()));
    let Some(start) = start else { return vec![] };
    let mut out: Vec<Pairs> = vec![];
    for pair in &p[start + 2..] {
        if *pair == (0, "ENDSEC".into()) {
            break;
        }
        if pair.0 == 0 {
            out.push(vec![]);
        }
        if let Some(o) = out.last_mut() {
            o.push(pair.clone());
        }
    }
    out
}

fn kind(o: &[(i32, String)]) -> &str {
    o.first().map_or("", |p| p.1.as_str())
}

fn get(o: &[(i32, String)], code: i32) -> Option<&str> {
    o.iter().find(|p| p.0 == code).map(|p| p.1.as_str())
}

fn all(o: &[(i32, String)], code: i32) -> Vec<f64> {
    o.iter().filter(|p| p.0 == code).map(|p| p.1.trim().parse().expect("a number")).collect()
}

fn header(p: &[(i32, String)], var: &str) -> Option<String> {
    let i = p.iter().position(|x| *x == (9, var.into()))?;
    p.get(i + 1).map(|x| x.1.clone())
}

fn entities(out: &DxfOutput) -> Vec<Pairs> {
    section(&pairs(&out.bytes), "ENTITIES")
}

fn kinds(out: &DxfOutput) -> Vec<String> {
    entities(out).iter().map(|e| kind(e).to_string()).collect()
}

fn table(out: &DxfOutput, kind_: &str) -> Vec<Pairs> {
    section(&pairs(&out.bytes), "TABLES").into_iter().filter(|o| kind(o) == kind_).collect()
}

/// A 200 × 100 pt document whose first layer holds what `nodes` makes.
fn doc_with(nodes: impl FnOnce(&mut Document) -> Vec<Node>) -> Document {
    let mut d = Document::new(200.0, 100.0);
    let nodes = nodes(&mut d);
    let layer = d.layers[0].id;
    for n in nodes {
        d.insert(Some(layer), usize::MAX, n).unwrap();
    }
    d
}

fn path(d: &mut Document, p: PathData, fill: Paint, stroke: Paint, width: f64) -> Node {
    Node::path(d.alloc_id(), p, Appearance::basic(fill, stroke, width))
}

/// A document prepared for export that places a file `key` with one line, of which baking made `baked`
/// lines.
pub(crate) fn with_placed_file(key: &str, baked: Option<usize>) -> Document {
    let lines = |n: usize| {
        let line = |i: usize| {
            let y = 1.0 + i as f64 * 0.05;
            let bp = craft_geom::BezPath::from_svg(&format!("M10 {y} L60 {y}")).unwrap();
            let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.01);
            Arc::new(Node::path(vectorcraft_doc::NodeId(0), PathData::from_bezpath(&bp), look))
        };
        Node::group(vectorcraft_doc::NodeId(0), (0..n).map(line).collect())
    };
    let p = vectorcraft_doc::PlacedDocument {
        link: vectorcraft_doc::LinkInfo::new("lines.vectorcraft"),
        key: key.into(),
        bounding: false,
        page_box: Default::default(),
        width: 100.0,
        height: 100.0,
        xf: Affine::IDENTITY,
        placement: Default::default(),
    };
    let blob = ImageBlob::new("application/json", vec![48]);
    let read = (Document::new(100.0, 100.0), lines(1), Rect::new(0.0, 0.0, 100.0, 100.0));
    vectorcraft_doc::placed_document::prime(&p, blob.bytes.clone(), read);
    let d = doc_with(|d| {
        d.images.insert(p.key.clone(), blob);
        vec![Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(p)))]
    });
    let mut d = d.with_placed_art().into_owned();
    if let Some(n) = baked {
        d.bake_placed_art(key, lines(n));
    }
    d
}

/// A placed file whose baked art makes more objects than an expansion may is written as the file has
/// it, with a warning.
#[test]
fn a_placed_file_whose_baked_art_does_not_fit_is_written_as_the_file_has_it() {
    let written = |baked, room| {
        let d = with_placed_file("dxf-baked-too-large", baked);
        let out = vectorcraft_doc::live::with_generation_budget(room, || crate::scene::Scene::new(&d, &opts(&d)).run());
        (kinds(&out), out.warnings.iter().any(|w| w == vectorcraft_effects::REPEATER_UNDISTORTED))
    };
    let (own, warned) = written(None, 1_000);
    assert!(!own.is_empty() && !warned);
    let (all, warned) = written(Some(200), 1_000);
    assert!(all.len() > own.len() && !warned);
    assert_eq!(written(Some(200), 150), (own, true));
}

/// The options with the first artboard as the region, in points.
fn opts(d: &Document) -> DxfOptions {
    DxfOptions { region: d.artboards[0].rect, unit: Unit::Points, ..DxfOptions::default() }
}

/// The warnings of `out` but the note that points have no unit code, which every export in
/// [`opts`] carries.
fn art_warnings(out: &DxfOutput) -> Vec<&str> {
    out.warnings.iter().map(String::as_str).filter(|w| !w.contains("no unit code for points")).collect()
}

/// A red-filled rectangle with a black 1 pt stroke, and an unfilled blue 2 pt ellipse.
fn shapes_doc() -> Document {
    doc_with(|d| {
        vec![
            path(d, shapes::rectangle(Rect::new(10.0, 10.0, 110.0, 60.0)), Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::BLACK), 1.0),
            path(d, shapes::ellipse(Rect::new(120.0, 20.0, 180.0, 80.0)), Paint::None, Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 2.0),
        ]
    })
}

#[test]
fn every_version_declares_its_acadver_and_is_well_formed() {
    let d = shapes_doc();
    for v in DxfVersion::ALL {
        let out = export(&d, &DxfOptions { version: v, ..opts(&d) }).unwrap();
        let p = pairs(&out.bytes);
        assert_eq!(header(&p, "$ACADVER").as_deref(), Some(v.acadver()), "{v:?}");
        assert_eq!(p.last(), Some(&(0, "EOF".to_string())), "{v:?}");
        let opened = p.iter().filter(|x| **x == (0, "SECTION".into())).count();
        assert_eq!(opened, p.iter().filter(|x| **x == (0, "ENDSEC".into())).count(), "{v:?}: balanced sections");
        assert!(!entities(&out).is_empty(), "{v:?}");
        if v >= DxfVersion::R13 {
            // Every handle is unique and below $HANDSEED.
            let body = &p[p.iter().position(|x| *x == (0, "ENDSEC".into())).unwrap()..];
            let handles: Vec<u32> = body.iter().filter(|x| x.0 == 5 || x.0 == 105).map(|x| u32::from_str_radix(&x.1, 16).unwrap()).collect();
            let unique: std::collections::HashSet<_> = handles.iter().collect();
            assert_eq!(unique.len(), handles.len(), "{v:?}: unique handles");
            let seed = u32::from_str_radix(&header(&p, "$HANDSEED").unwrap(), 16).unwrap();
            assert!(handles.iter().all(|h| *h < seed), "{v:?}: handles below the seed");
            assert!(section(&p, "OBJECTS").iter().any(|o| kind(o) == "DICTIONARY"), "{v:?}: root dictionary");
        } else {
            assert!(header(&p, "$HANDSEED").is_none());
        }
    }
    assert_eq!(DxfVersion::from_id("r2013"), Some(DxfVersion::R2013));
    assert_eq!(DxfVersion::from_id("AC1009"), Some(DxfVersion::R12));
    assert_eq!(DxfVersion::from_id("2019"), None);
}

/// The structure strict readers (Autodesk Fusion, #3085) need: the required sections and table
/// entries, handles that every reference resolves to, and LAYOUT objects with only the group codes
/// the DXF Reference defines for PLOTSETTINGS and LAYOUT (AutoCAD DXF Reference, OBJECTS section:
/// https://help.autodesk.com/view/OARX/2018/ENU/?guid=GUID-1113675E-AB07-4567-BD47-B7FBE7290D1C).
#[test]
fn r2000_and_later_files_have_the_structure_cad_apps_require() {
    use std::collections::HashSet;
    // Common object codes, then AcDbPlotSettings, then AcDbLayout (76 is the shade plot mode in
    // the first and the UCS type in the second).
    let layout_codes: HashSet<i32> = [0, 5, 102, 330, 360, 100]
        .into_iter()
        .chain([1, 2, 4, 6, 7, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 140, 141, 142, 143, 70, 72, 73, 74, 75, 76, 77, 78, 147, 148, 149, 333])
        .chain([71, 10, 20, 11, 21, 12, 22, 32, 14, 24, 34, 15, 25, 35, 146, 13, 23, 33, 16, 26, 36, 17, 27, 37, 331, 345, 346])
        .collect();
    let d = shapes_doc();
    for v in DxfVersion::ALL.into_iter().filter(|v| *v >= DxfVersion::R2000) {
        let out = export(&d, &DxfOptions { version: v, ..opts(&d) }).unwrap();
        let p = pairs(&out.bytes);
        for name in ["HEADER", "CLASSES", "TABLES", "BLOCKS", "ENTITIES", "OBJECTS"] {
            assert!(p.windows(2).any(|w| w[0] == (0, "SECTION".into()) && w[1] == (2, name.into())), "{v:?}: {name} section");
        }
        let tables = section(&p, "TABLES");
        let names = |k: &str| -> Vec<String> { tables.iter().filter(|o| kind(o) == k).filter_map(|o| get(o, 2).map(str::to_string)).collect() };
        for (k, want) in [
            ("LTYPE", "ByBlock"),
            ("LTYPE", "ByLayer"),
            ("LTYPE", "Continuous"),
            ("LAYER", "0"),
            ("STYLE", "Standard"),
            ("APPID", "ACAD"),
            ("DIMSTYLE", "Standard"),
            ("BLOCK_RECORD", "*Model_Space"),
            ("BLOCK_RECORD", "*Paper_Space"),
        ] {
            assert!(names(k).iter().any(|n| n == want), "{v:?}: {k} {want}");
        }
        // Every object after the header has a handle below $HANDSEED, and every reference to
        // another object (owner 330, soft/hard pointers 340/350/390) names one of them.
        let body = &p[p.iter().position(|x| *x == (0, "ENDSEC".into())).unwrap()..];
        let handles: HashSet<u32> = body.iter().filter(|x| x.0 == 5 || x.0 == 105).map(|x| u32::from_str_radix(&x.1, 16).unwrap()).collect();
        let seed = u32::from_str_radix(&header(&p, "$HANDSEED").unwrap(), 16).unwrap();
        assert!(handles.iter().all(|h| *h < seed), "{v:?}: handles below the seed");
        for (code, value) in body.iter().filter(|x| matches!(x.0, 330 | 340 | 350 | 390)) {
            let h = u32::from_str_radix(value, 16).unwrap();
            assert!(h == 0 || handles.contains(&h), "{v:?}: group {code} points at missing handle {value}");
        }
        let objects = section(&p, "OBJECTS");
        let layouts: Vec<&Pairs> = objects.iter().filter(|o| kind(o) == "LAYOUT").collect();
        assert_eq!(layouts.len(), 2, "{v:?}: Model and Layout1");
        for l in &layouts {
            let bad: Vec<i32> = l.iter().map(|x| x.0).filter(|c| !layout_codes.contains(c)).collect();
            assert!(bad.is_empty(), "{v:?}: LAYOUT has group codes the DXF Reference doesn't define: {bad:?}");
            // The paper image origin is 148 (x) and 149 (y).
            assert!(get(l, 148).is_some() && get(l, 149).is_some(), "{v:?}: paper image origin");
            // Flag 1024 marks the model space layout, and only it.
            let name = l.iter().skip_while(|x| x.1 != "AcDbLayout").find(|x| x.0 == 1).map(|x| x.1.as_str());
            let flags: i64 = get(l, 70).unwrap().parse().unwrap();
            assert_eq!(flags & 1024 != 0, name == Some("Model"), "{v:?}: model type flag of {name:?}");
        }
        // The plot style placeholder carries only the common object codes.
        let holder = objects.iter().find(|o| kind(o) == "ACDBPLACEHOLDER").expect("placeholder");
        assert!(holder.iter().all(|x| matches!(x.0, 0 | 5 | 102 | 330)), "{v:?}: placeholder {holder:?}");
    }
}

#[test]
fn r12_viewport_has_no_duplicate_group_codes() {
    let d = shapes_doc();
    let out = export(&d, &DxfOptions { version: DxfVersion::R12, ..opts(&d) }).unwrap();
    let vport = table(&out, "VPORT").into_iter().find(|o| kind(o) == "VPORT").expect("VPORT table record");
    let codes: Vec<i32> = vport.iter().map(|pair| pair.0).collect();
    let unique: std::collections::HashSet<_> = codes.iter().collect();
    assert_eq!(unique.len(), codes.len(), "R12 VPORT record has duplicate group codes: {vport:?}");
    let z = vport.iter().find(|pair| pair.0 == 36).map(|pair| pair.1.trim().parse::<f64>().unwrap());
    assert_eq!(z, Some(1.0), "the view direction looks down the z axis");
}

#[test]
fn lines_are_lwpolylines_curves_splines_and_fills_hatches() {
    let d = shapes_doc();
    let out = export(&d, &opts(&d)).unwrap();
    assert_eq!(
        kinds(&out),
        ["LWPOLYLINE", "HATCH", "LWPOLYLINE", "CIRCLE"],
        "the fill's outline and hatch, then the stroke, then the circle's stroke"
    );
    let e = entities(&out);
    // The rectangle, y up from the artboard's bottom-left corner: 10..110 × 40..90.
    let corners = |poly: &Pairs| {
        let mut xs = all(poly, 10);
        xs.sort_by(f64::total_cmp);
        let mut ys = all(poly, 20);
        ys.sort_by(f64::total_cmp);
        (xs, ys)
    };
    let rect = (vec![10.0, 10.0, 110.0, 110.0], vec![40.0, 40.0, 90.0, 90.0]);
    for poly in [&e[0], &e[2]] {
        assert_eq!(get(poly, 70), Some("1"), "closed");
        assert_eq!(corners(poly), rect);
    }
    // Laser and cutter software skips hatches: the fill's outline comes first, without a lineweight.
    assert_eq!((get(&e[0], 370), get(&e[2], 370)), (None, Some("35")));
    let hatch = &e[1];
    assert_eq!((get(hatch, 2), get(hatch, 70), get(hatch, 91), get(hatch, 93)), (Some("SOLID"), Some("1"), Some("1"), Some("4")));
    // The circular ellipse is preserved as a native circle (#1299).
    let circle = &e[3];
    assert_eq!((all(circle, 10), all(circle, 20), all(circle, 40)), (vec![150.0], vec![50.0], vec![30.0]));
    // R14 has lightweight polylines but no lineweights: the stroke is a polyline width.
    let r14 = export(&d, &DxfOptions { version: DxfVersion::R14, ..opts(&d) }).unwrap();
    assert_eq!(get(&entities(&r14)[2], 43), Some("1"));
    assert_eq!(get(&entities(&r14)[2], 370), None);
    assert_eq!(get(&entities(&r14)[0], 43), None, "a fill's outline has no width");
    // R13 has splines and hatches, and polylines of vertices.
    let r13 = export(&d, &DxfOptions { version: DxfVersion::R13, ..opts(&d) }).unwrap();
    let poly = ["POLYLINE", "VERTEX", "VERTEX", "VERTEX", "VERTEX", "SEQEND"];
    assert_eq!(kinds(&r13), [&poly[..], &["HATCH"], &poly, &["CIRCLE"]].concat());
    // R12: visible stroke widths live on old POLYLINE entities, including curved strokes.
    let r12 = export(&d, &DxfOptions { version: DxfVersion::R12, ..opts(&d) }).unwrap();
    let k = kinds(&r12);
    assert!(k.iter().all(|k| matches!(k.as_str(), "POLYLINE" | "VERTEX" | "SEQEND")), "{k:?}");
    assert_eq!(k.iter().filter(|k| *k == "POLYLINE").count(), 3);
    assert_eq!(k.iter().filter(|k| *k == "CIRCLE").count(), 0);
    assert!(r12.warnings.iter().any(|w| w.contains("R12 has no fills")), "{:?}", r12.warnings);
}

#[test]
fn circles_and_circular_arcs_are_native_dxf_entities() {
    let d = doc_with(|d| {
        let circle = shapes::ellipse(Rect::new(20.0, 20.0, 80.0, 80.0));
        let c = Point::new(120.0, 50.0);
        let r = 30.0;
        let k = r * shapes::KAPPA;
        let mut arc = craft_geom::BezPath::new();
        arc.move_to(Point::new(c.x + r, c.y));
        arc.curve_to(Point::new(c.x + r, c.y - k), Point::new(c.x + k, c.y - r), Point::new(c.x, c.y - r));
        vec![
            path(d, circle, Paint::None, Paint::solid(Color::BLACK), 1.0),
            path(d, PathData::from_bezpath(&arc), Paint::None, Paint::solid(Color::BLACK), 1.0),
        ]
    });
    for version in DxfVersion::ALL.into_iter().filter(|version| *version != DxfVersion::R12) {
        let out = export(&d, &DxfOptions { version, ..opts(&d) }).unwrap();
        let e = entities(&out);
        assert_eq!(e.iter().map(|x| kind(x)).collect::<Vec<_>>(), ["CIRCLE", "ARC"], "{version:?}");
        assert_eq!((all(&e[0], 10), all(&e[0], 20), all(&e[0], 40)), (vec![50.0], vec![50.0], vec![30.0]), "{version:?}");
        assert_eq!((all(&e[1], 10), all(&e[1], 20), all(&e[1], 40)), (vec![120.0], vec![50.0], vec![30.0]), "{version:?}");
        assert_eq!((all(&e[1], 50), all(&e[1], 51)), (vec![0.0], vec![90.0]), "{version:?}");
    }
}

/// A cubic arc about `c` of radius `r` from `deg0` to `deg1` (degrees, y down), from the current
/// point, which is the arc's start.
fn arc_cubic(b: &mut craft_geom::BezPath, c: Point, r: f64, deg0: f64, deg1: f64) {
    let (a0, a1) = (deg0.to_radians(), deg1.to_radians());
    let k = 4.0 / 3.0 * ((a1 - a0) / 4.0).tan() * r;
    let (p0, p3) = (Point::new(c.x + r * a0.cos(), c.y + r * a0.sin()), Point::new(c.x + r * a1.cos(), c.y + r * a1.sin()));
    b.curve_to(Point::new(p0.x - k * a0.sin(), p0.y + k * a0.cos()), Point::new(p3.x + k * a1.sin(), p3.y - k * a1.cos()), p3);
}

/// A slot (two lines, two half circles) about y = 50, a D shape (a half circle closed by its
/// diameter) and a rounded rectangle with 10 pt corners.
fn lines_and_arcs() -> [PathData; 3] {
    let mut slot = craft_geom::BezPath::new();
    slot.move_to((60.0, 30.0));
    slot.line_to((140.0, 30.0));
    arc_cubic(&mut slot, Point::new(140.0, 50.0), 20.0, -90.0, 0.0);
    arc_cubic(&mut slot, Point::new(140.0, 50.0), 20.0, 0.0, 90.0);
    slot.line_to((60.0, 70.0));
    arc_cubic(&mut slot, Point::new(60.0, 50.0), 20.0, 90.0, 180.0);
    arc_cubic(&mut slot, Point::new(60.0, 50.0), 20.0, 180.0, 270.0);
    slot.close_path();
    let mut d = craft_geom::BezPath::new();
    d.move_to((150.0, 20.0));
    arc_cubic(&mut d, Point::new(150.0, 50.0), 30.0, -90.0, 0.0);
    arc_cubic(&mut d, Point::new(150.0, 50.0), 30.0, 0.0, 90.0);
    d.close_path();
    [PathData::from_bezpath(&slot), PathData::from_bezpath(&d), shapes::rounded_rectangle(Rect::new(20.0, 20.0, 100.0, 80.0), 10.0)]
}

/// A polyline entity's vertices as (x, y, bulge): an LWPOLYLINE's, or those of the VERTEX
/// entities that follow a POLYLINE at `e[i]`.
fn vertices(e: &[Pairs], i: usize) -> Vec<(f64, f64, f64)> {
    let mut out = vec![];
    let mut read = |o: &Pairs| {
        for (code, value) in o {
            let v: f64 = value.trim().parse().unwrap_or(0.0);
            match code {
                10 => out.push((v, 0.0, 0.0)),
                20 => out.last_mut().expect("x before y").1 = v,
                42 => out.last_mut().expect("a vertex before its bulge").2 = v,
                _ => {}
            }
        }
    };
    if kind(&e[i]) == "LWPOLYLINE" {
        read(&e[i]);
    } else {
        e[i + 1..].iter().take_while(|o| kind(o) == "VERTEX").for_each(&mut read);
    }
    out
}

#[test]
fn paths_of_lines_and_circular_arcs_are_polylines_with_bulges() {
    let [slot, d_shape, rounded] = lines_and_arcs();
    let d = doc_with(|d| {
        let black = || Paint::solid(Color::BLACK);
        let mut open = craft_geom::BezPath::new();
        open.move_to((10.0, 90.0));
        open.line_to((30.0, 90.0));
        arc_cubic(&mut open, Point::new(30.0, 80.0), 10.0, 90.0, 0.0);
        vec![
            path(d, slot, Paint::None, black(), 1.0),
            path(d, d_shape, Paint::None, black(), 1.0),
            path(d, rounded, Paint::None, black(), 1.0),
            path(d, PathData::from_bezpath(&open), Paint::None, black(), 1.0),
        ]
    });
    let b = (std::f64::consts::PI / 8.0).tan();
    for version in DxfVersion::ALL {
        let out = export(&d, &DxfOptions { version, ..opts(&d) }).unwrap();
        let e = entities(&out);
        let polys: Vec<usize> = (0..e.len()).filter(|i| matches!(kind(&e[*i]), "LWPOLYLINE" | "POLYLINE")).collect();
        let k = kinds(&out);
        assert_eq!(polys.len(), 4, "{version:?}: {k:?}");
        assert!(!k.iter().any(|k| matches!(k.as_str(), "SPLINE" | "ARC" | "CIRCLE")), "{version:?}: {k:?}");
        let want = if version.lwpolyline() { "LWPOLYLINE" } else { "POLYLINE" };
        assert!(polys.iter().all(|i| kind(&e[*i]) == want), "{version:?}: {k:?}");
        let flags: Vec<i64> = polys.iter().map(|i| get(&e[*i], 70).unwrap().parse::<i64>().unwrap() & 1).collect();
        assert_eq!(flags, [1, 1, 1, 0], "{version:?}: closed, closed, closed, open");
        // The slot's half circles turn clockwise with y up: a bulge of -1 after each long side.
        assert_eq!(vertices(&e, polys[0]), [(60.0, 70.0, 0.0), (140.0, 70.0, -1.0), (140.0, 30.0, 0.0), (60.0, 30.0, -1.0)], "{version:?}");
        // The D shape: the half circle, then the straight closing edge.
        assert_eq!(vertices(&e, polys[1]), [(150.0, 80.0, -1.0), (150.0, 20.0, 0.0)], "{version:?}");
        // The rounded rectangle: eight anchors, a quarter circle (bulge tan 22.5°) at each corner.
        let r = vertices(&e, polys[2]);
        assert_eq!(r.len(), 8, "{version:?}: {r:?}");
        let bulges: Vec<f64> = r.iter().map(|v| v.2).filter(|b| *b != 0.0).collect();
        assert!(close_to(&bulges, &[-b; 4], 1e-6), "{version:?}: {r:?}");
        // An open line then a quarter circle turning counterclockwise with y up.
        let o = vertices(&e, polys[3]);
        assert!(
            close_to(&o.iter().flat_map(|v| [v.0, v.1, v.2]).collect::<Vec<_>>(), &[10.0, 10.0, 0.0, 30.0, 10.0, b, 40.0, 20.0, 0.0], 1e-6),
            "{version:?}: {o:?}"
        );
    }
}

#[test]
fn polylines_with_bulges_read_back_as_the_same_outline() {
    for (i, shape) in lines_and_arcs().into_iter().enumerate() {
        let original = shape.to_bezpath();
        let d = doc_with(|d| vec![path(d, shape, Paint::None, Paint::solid(Color::BLACK), 1.0)]);
        let out = export(&d, &opts(&d)).unwrap();
        assert_eq!(kinds(&out), ["LWPOLYLINE"], "shape {i}");
        let o = ImportOptions { unit: Some(Unit::Points), scale: Some(1.0), center: false, ..ImportOptions::default() };
        let back = import(&out.bytes, &o).unwrap().document;
        let mut paths = vec![];
        back.walk(|n| {
            if let NodeKind::Path { path, .. } = &n.kind {
                paths.push(path.to_bezpath());
            }
        });
        assert_eq!(paths.len(), 1, "shape {i}");
        assert!(paths[0].elements().last().is_some_and(|el| matches!(el, kurbo::PathEl::ClosePath)), "shape {i} reads back closed");
        let (a, b) = (original.bounding_box(), paths[0].bounding_box());
        assert!(close_to(&[a.width(), a.height()], &[b.width(), b.height()], 1e-2), "shape {i}: {a:?} against {b:?}");
        // Every point read back lies on the original outline, once both are centered.
        let shift = a.center() - b.center();
        let outline: Vec<Point> = original.segments().flat_map(|s| (0..=64).map(move |t| s.eval(f64::from(t) / 64.0))).collect();
        for seg in paths[0].segments() {
            for t in 0..=16 {
                let p = seg.eval(f64::from(t) / 16.0) + shift;
                let near = outline
                    .windows(2)
                    .map(|w| {
                        let (u, v) = (w[1] - w[0], p - w[0]);
                        let s = if u.hypot2() > 0.0 { (v.dot(u) / u.hypot2()).clamp(0.0, 1.0) } else { 0.0 };
                        (v - u * s).hypot()
                    })
                    .fold(f64::INFINITY, f64::min);
                assert!(near < 1e-2, "shape {i}: {p:?} is {near} pt off the outline");
            }
        }
    }
}

#[test]
fn a_path_with_a_curve_that_is_not_a_circular_arc_stays_a_spline() {
    // The slot with one end drawn by a longer-handled curve.
    let mut slot = craft_geom::BezPath::new();
    slot.move_to((60.0, 30.0));
    slot.line_to((140.0, 30.0));
    slot.curve_to((165.0, 30.0), (165.0, 70.0), (140.0, 70.0));
    slot.line_to((60.0, 70.0));
    arc_cubic(&mut slot, Point::new(60.0, 50.0), 20.0, 90.0, 180.0);
    arc_cubic(&mut slot, Point::new(60.0, 50.0), 20.0, 180.0, 270.0);
    slot.close_path();
    let d = doc_with(|d| {
        vec![
            path(d, PathData::from_bezpath(&slot), Paint::None, Paint::solid(Color::BLACK), 1.0),
            path(d, shapes::ellipse(Rect::new(150.0, 20.0, 190.0, 60.0)), Paint::None, Paint::solid(Color::BLACK), 1.0),
        ]
    });
    assert_eq!(kinds(&export(&d, &opts(&d)).unwrap()), ["SPLINE", "CIRCLE"]);
}

#[test]
fn drawing_extents_reach_the_extreme_points_of_arcs() {
    // An arc about (100, 50) of radius 40 from -60° to 30° passes x = 140 at 0°, between the points
    // along it that recognition samples.
    let arc = |closed: bool| {
        let mut b = craft_geom::BezPath::new();
        let start = Point::new(100.0 + 40.0 * 60f64.to_radians().cos(), 50.0 - 40.0 * 60f64.to_radians().sin());
        b.move_to(start);
        arc_cubic(&mut b, Point::new(100.0, 50.0), 40.0, -60.0, 30.0);
        if closed {
            b.close_path();
        }
        PathData::from_bezpath(&b)
    };
    for (closed, entity) in [(false, "ARC"), (true, "LWPOLYLINE")] {
        let d = doc_with(|d| vec![path(d, arc(closed), Paint::None, Paint::solid(Color::BLACK), 1.0)]);
        let out = export(&d, &opts(&d)).unwrap();
        assert_eq!(kinds(&out), [entity]);
        let x: f64 = header(&pairs(&out.bytes), "$EXTMAX").unwrap().trim().parse().unwrap();
        assert!((x - 140.0).abs() < 1e-6, "{entity}: $EXTMAX x {x}");
    }
}

#[test]
fn a_shallow_curve_that_is_not_circular_is_not_an_arc() {
    // 100 pt across and 1.5 pt deep: the circle through its ends and middle has a radius of about
    // 834 pt, and the curve is 0.12 pt off it a quarter of the way along.
    let mut b = craft_geom::BezPath::new();
    b.move_to((0.0, 50.0));
    b.curve_to((20.0, 48.0), (80.0, 48.0), (100.0, 50.0));
    let d = doc_with(|d| vec![path(d, PathData::from_bezpath(&b), Paint::None, Paint::solid(Color::BLACK), 1.0)]);
    assert_eq!(kinds(&export(&d, &opts(&d)).unwrap()), ["SPLINE"]);
}

/// The path `p` with `xf` applied.
fn transformed(p: &PathData, xf: Affine) -> PathData {
    PathData::from_bezpath(&(xf * p.to_bezpath()))
}

fn close_to(a: &[f64], b: &[f64], tol: f64) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() <= tol)
}

#[test]
fn ellipses_and_unevenly_scaled_circles_are_native_ellipses() {
    let circle = shapes::ellipse(Rect::new(20.0, 20.0, 80.0, 80.0));
    let d = doc_with(|d| {
        let stroke = || Paint::solid(Color::BLACK);
        vec![
            // 80 × 40 pt about (60, 40): DXF center (60, 60), major axis (40, 0), ratio 0.5.
            path(d, shapes::ellipse(Rect::new(20.0, 20.0, 100.0, 60.0)), Paint::None, stroke(), 1.0),
            // A 60 pt circle scaled 150% across about (50, 50): 90 × 60 pt, ratio 2/3.
            path(
                d,
                transformed(&circle, Affine::translate((50.0, 50.0)) * Affine::scale_non_uniform(1.5, 1.0) * Affine::translate((-50.0, -50.0))),
                Paint::None,
                stroke(),
                1.0,
            ),
            // The first ellipse turned 30° about its center, filled: the outline is the ellipse too.
            path(
                d,
                transformed(&shapes::ellipse(Rect::new(20.0, 20.0, 100.0, 60.0)), Affine::rotate_about(30f64.to_radians(), Point::new(60.0, 40.0))),
                Paint::solid(Color::BLACK),
                Paint::None,
                0.0,
            ),
        ]
    });
    for version in DxfVersion::ALL.into_iter().filter(|version| *version >= DxfVersion::R13) {
        let out = export(&d, &DxfOptions { version, ..opts(&d) }).unwrap();
        let e = entities(&out);
        assert_eq!(e.iter().map(|x| kind(x)).collect::<Vec<_>>(), ["ELLIPSE", "ELLIPSE", "ELLIPSE", "HATCH"], "{version:?}");
        let ellipse = |x: &Pairs| (all(x, 10), all(x, 20), all(x, 11), all(x, 21), all(x, 40), all(x, 41), all(x, 42));
        let (cx, cy, mx, my, ratio, start, end) = ellipse(&e[0]);
        assert_eq!((cx, cy, mx, my, ratio), (vec![60.0], vec![60.0], vec![40.0], vec![0.0], vec![0.5]), "{version:?}");
        assert!(close_to(&start, &[0.0], 1e-9) && close_to(&end, &[std::f64::consts::TAU], 1e-12), "{version:?}: a whole turn");
        let (cx, cy, mx, my, ratio, ..) = ellipse(&e[1]);
        assert!(close_to(&[cx, cy, mx, my, ratio].concat(), &[50.0, 50.0, 45.0, 0.0, 2.0 / 3.0], 1e-6), "{version:?}: {:?}", e[1]);
        // Turned 30° counterclockwise on screen, so clockwise with DXF's y up.
        let (cx, cy, mx, my, ratio, ..) = ellipse(&e[2]);
        let (cos, sin) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
        assert!(close_to(&[cx, cy, mx, my, ratio].concat(), &[60.0, 60.0, 40.0 * cos, -40.0 * sin, 0.5], 1e-6), "{version:?}: {:?}", e[2]);
        assert!(e[0].contains(&(100, "AcDbEllipse".into())), "{version:?}");
    }
    // R12 has no ELLIPSE: the curves are flattened polylines.
    let r12 = kinds(&export(&d, &DxfOptions { version: DxfVersion::R12, ..opts(&d) }).unwrap());
    assert!(!r12.iter().any(|k| k == "ELLIPSE") && r12.iter().any(|k| k == "POLYLINE"), "{r12:?}");
    // A thin ellipse keeps its ratio in full (six decimals would write 0.000002).
    let thin = doc_with(|d| vec![path(d, shapes::ellipse(Rect::new(0.0, 50.0, 200.0, 50.0003)), Paint::None, Paint::solid(Color::BLACK), 1.0)]);
    let e = entities(&export(&thin, &opts(&thin)).unwrap());
    assert_eq!(kind(&e[0]), "ELLIPSE");
    assert!(close_to(&all(&e[0], 40), &[1.5e-6], 1e-10), "{:?}", e[0]);
}

#[test]
fn exported_ellipses_read_back_as_the_same_ellipse() {
    let xf = Affine::rotate_about(30f64.to_radians(), Point::new(60.0, 40.0));
    let d = doc_with(|d| {
        vec![path(d, transformed(&shapes::ellipse(Rect::new(20.0, 20.0, 100.0, 60.0)), xf), Paint::None, Paint::solid(Color::BLACK), 1.0)]
    });
    let out = export(&d, &opts(&d)).unwrap();
    assert_eq!(kinds(&out), ["ELLIPSE"]);
    let o = ImportOptions { unit: Some(Unit::Points), scale: Some(1.0), center: false, ..ImportOptions::default() };
    let back = import(&out.bytes, &o).unwrap().document;
    let mut paths = vec![];
    back.walk(|n| {
        if let NodeKind::Path { path, .. } = &n.kind {
            paths.push(path.to_bezpath());
        }
    });
    assert_eq!(paths.len(), 1);
    assert!(paths[0].elements().last().is_some_and(|el| matches!(el, kurbo::PathEl::ClosePath)), "the ellipse reads back closed");
    // Every point of the curve read back lies on the 80 × 40 pt ellipse turned 30°, once both are centered.
    let bp = &paths[0];
    let found = bp.bounding_box().center();
    let inverse = xf.inverse();
    let original = Point::new(60.0, 40.0);
    for seg in bp.segments() {
        for i in 0..=16 {
            let p = seg.eval(f64::from(i) / 16.0) - found.to_vec2() + original.to_vec2();
            let q = inverse * p;
            let r = ((q.x - 60.0) / 40.0).hypot((q.y - 40.0) / 20.0);
            assert!((r - 1.0).abs() < 1e-3, "{p:?} is off the ellipse ({r})");
        }
    }
}

#[test]
fn closed_four_cubic_shapes_that_are_not_writable_ellipses_stay_splines() {
    // A rounded square: four cubics through the ellipse's anchors with longer handles.
    let (c, r, k) = (Point::new(50.0, 50.0), 30.0, 30.0 * 0.8);
    let mut squircle = craft_geom::BezPath::new();
    squircle.move_to(Point::new(c.x + r, c.y));
    squircle.curve_to(Point::new(c.x + r, c.y - k), Point::new(c.x + k, c.y - r), Point::new(c.x, c.y - r));
    squircle.curve_to(Point::new(c.x - k, c.y - r), Point::new(c.x - r, c.y - k), Point::new(c.x - r, c.y));
    squircle.curve_to(Point::new(c.x - r, c.y + k), Point::new(c.x - k, c.y + r), Point::new(c.x, c.y + r));
    squircle.curve_to(Point::new(c.x + k, c.y + r), Point::new(c.x + r, c.y + k), Point::new(c.x + r, c.y));
    squircle.close_path();
    // An egg: one half wider than the other.
    let egg = shapes::ellipse(Rect::new(110.0, 20.0, 190.0, 60.0)).to_bezpath();
    let mut els: Vec<kurbo::PathEl> = egg.elements().to_vec();
    if let Some(kurbo::PathEl::CurveTo(a, b, _)) = els.get_mut(1) {
        a.x -= 10.0;
        b.x -= 10.0;
    }
    let d = doc_with(|d| {
        vec![
            path(d, PathData::from_bezpath(&squircle), Paint::None, Paint::solid(Color::BLACK), 1.0),
            path(d, PathData::from_bezpath(&kurbo::BezPath::from_vec(els)), Paint::None, Paint::solid(Color::BLACK), 1.0),
            // An ellipse thinner than the smallest ratio DXF readers take (5e-7 against 1e-6). Its
            // quarters fit shallow circular arcs within the tolerance, so it is a polyline with bulges.
            path(d, shapes::ellipse(Rect::new(0.0, 90.0, 200.0, 90.0001)), Paint::None, Paint::solid(Color::BLACK), 1.0),
        ]
    });
    assert_eq!(kinds(&export(&d, &opts(&d)).unwrap()), ["SPLINE", "SPLINE", "LWPOLYLINE"]);
}

#[test]
fn a_lone_straight_segment_is_a_line() {
    let segment = |closed: bool, extra: Option<Point>| {
        let mut b = craft_geom::BezPath::new();
        b.move_to(Point::new(20.0, 30.0));
        b.line_to(Point::new(120.0, 70.0));
        if let Some(p) = extra {
            b.line_to(p);
        }
        if closed {
            b.close_path();
        }
        PathData::from_bezpath(&b)
    };
    let d = doc_with(|d| vec![path(d, segment(false, None), Paint::None, Paint::solid(Color::BLACK), 1.0)]);
    for version in DxfVersion::ALL.into_iter().filter(|v| v.r2000()) {
        let e = entities(&export(&d, &DxfOptions { version, ..opts(&d) }).unwrap());
        assert_eq!(e.iter().map(|x| kind(x)).collect::<Vec<_>>(), ["LINE"], "{version:?}");
        assert_eq!(e[0].iter().rfind(|p| p.0 == 100).map(|p| p.1.as_str()), Some("AcDbLine"), "{version:?}");
        assert_eq!((all(&e[0], 10), all(&e[0], 20)), (vec![20.0], vec![70.0]), "{version:?}: y up from the artboard's bottom");
        assert_eq!((all(&e[0], 11), all(&e[0], 21)), (vec![120.0], vec![30.0]), "{version:?}");
    }

    // Without a width (R12 writes a fill as its outline), R12 writes a LINE too; a stroke weight
    // before 2000 keeps its polyline width.
    let filled = doc_with(|d| vec![path(d, segment(false, None), Paint::solid(Color::BLACK), Paint::None, 0.0)]);
    let r12 = |d: &Document| kinds(&export(d, &DxfOptions { version: DxfVersion::R12, ..opts(d) }).unwrap());
    assert_eq!(r12(&filled), ["LINE"]);
    assert_eq!(r12(&d), ["POLYLINE", "VERTEX", "VERTEX", "SEQEND"]);
    let r14 = entities(&export(&d, &DxfOptions { version: DxfVersion::R14, ..opts(&d) }).unwrap());
    assert_eq!((kind(&r14[0]), get(&r14[0], 43)), ("LWPOLYLINE", Some("1")));

    // A closed segment and two segments stay polylines.
    for p in [segment(true, None), segment(false, Some(Point::new(150.0, 20.0)))] {
        let d = doc_with(|d| vec![path(d, p, Paint::None, Paint::solid(Color::BLACK), 1.0)]);
        assert_eq!(kinds(&export(&d, &opts(&d)).unwrap()), ["LWPOLYLINE"]);
    }
}

#[test]
fn r12_stroked_circles_keep_polyline_width() {
    let d = doc_with(|d| vec![path(d, shapes::ellipse(Rect::new(20.0, 20.0, 80.0, 80.0)), Paint::None, Paint::solid(Color::BLACK), 3.0)]);
    let out = export(&d, &DxfOptions { version: DxfVersion::R12, ..opts(&d) }).unwrap();
    let e = entities(&out);
    assert_eq!(kind(&e[0]), "POLYLINE");
    assert_eq!((get(&e[0], 40), get(&e[0], 41)), (Some("3"), Some("3")));
    assert!(!e.iter().any(|entity| kind(entity) == "CIRCLE"));
}

#[test]
fn closed_circular_arc_with_a_closing_chord_is_not_a_circle() {
    let d = doc_with(|d| {
        let c = Point::new(50.0, 50.0);
        let r = 30.0;
        let k = r * shapes::KAPPA;
        let mut arc = craft_geom::BezPath::new();
        arc.move_to(Point::new(c.x + r, c.y));
        arc.curve_to(Point::new(c.x + r, c.y - k), Point::new(c.x + k, c.y - r), Point::new(c.x, c.y - r));
        arc.curve_to(Point::new(c.x - k, c.y - r), Point::new(c.x - r, c.y - k), Point::new(c.x - r, c.y));
        arc.curve_to(Point::new(c.x - r, c.y + k), Point::new(c.x - k, c.y + r), Point::new(c.x, c.y + r));
        arc.close_path();
        vec![path(d, PathData::from_bezpath(&arc), Paint::None, Paint::solid(Color::BLACK), 1.0)]
    });

    // The three quarters turn counterclockwise with y up (bulge tan 67.5°), then the chord closes it.
    let modern = export(&d, &opts(&d)).unwrap();
    assert_eq!(kinds(&modern), ["LWPOLYLINE"]);
    let v = vertices(&entities(&modern), 0);
    let flat: Vec<f64> = v.iter().flat_map(|v| [v.0, v.1, v.2]).collect();
    assert!(close_to(&flat, &[80.0, 50.0, 67.5f64.to_radians().tan(), 50.0, 20.0, 0.0], 1e-6), "{v:?}");
    let r12 = export(&d, &DxfOptions { version: DxfVersion::R12, ..opts(&d) }).unwrap();
    assert!(kinds(&r12).iter().any(|k| k == "POLYLINE"));
    assert!(!kinds(&r12).iter().any(|k| k == "CIRCLE"));
}

#[test]
fn a_closed_sliver_along_a_circle_is_not_a_circle() {
    let d = doc_with(|d| {
        let (cx, cy, r) = (60.0, 250.0, 200.0);
        let at = |deg: f64| {
            let rad = deg.to_radians();
            Point::new(cx + r * rad.cos(), cy + r * rad.sin())
        };
        let along = |sliver: &mut craft_geom::BezPath, deg0: f64, deg1: f64| {
            let p0 = at(deg0);
            let p3 = at(deg1);
            let step = (deg1 - deg0).to_radians();
            let k = 4.0 / 3.0 * (step / 4.0).tan();
            let r0 = deg0.to_radians();
            let r1 = deg1.to_radians();
            let p1 = Point::new(p0.x - r * r0.sin() * k, p0.y + r * r0.cos() * k);
            let p2 = Point::new(p3.x + r * r1.sin() * k, p3.y - r * r1.cos() * k);
            sliver.curve_to(p1, p2, p3);
        };
        let mut sliver = craft_geom::BezPath::new();
        sliver.move_to(at(-110.0));
        along(&mut sliver, -110.0, -90.0);
        along(&mut sliver, -90.0, -70.0);
        along(&mut sliver, -70.0, -110.0);
        sliver.close_path();
        vec![path(d, PathData::from_bezpath(&sliver), Paint::None, Paint::solid(Color::BLACK), 1.0)]
    });

    // Two arcs, out along the circle and back: one polyline with a bulge each way.
    let modern = export(&d, &opts(&d)).unwrap();
    assert_ne!(kinds(&modern), ["CIRCLE"]);
    assert_eq!(kinds(&modern), ["LWPOLYLINE"]);
    let bulges: Vec<f64> = vertices(&entities(&modern), 0).iter().map(|v| v.2).collect();
    let b = 10f64.to_radians().tan();
    assert!(close_to(&bulges, &[-b, b], 1e-6) || close_to(&bulges, &[b, -b], 1e-6), "{bulges:?}");
}

#[test]
fn cubic_with_hidden_angular_reversal_is_not_promoted_to_arc() {
    let d = doc_with(|d| {
        let mut b = craft_geom::BezPath::new();
        b.move_to(Point::new(-8.404028665134, 62.061475842818));
        b.curve_to(Point::new(-13.285253116737, 62.103123153545), Point::new(52.811163576591, 52.471253544459), Point::new(60.0, 50.0));
        vec![path(d, PathData::from_bezpath(&b), Paint::None, Paint::solid(Color::BLACK), 1.0)]
    });
    let dxf = export(&d, &opts(&d)).unwrap();
    assert_ne!(kinds(&dxf), ["ARC"]);
    assert_eq!(kinds(&dxf), ["SPLINE"]);
}

#[test]
fn spline_closed_flags_follow_path_intent_across_versions_without_changing_geometry() {
    let cases = [(true, true), (true, false), (false, false), (false, true)];
    let make_doc = |keep_closure: bool| {
        doc_with(|d| {
            cases
                .iter()
                .map(|&(closed, returns)| {
                    let start = Point::new(20.0, 20.0);
                    let mut b = kurbo::BezPath::new();
                    b.move_to(start);
                    b.curve_to((80.0, 0.0), (80.0, 80.0), (20.0, 80.0));
                    if returns {
                        b.curve_to((0.0, 80.0), (0.0, 20.0), (20.0, 20.0));
                    }
                    if closed {
                        if keep_closure {
                            b.close_path();
                        } else if !returns {
                            // The open reference has the same final straight segment.
                            b.line_to(start);
                        }
                    }
                    path(d, PathData::from_bezpath(&b), Paint::None, Paint::solid(Color::rgb(0.0, 0.0, 0.0)), 2.0)
                })
                .collect()
        })
    };
    let closed = make_doc(true);
    let open = make_doc(false);
    for version in DxfVersion::ALL {
        let out = export(&closed, &DxfOptions { version, ..opts(&closed) }).unwrap();
        let actual = entities(&out);
        if version == DxfVersion::R12 {
            let polys: Vec<_> = actual.iter().filter(|e| kind(e) == "POLYLINE").collect();
            assert_eq!(polys.len(), cases.len());
            for (poly, &(closed, _)) in polys.iter().zip(&cases) {
                assert_eq!(get(poly, 70), Some(if closed { "1" } else { "0" }));
            }
            assert!(!actual.iter().any(|e| kind(e) == "SPLINE"));
            continue;
        }
        let reference = entities(&export(&open, &DxfOptions { version, ..opts(&open) }).unwrap());
        assert_eq!(actual.len(), cases.len());
        for ((spline, reference), &(closed, _)) in actual.iter().zip(&reference).zip(&cases) {
            assert_eq!(kind(spline), "SPLINE");
            assert_eq!(get(spline, 70), Some(if closed { "9" } else { "8" }), "{version:?}");
            let mut normalized = spline.clone();
            normalized.iter_mut().filter(|p| p.0 == 70).for_each(|p| p.1 = "8".into());
            assert_eq!(&normalized, reference, "all other entity properties, knots and controls: {version:?}");
        }
    }
}

#[test]
fn colours_map_to_the_index_palette_or_true_colour() {
    let d = shapes_doc();
    let style = |o: &DxfOutput, i: usize| {
        let e = &entities(o)[i];
        (get(e, 62).map(str::to_string), get(e, 420).map(str::to_string))
    };
    let out = export(&d, &opts(&d)).unwrap();
    assert_eq!(style(&out, 0), (Some("1".into()), Some("16711680".into())), "red: index 1, true colour 0xFF0000");
    assert_eq!(style(&out, 1), style(&out, 0), "the fill's outline has the fill's colour");
    assert_eq!(style(&out, 2), (Some("7".into()), Some("0".into())), "black is index 7");
    assert_eq!(style(&out, 3), (Some("5".into()), Some("255".into())));
    for depth in [ColorDepth::Aci8, ColorDepth::Aci16, ColorDepth::Aci256] {
        let o = export(&d, &DxfOptions { colors: depth, ..opts(&d) }).unwrap();
        assert_eq!(style(&o, 0), (Some("1".into()), None), "{depth:?}");
    }
    let orange = doc_with(|d| {
        vec![path(d, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Paint::solid(Color::from_hex("#ff8000").unwrap()), Paint::None, 0.0)]
    });
    let aci = |depth| get(&entities(&export(&orange, &DxfOptions { colors: depth, ..opts(&orange) }).unwrap())[0], 62).unwrap().to_string();
    assert_eq!(
        (aci(ColorDepth::Aci256), aci(ColorDepth::Aci16), aci(ColorDepth::Aci8)),
        ("30".into(), "30".into(), "2".into()),
        "8 colours: yellow is nearest"
    );
    // True colour needs 2004: earlier versions fall back to indices, and say so.
    let old = export(&d, &DxfOptions { version: DxfVersion::R2000, ..opts(&d) }).unwrap();
    assert_eq!(style(&old, 0), (Some("1".into()), None));
    assert!(old.warnings.iter().any(|w| w.contains("true colour")));
}

/// A CMYK document draws a solid colour, a gradient's stops and the art of a pattern in the inks they
/// separate into, and the drawing has the colours those show. An RGB document's have their own.
#[test]
fn colours_of_a_cmyk_document_are_those_its_inks_show() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let (gray, blue) = (Color::gray(0.5), Color::rgb(0.0, 0.0, 1.0));
    for mode in [vectorcraft_doc::ColorMode::Cmyk, vectorcraft_doc::ColorMode::Rgb] {
        let stops = vec![GradientStop::new(0.0, gray), GradientStop::new(1.0, blue)];
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
        let paints = [Paint::solid(gray), gradient, vectorcraft_doc::pattern::pattern_paint("tiles")];
        let square = |x: f64| shapes::rectangle(Rect::new(x, 10.0, x + 10.0, 20.0));
        let mut d = doc_with(|d| paints.into_iter().zip([10.0, 30.0, 50.0]).map(|(paint, x)| path(d, square(x), paint, Paint::None, 0.0)).collect());
        let art = vec![Arc::new(path(&mut d, square(0.0), Paint::solid(blue), Paint::None, 0.0))];
        d.patterns.push(vectorcraft_doc::PatternDef::new("tiles", art));
        d.color_mode = mode;
        let shown = |c: Color| {
            let c = if mode == vectorcraft_doc::ColorMode::Cmyk { c.separated() } else { c };
            let [r, g, b, _] = c.to_rgba8(1.0);
            [r, g, b]
        };
        let (gray, blue) = (shown(gray), shown(blue));
        let mean = [0, 1, 2].map(|i| ((f64::from(gray[i]) + f64::from(blue[i])) / 2.0).round() as u8);
        let want = [gray, mean, blue].map(|[r, g, b]| u32::from_be_bytes([0, r, g, b]).to_string());
        let mut colours: Vec<String> = entities(&export(&d, &opts(&d)).unwrap()).iter().filter_map(|e| get(e, 420).map(str::to_string)).collect();
        colours.dedup();
        assert_eq!(colours, want, "{mode:?}");
    }
}

#[test]
fn units_scale_coordinates_and_set_insunits() {
    let d = shapes_doc();
    let insunits = |o: &DxfOutput| header(&pairs(&o.bytes), "$INSUNITS");
    let max_x = |o: &DxfOutput| all(&entities(o)[2], 10).into_iter().fold(f64::MIN, f64::max);
    let mm = export(&d, &DxfOptions { unit: Unit::Millimeters, ..opts(&d) }).unwrap();
    assert_eq!(insunits(&mm).as_deref(), Some("4"));
    assert!((max_x(&mm) - 110.0 * 25.4 / 72.0).abs() < 1e-5);
    assert_eq!(header(&pairs(&mm.bytes), "$MEASUREMENT").as_deref(), Some("1"));
    let inches = export(&d, &DxfOptions { unit: Unit::Inches, ..opts(&d) }).unwrap();
    assert_eq!(insunits(&inches).as_deref(), Some("1"));
    // 1 in = 10 units: unitless, coordinates ten times larger.
    let scaled = export(&d, &DxfOptions { unit: Unit::Inches, scale: 10.0, ..opts(&d) }).unwrap();
    assert_eq!(insunits(&scaled).as_deref(), Some("0"));
    assert!((max_x(&scaled) - 110.0 / 72.0 * 10.0).abs() < 1e-5);
    // Lineweights: 1 pt is 0.35 mm, scaled with the drawing only when asked.
    assert_eq!(get(&entities(&scaled)[2], 370), Some("35"));
    let heavy = export(&d, &DxfOptions { unit: Unit::Inches, scale: 2.0, scale_lineweights: true, ..opts(&d) }).unwrap();
    assert_eq!(get(&entities(&heavy)[2], 370), Some("70"));
    assert!(export(&d, &DxfOptions { scale: 0.0, ..opts(&d) }).is_err());
    assert!(export(&d, &DxfOptions { scale: f64::NAN, ..opts(&d) }).is_err());
}

/// R14 and earlier have no `$INSUNITS`: a drawing in inches says that its unit is lost, and reads
/// back in millimeters unless the unit is set on import.
#[test]
fn versions_before_2000_say_that_the_unit_is_not_recorded() {
    let d = shapes_doc();
    let notes = |o: &DxfOutput| o.warnings.iter().filter(|w| w.contains("records no drawing unit")).count();
    let unit_note = |o: &DxfOutput| notes(o) > 0;
    let inches = |version, scale| export(&d, &DxfOptions { version, unit: Unit::Inches, scale, ..opts(&d) }).unwrap();
    for version in [DxfVersion::R12, DxfVersion::R13, DxfVersion::R14] {
        for unit in [Unit::Inches, Unit::Millimeters] {
            let out = export(&d, &DxfOptions { version, unit, ..opts(&d) }).unwrap();
            assert_eq!(notes(&out), 1, "{version:?} {unit:?}: {:?}", out.warnings);
        }
    }
    let r14 = inches(DxfVersion::R14, 1.0);
    assert_eq!(header(&pairs(&r14.bytes), "$INSUNITS"), None);
    // 2000 records the unit; a scaled drawing is unitless in every version; points have no code
    // and get their own note (`units_without_an_insunits_code_say_so_and_name_the_unit_they_open_in`).
    assert!(!unit_note(&inches(DxfVersion::R2000, 1.0)));
    assert!(!unit_note(&inches(DxfVersion::R14, 10.0)));
    let points = export(&d, &DxfOptions { version: DxfVersion::R14, ..opts(&d) }).unwrap();
    assert!(!unit_note(&points));
    // Read back without a unit, the 170 pt wide art is 170 / 72 mm wide, not 170 / 72 in.
    let back = import(&r14.bytes, &ImportOptions::default()).unwrap();
    let ids: Vec<_> = back.document.layers.iter().flat_map(|l| l.children().unwrap().iter().map(|n| n.id)).collect();
    let w = back.document.bounds_of(&ids, false).unwrap().width();
    assert!((w - 170.0 / 25.4).abs() < 1e-3, "{w}");
}

/// A 1:1 DXF or DWG in a unit `$INSUNITS` names opens again at the art's size. Points, picas,
/// pixels, Q and Ha have no code: the drawing is unitless, the export says so, and the note names
/// the unit VectorCraft reads it in, which is the size it opens at.
#[test]
fn units_without_an_insunits_code_say_so_and_name_the_unit_they_open_in() {
    dwg::allow_in_process();
    let d = shapes_doc();
    let width = |bytes: &[u8]| {
        let back = import(bytes, &ImportOptions::default()).unwrap();
        let ids: Vec<_> = back.document.layers.iter().flat_map(|l| l.children().unwrap().iter().map(|n| n.id)).collect();
        back.document.bounds_of(&ids, false).unwrap().width()
    };
    let notes = |o: &DxfOutput| o.warnings.iter().filter(|w| w.contains("no unit code")).cloned().collect::<Vec<_>>();
    let original = width(&export(&d, &DxfOptions { unit: Unit::Millimeters, ..opts(&d) }).unwrap().bytes);
    // R14 has no `$MEASUREMENT`; the units it can't record either have their own note
    // (`versions_before_2000_say_that_the_unit_is_not_recorded`).
    for version in [DxfVersion::R14, DxfVersion::R2018] {
        for unit in Unit::EAST_ASIAN {
            if insunits_code(unit).is_some() && !version.r2000() {
                continue;
            }
            let out = export(&d, &DxfOptions { version, unit, ..opts(&d) }).unwrap();
            let notes = notes(&out);
            let opened = if insunits_code(unit).is_some() {
                assert!(notes.is_empty(), "{version:?} {unit:?}: {notes:?}");
                unit
            } else {
                assert_eq!(notes.len(), 1, "{version:?} {unit:?}: {:?}", out.warnings);
                if notes[0].contains("VectorCraft assumes inches") { Unit::Inches } else { Unit::Millimeters }
            };
            let want = original * opened.points() / unit.points();
            let mut files = vec![("DXF", out.bytes.clone())];
            if version.r2000() {
                files.push(("DWG", dwg::from_dxf(&out.bytes, version).unwrap().0));
            }
            for (format, bytes) in files {
                let got = width(&bytes);
                assert!((got - want).abs() < 1e-5 * want, "{format} {version:?} in {unit:?} opens {got} pt wide, the note says {want}");
            }
        }
    }
    // A scaled drawing is unitless by design and has no such note.
    assert!(notes(&export(&d, &DxfOptions { scale: 10.0, ..opts(&d) }).unwrap()).is_empty());
}

#[test]
fn the_cnc_preset_writes_version_2000_in_millimeters_with_type_as_paths_and_strokes_as_lines() {
    let mut d = text_doc("Cut", 20.0);
    let layer = d.layers[0].id;
    let frame = path(&mut d, shapes::rectangle(Rect::new(5.0, 5.0, 195.0, 95.0)), Paint::None, Paint::solid(Color::BLACK), 10.0);
    d.insert(Some(layer), usize::MAX, frame).unwrap();
    let o = DxfOptions { region: d.artboards[0].rect, ..DxfPreset::Cnc.options() };
    let out = export(&d, &o).unwrap();
    let p = pairs(&out.bytes);
    assert_eq!(header(&p, "$ACADVER").as_deref(), Some("AC1015"));
    assert_eq!(header(&p, "$INSUNITS").as_deref(), Some("4"));
    let k = kinds(&out);
    assert!(!k.iter().any(|k| matches!(k.as_str(), "TEXT" | "MTEXT" | "IMAGE")), "type is paths: {k:?}");
    assert!(k.len() > 2, "the glyphs' outlines: {k:?}");
    // The 10 pt stroke (wider than the widest lineweight) is one center line, not a filled outline.
    assert_eq!(k.last().map(String::as_str), Some("LWPOLYLINE"), "{k:?}");
    assert_ne!(k.get(k.len() - 2).map(String::as_str), Some("LWPOLYLINE"), "{k:?}");
    assert!(out.images.is_empty());
    assert_eq!(DxfPreset::of(&o), DxfPreset::Cnc);
    assert_eq!(DxfPreset::of(&DxfOptions { colors: ColorDepth::True, ..o.clone() }), DxfPreset::Custom);
    assert_eq!(DxfPreset::of(&DxfOptions { include_images: true, ..o.clone() }), DxfPreset::Custom);
    assert_eq!(DxfPreset::of(&DxfOptions { include_hatches: true, ..o.clone() }), DxfPreset::Custom);
    assert_eq!(DxfPreset::of(&DxfOptions::default()), DxfPreset::Custom);
    assert_eq!(DxfPreset::from_id(" CNC "), Some(DxfPreset::Cnc));
}

/// A 4 × 2 px PNG placed at (10, 20) under key `raster-1`, and before it in paint order
/// `fill`'s rectangle.
fn image_and_fill_doc(fill: Paint) -> Document {
    let png = craft_image_codecs::encode(
        &craft_image_codecs::Image::from_raw(
            4,
            2,
            craft_image_codecs::ChannelLayout::Rgba,
            craft_image_codecs::SampleType::U8,
            [0u8, 0, 255, 255].repeat(8),
        )
        .unwrap(),
        craft_image_codecs::Format::Png,
        &craft_image_codecs::EncodeOptions::default(),
    )
    .unwrap();
    let mut d = doc_with(|d| {
        let im = ImageObject {
            key: "raster-1".into(),
            width: 4,
            height: 2,
            xf: Affine::translate((10.0, 20.0)) * Affine::scale(5.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        vec![
            path(d, shapes::rectangle(Rect::new(50.0, 10.0, 150.0, 60.0)), fill, Paint::None, 0.0),
            Node::new(d.alloc_id(), NodeKind::Image(Box::new(im))),
        ]
    });
    d.images.insert("raster-1".into(), ImageBlob { mime: "image/png".into(), bytes: Arc::new(png), proxy: None, file_font: Default::default() });
    d
}

const IMAGES_OFF: &str = "placed images are left out (Include Placed Images is off)";
const HATCHES_OFF: &str = "fill hatches are left out: filled areas are written as their outlines (Include Fill Hatches is off)";

/// Three steps between a clipping group with a red member and a blue path. The first is the clipping
/// group with the path's fill as its own, which is hatched as the fills of the other steps and the
/// path are.
#[test]
fn a_step_that_is_a_group_with_a_fill_of_its_own_is_hatched() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec};

    let d = doc_with(|d| {
        let left = shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0));
        let clip = path(d, left.clone(), Paint::None, Paint::None, 0.0);
        let member = path(d, left, Paint::solid(Color::rgb8(255, 0, 0)), Paint::None, 0.0);
        let mut window = Node::group(d.alloc_id(), vec![clip.into(), member.into()]);
        window.set_clips(true);
        let blue = Paint::solid(Color::rgb8(0, 0, 255));
        let last = path(d, shapes::rectangle(Rect::new(150.0, 10.0, 170.0, 30.0)), blue, Paint::None, 0.0);
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() });
        vec![Node::new(d.alloc_id(), NodeKind::Blend { children: vec![window.into(), last.into()], spec })]
    });
    let out = export(&d, &opts(&d)).unwrap();
    let hatches = |color: &str| entities(&out).iter().filter(|e| kind(e) == "HATCH" && get(e, 420) == Some(color)).count();
    assert_eq!((hatches("16711680"), hatches("255")), (2, 4), "the red members of the group and its step; three steps and the path");
    assert!(!out.warnings.iter().any(|w| w == vectorcraft_effects::GROUP_PAINT_LEFT_OUT), "{:?}", out.warnings);
}

#[test]
fn fills_without_hatches_keep_their_outlines() {
    let d = shapes_doc();
    let out = export(&d, &DxfOptions { include_hatches: false, ..opts(&d) }).unwrap();
    assert_eq!(kinds(&out), ["LWPOLYLINE", "LWPOLYLINE", "CIRCLE"], "the fill's outline, the stroke, the circle");
    assert!(art_warnings(&out).is_empty(), "{:?}", out.warnings);
    assert_eq!(out.setting_notes, [HATCHES_OFF]);
    let e = entities(&out);
    assert_eq!((get(&e[0], 70), get(&e[0], 370)), (Some("1"), None), "the closed outline, without a lineweight");
    // Hatches stay by default, with no note.
    let on = export(&d, &opts(&d)).unwrap();
    assert!(kinds(&on).iter().any(|k| k == "HATCH") && on.setting_notes.is_empty());
    // The outlines are the ones written beside hatches, also for overlapping subpaths, which are
    // merged first; a fill with no area (a flat rectangle, a diagonal line) writes nothing either way.
    let compound = doc_with(|d| {
        let mut bp = shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)).to_bezpath();
        bp.extend(shapes::rectangle(Rect::new(40.0, 40.0, 90.0, 90.0)).to_bezpath().elements().iter().copied());
        let p = PathData::from_bezpath(&bp);
        vec![
            path(d, p, Paint::solid(Color::BLACK), Paint::None, 0.0),
            path(d, shapes::rectangle(Rect::new(10.0, 70.0, 90.0, 70.0)), Paint::solid(Color::BLACK), Paint::None, 0.0),
            path(d, shapes::line(Point::new(100.0, 10.0), Point::new(150.0, 60.0)), Paint::solid(Color::BLACK), Paint::None, 0.0),
        ]
    });
    let without_hatches = |o: &DxfOutput| {
        let mut e = entities(o);
        e.retain(|x| kind(x) != "HATCH");
        e.into_iter().map(|x| x.into_iter().filter(|p| p.0 != 5).collect::<Pairs>()).collect::<Vec<_>>()
    };
    let (c_on, c_off) =
        (export(&compound, &opts(&compound)).unwrap(), export(&compound, &DxfOptions { include_hatches: false, ..opts(&compound) }).unwrap());
    assert_eq!(kinds(&c_on), ["LWPOLYLINE", "HATCH"], "one merged outline");
    assert_eq!(without_hatches(&c_off), without_hatches(&c_on));
    assert_eq!(without_hatches(&out), without_hatches(&on));
    // Strokes outlined for their look are areas too: their outlines stay.
    let altered =
        export(&d, &DxfOptions { include_hatches: false, alter_paths: true, preserve: Preserve::Editability, version: DxfVersion::R14, ..opts(&d) })
            .unwrap();
    assert!(!kinds(&altered).iter().any(|k| k == "HATCH") && !kinds(&altered).is_empty(), "{:?}", kinds(&altered));
    // Nothing filled: no note.
    let lines = doc_with(|d| vec![path(d, shapes::ellipse(Rect::new(120.0, 20.0, 180.0, 80.0)), Paint::None, Paint::solid(Color::BLACK), 1.0)]);
    let none = export(&lines, &DxfOptions { include_hatches: false, ..opts(&lines) }).unwrap();
    assert!(art_warnings(&none).is_empty() && none.setting_notes.is_empty());
    // R12 has no hatches anyway: the same outlines, and its own note alone.
    let r12 = |include_hatches| export(&d, &DxfOptions { version: DxfVersion::R12, include_hatches, ..opts(&d) }).unwrap();
    let (off, on) = (r12(false), r12(true));
    assert_eq!(off.bytes, on.bytes);
    assert_eq!(off.warnings, on.warnings);
    assert!(off.setting_notes.is_empty());
}

/// 800 diamonds, each around the one before, have more overlapping pairs of segments than one sweep
/// takes. They are united a few at a time into the largest one.
#[test]
fn a_fill_with_very_many_overlaps_is_written_as_one_outline() {
    use craft_geom::FillRule;

    let mut bp = craft_geom::BezPath::new();
    for i in 0..800 {
        let r = 20.0 + 0.02 * f64::from(i);
        bp.move_to((50.0 - r, 50.0));
        bp.line_to((50.0, 50.0 - r));
        bp.line_to((50.0 + r, 50.0));
        bp.line_to((50.0, 50.0 + r));
        bp.close_path();
    }
    let written = |bp: &craft_geom::BezPath, fill_rule| {
        let d = filled_doc(bp, fill_rule);
        let out = export(&d, &opts(&d)).unwrap();
        let loops = entities(&out).iter().find(|e| kind(e) == "HATCH").and_then(|h| get(h, 91)?.trim().parse::<usize>().ok());
        let outlines = kinds(&out).iter().filter(|k| *k == "LWPOLYLINE").count();
        (outlines, loops, art_warnings(&out).contains(&crate::scene::UNRESOLVED_FILLS))
    };
    assert_eq!(written(&bp, FillRule::NonZero), (1, Some(1), false));
    // The overlaps of an even-odd fill are part of its look: every outline stays, without a warning.
    assert_eq!(written(&bp, FillRule::EvenOdd), (800, Some(800), false));
    // A bar that turns the other way cancels the diamonds where it lies over them, so they can't be
    // united in parts: every outline is written, with a warning.
    for (i, p) in [(0.0, 45.0), (0.0, 55.0), (100.0, 55.0), (100.0, 45.0)].into_iter().enumerate() {
        if i == 0 { bp.move_to(p) } else { bp.line_to(p) }
    }
    bp.close_path();
    assert_eq!(written(&bp, FillRule::NonZero), (801, Some(801), true));
    // Without hatches the warning is about the outlines alone.
    let d = filled_doc(&bp, FillRule::NonZero);
    for o in [DxfOptions { version: DxfVersion::R12, ..opts(&d) }, DxfOptions { include_hatches: false, ..opts(&d) }] {
        let out = export(&d, &o).unwrap();
        let warnings = art_warnings(&out);
        assert!(warnings.contains(&crate::scene::UNRESOLVED_OUTLINES), "{:?}: {warnings:?}", o.version);
        assert!(!warnings.contains(&crate::scene::UNRESOLVED_FILLS), "{:?}: {warnings:?}", o.version);
    }
}

/// A black fill of `bp` by `fill_rule`, without a stroke.
fn filled_doc(bp: &craft_geom::BezPath, fill_rule: craft_geom::FillRule) -> Document {
    doc_with(|d| {
        let mut n = path(d, PathData::from_bezpath(bp), Paint::solid(Color::BLACK), Paint::None, 0.0);
        let NodeKind::Path { rule, .. } = &mut n.kind else { panic!("a path") };
        *rule = fill_rule;
        vec![n]
    })
}

/// The corners of each outline that a black fill of `bp` by `fill_rule` is written with in `version`,
/// and of each loop of its hatch.
fn outlines_and_loops(bp: &craft_geom::BezPath, fill_rule: craft_geom::FillRule, version: DxfVersion) -> (Vec<usize>, Vec<usize>) {
    let d = filled_doc(bp, fill_rule);
    let e = entities(&export(&d, &DxfOptions { version, ..opts(&d) }).unwrap());
    let outlines = (0..e.len()).filter(|i| matches!(kind(&e[*i]), "LWPOLYLINE" | "POLYLINE")).map(|i| vertices(&e, i).len()).collect();
    let loops = e.iter().filter(|o| kind(o) == "HATCH").flat_map(|h| all(h, 93)).map(|n| n as usize).collect();
    (outlines, loops)
}

/// Two overlapping squares of one path are written as the outline of both, in R12 as in later
/// versions. Those of an even-odd fill leave their overlap open, and each keeps its outline.
#[test]
fn overlapping_subpaths_of_a_non_zero_fill_have_one_outline_in_every_version() {
    use craft_geom::FillRule::{EvenOdd, NonZero};
    let mut bp = shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)).to_bezpath();
    bp.extend(shapes::rectangle(Rect::new(40.0, 40.0, 90.0, 90.0)).to_bezpath().elements().iter().copied());
    assert_eq!(outlines_and_loops(&bp, NonZero, DxfVersion::R12), (vec![8], vec![]));
    assert_eq!(outlines_and_loops(&bp, NonZero, DxfVersion::R2018), (vec![8], vec![8]));
    assert_eq!(outlines_and_loops(&bp, EvenOdd, DxfVersion::R12), (vec![4, 4], vec![]));
    assert_eq!(outlines_and_loops(&bp, EvenOdd, DxfVersion::R2018), (vec![4, 4], vec![4, 4]));
}

/// Two lines of one path enclose no area. R12, which has no fills, keeps both, also beside a square.
#[test]
fn r12_keeps_the_lines_of_a_fill_without_an_area() {
    let mut bp = shapes::line(Point::new(10.0, 10.0), Point::new(60.0, 60.0)).to_bezpath();
    bp.extend(shapes::line(Point::new(60.0, 10.0), Point::new(10.0, 60.0)).to_bezpath().elements().iter().copied());
    let written = |bp: &craft_geom::BezPath| {
        let d = filled_doc(bp, craft_geom::FillRule::NonZero);
        kinds(&export(&d, &DxfOptions { version: DxfVersion::R12, ..opts(&d) }).unwrap())
    };
    assert_eq!(written(&bp), ["LINE", "LINE"]);
    bp.extend(shapes::rectangle(Rect::new(70.0, 10.0, 90.0, 30.0)).to_bezpath().elements().iter().copied());
    let square = ["POLYLINE", "VERTEX", "VERTEX", "VERTEX", "VERTEX", "SEQEND"];
    assert_eq!(written(&bp), [&square[..], &["LINE", "LINE"]].concat());

    // A corner drawn out and back, and a bar too thin to unite.
    let mut thin = shapes::rectangle(Rect::new(70.0, 10.0, 90.0, 30.0)).to_bezpath();
    thin.move_to((10.0, 10.0));
    [(10.0, 60.0), (60.0, 60.0), (10.0, 60.0)].into_iter().for_each(|p| thin.line_to(p));
    thin.close_path();
    thin.extend(shapes::rectangle(Rect::new(20.0, 10.0, 20.005, 40.0)).to_bezpath().elements().iter().copied());
    assert_eq!(written(&thin), [square, square, square].concat());

    // Two alike squares that wind against each other cover nothing.
    let mut canceled = shapes::rectangle(Rect::new(70.0, 10.0, 90.0, 30.0)).to_bezpath();
    canceled.extend(canceled.reverse_subpaths());
    assert_eq!(written(&canceled), Vec::<String>::new());
}

/// R12 writes the square's outline and the line outside it.
#[test]
fn r12_omits_a_thin_subpath_inside_the_united_fill() {
    let mut bp = shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)).to_bezpath();
    bp.move_to((20.0, 30.0));
    bp.line_to((40.0, 30.0));
    bp.move_to((70.0, 30.0));
    bp.line_to((90.0, 30.0));

    let d = filled_doc(&bp, craft_geom::FillRule::NonZero);
    let out = export(&d, &DxfOptions { version: DxfVersion::R12, ..opts(&d) }).unwrap();
    assert_eq!(kinds(&out), ["POLYLINE", "VERTEX", "VERTEX", "VERTEX", "VERTEX", "SEQEND", "LINE"]);
    let e = entities(&out);
    let line = e.last().unwrap();
    assert_eq!(all(line, 10), [70.0]);
    assert_eq!(all(line, 11), [90.0]);
}

/// R12 cuts a thin subpath at the outline of the fill and writes the parts of it that lie outside.
#[test]
fn r12_cuts_a_thin_subpath_where_it_crosses_the_united_fill() {
    // Lines beside a square from 10 to 60, and the x of the points of each part. A closed line goes out and back.
    let level = |from: f64, to: f64| vec![(from, 30.0), (to, 30.0)];
    let bridge = vec![(30.0, 30.0), (30.0, 0.0), (50.0, 0.0), (50.0, 30.0), (50.0, 0.0), (30.0, 0.0)];
    let along = vec![(20.0, 50.0), (20.0, 60.0), (40.0, 60.0), (40.0, 90.0), (40.0, 60.0), (20.0, 60.0)];
    for (case, points, closed, outside) in [
        ("through the square", level(0.0, 100.0), false, vec![vec![0.0, 10.0], vec![60.0, 100.0]]),
        ("from inside", level(30.0, 100.0), false, vec![vec![60.0, 100.0]]),
        ("to inside", level(0.0, 30.0), false, vec![vec![0.0, 10.0]]),
        ("backward", level(100.0, 0.0), false, vec![vec![100.0, 60.0], vec![10.0, 0.0]]),
        ("up to the square", level(0.0, 10.0), false, vec![vec![0.0, 10.0]]),
        ("closed", level(30.0, 100.0), true, vec![vec![60.0, 100.0, 60.0]]),
        ("out and in at another place", bridge, true, vec![vec![50.0, 50.0, 30.0, 30.0], vec![30.0, 30.0, 50.0, 50.0]]),
        ("along the edge and out", along, true, vec![vec![40.0, 40.0, 40.0]]),
        ("on the edge", vec![(20.0, 60.0), (40.0, 60.0)], false, vec![]),
        ("on the edge but for rounding", vec![(20.0, 60.001), (40.0, 60.001)], false, vec![]),
        ("on the edge and past the corner", vec![(20.0, 60.0), (100.0, 60.0)], false, vec![vec![60.0, 100.0]]),
    ] {
        let mut bp = shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)).to_bezpath();
        bp.extend(PathData::single(SubPath::polyline(&points.iter().map(|&p| p.into()).collect::<Vec<_>>(), closed)).to_bezpath());
        let d = filled_doc(&bp, craft_geom::FillRule::NonZero);
        let e = entities(&export(&d, &DxfOptions { version: DxfVersion::R12, ..opts(&d) }).unwrap());
        let parts: Vec<Vec<f64>> = (0..e.len())
            .filter_map(|i| match kind(&e[i]) {
                "POLYLINE" => Some(vertices(&e, i).iter().map(|v| v.0).collect()),
                "LINE" => Some([all(&e[i], 10), all(&e[i], 11)].concat()),
                _ => None,
            })
            .collect();
        // The first is the outline of the square.
        assert_eq!(parts[1..], outside, "{case}: {parts:?}");
    }
}

/// Each quarter of this line is 0.005 pt from the edge of a rectangle, which counts as on its outline. Between them it
/// lies outside the fill.
#[test]
fn r12_writes_a_thin_subpath_that_passes_close_to_the_united_fill() {
    let mut bp = craft_geom::BezPath::new();
    for x in [25.0, 50.0, 75.0] {
        bp.extend(shapes::rectangle(Rect::new(x - 1.0, 0.005, x + 1.0, 10.0)).to_bezpath());
    }
    bp.move_to((0.0, 0.0));
    bp.line_to((100.0, 0.0));
    let d = filled_doc(&bp, craft_geom::FillRule::NonZero);
    let out = export(&d, &DxfOptions { version: DxfVersion::R12, ..opts(&d) }).unwrap();
    let e = entities(&out);
    let lines: Vec<_> = e.iter().filter(|entity| kind(entity) == "LINE").map(|line| (all(line, 10), all(line, 11))).collect();
    assert_eq!(lines, [(vec![0.0], vec![100.0])]);
    assert!(!art_warnings(&out).contains(&crate::scene::UNCUT_LINES));
}

/// R12 leaves out a thin subpath that goes out and back along a curve of the outline, and writes one that goes on from
/// there.
#[test]
fn r12_omits_a_thin_subpath_along_a_curve_of_the_united_fill() {
    let circle = shapes::ellipse(Rect::new(10.0, 10.0, 90.0, 90.0)).to_bezpath();
    let curve = circle.segments().next().unwrap();
    let (start, end) = (curve.start(), curve.end());
    for (past, parts) in [(None, 1), (Some(end + 20.0 * (end - Point::new(50.0, 50.0)).normalize()), 2)] {
        let mut bp = circle.clone();
        bp.move_to(start);
        bp.push(curve.as_path_el());
        if let Some(past) = past {
            bp.line_to(past);
            bp.line_to(end);
        }
        bp.push(curve.reverse().as_path_el());
        bp.close_path();
        let d = filled_doc(&bp, craft_geom::FillRule::NonZero);
        let out = export(&d, &DxfOptions { version: DxfVersion::R12, ..opts(&d) }).unwrap();
        let drawn = kinds(&out);
        assert_eq!(drawn.iter().filter(|k| ["POLYLINE", "LINE", "CIRCLE"].contains(&k.as_str())).count(), parts, "{past:?}: {drawn:?}");
    }
}

/// An even-odd fill is not united, so R12 writes its lines whole.
#[test]
fn r12_writes_a_thin_subpath_of_an_even_odd_fill_whole() {
    let mut bp = shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)).to_bezpath();
    bp.move_to((0.0, 30.0));
    bp.line_to((100.0, 30.0));
    let d = filled_doc(&bp, craft_geom::FillRule::EvenOdd);
    let out = export(&d, &DxfOptions { version: DxfVersion::R12, ..opts(&d) }).unwrap();
    let e = entities(&out);
    let line = e.iter().find(|entity| kind(entity) == "LINE").unwrap();
    assert_eq!((all(line, 10), all(line, 11)), (vec![0.0], vec![100.0]));
}

/// A line with more points than the search for its crossings takes is not cut, and a warning says so. A line
/// apart from the square needs no cut.
#[test]
fn r12_reports_a_thin_subpath_that_is_too_complex_to_cut() {
    let most = craft_pathops::addons::pathtools::MAX_CROSSING_SEGMENTS as u32;
    for (segments, y, parts, warned) in [(200, 30.0, 2, false), (most + 1, 30.0, 1, true), (most + 1, 80.0, 1, false)] {
        let mut bp = shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)).to_bezpath();
        bp.move_to((0.0, y));
        (1..=segments).for_each(|i| bp.line_to((100.0 * f64::from(i) / f64::from(segments), y)));
        let d = filled_doc(&bp, craft_geom::FillRule::NonZero);
        let out = export(&d, &DxfOptions { version: DxfVersion::R12, ..opts(&d) }).unwrap();
        assert_eq!(kinds(&out).iter().filter(|k| *k == "POLYLINE").count(), 1 + parts, "{segments} at {y}");
        assert_eq!(art_warnings(&out).contains(&crate::scene::UNCUT_LINES), warned, "{segments} at {y}");
    }
}

/// R12 keeps the line in the hole and omits the line in the filled ring.
#[test]
fn r12_keeps_a_thin_subpath_in_a_hole() {
    let mut bp = shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)).to_bezpath();
    bp.extend(shapes::rectangle(Rect::new(30.0, 30.0, 70.0, 70.0)).to_bezpath().reverse_subpaths());
    bp.move_to((40.0, 50.0));
    bp.line_to((60.0, 50.0));
    bp.move_to((20.0, 20.0));
    bp.line_to((20.0, 80.0));

    let d = filled_doc(&bp, craft_geom::FillRule::NonZero);
    let out = export(&d, &DxfOptions { version: DxfVersion::R12, ..opts(&d) }).unwrap();
    let e = entities(&out);
    let lines: Vec<_> = e.iter().filter(|entity| kind(entity) == "LINE").collect();
    assert_eq!(lines.len(), 1);
    assert_eq!(all(lines[0], 10), [40.0]);
    assert_eq!(all(lines[0], 11), [60.0]);
}

/// `n` points around (50, 50), each `step` of a turn after the one before, at the distances
/// `radii` in turn, as one closed subpath.
fn around(n: u32, step: f64, radii: [f64; 2]) -> craft_geom::BezPath {
    let mut bp = craft_geom::BezPath::new();
    for (i, r) in (0..n).zip(radii.into_iter().cycle()) {
        let p = Point::new(50.0, 50.0) + r * craft_geom::Vec2::from_angle(f64::from(i) * step * std::f64::consts::TAU + 0.2);
        if i == 0 { bp.move_to(p) } else { bp.line_to(p) }
    }
    bp.close_path();
    bp
}

/// A star drawn as one line of five strokes covers its middle twice. A non-zero fill of it is its
/// outside with five tips and five inner corners; an even-odd fill keeps the line.
#[test]
fn a_non_zero_fill_that_crosses_itself_is_written_as_its_outside() {
    use craft_geom::FillRule::{EvenOdd, NonZero};
    let star = around(5, 0.4, [40.0, 40.0]);
    assert_eq!(outlines_and_loops(&star, NonZero, DxfVersion::R2018), (vec![10], vec![10]));
    assert_eq!(outlines_and_loops(&star, NonZero, DxfVersion::R12), (vec![10], vec![]));
    assert_eq!(outlines_and_loops(&star, EvenOdd, DxfVersion::R2018), (vec![5], vec![5]));
}

/// An open spiral that turns twice has one outline and one hatch loop.
#[test]
fn a_non_zero_fill_of_an_open_spiral_has_one_outline() {
    use std::f64::consts::FRAC_PI_2;

    use craft_geom::Vec2;

    let center = Point::new(50.0, 50.0);
    let sample = |i: i32| {
        let radius = 20.0 + 2.0 * f64::from(i);
        let angle = f64::from(i) * FRAC_PI_2;
        let point = center + radius * Vec2::from_angle(angle);
        let handle = (0.5523 * radius) * Vec2::from_angle(angle + FRAC_PI_2);
        (point, handle)
    };
    let mut spiral = craft_geom::BezPath::new();
    spiral.move_to(sample(0).0);
    for i in 0..8 {
        let (start, start_handle) = sample(i);
        let (end, end_handle) = sample(i + 1);
        spiral.curve_to(start + start_handle, end - end_handle, end);
    }

    let d = filled_doc(&spiral, craft_geom::FillRule::NonZero);
    let r2018 = export(&d, &DxfOptions { version: DxfVersion::R2018, ..opts(&d) }).unwrap();
    let e = entities(&r2018);
    assert_eq!(e.len(), 2, "one outline and its hatch: {:?}", kinds(&r2018));
    assert_eq!((kind(&e[1]), get(&e[1], 91)), ("HATCH", Some("1")));

    let r12 = export(&d, &DxfOptions { version: DxfVersion::R12, ..opts(&d) }).unwrap();
    assert_eq!(kinds(&r12).iter().filter(|kind| !matches!(kind.as_str(), "VERTEX" | "SEQEND")).count(), 1);
}

/// One line that goes around a square three times fills it by either rule. A non-zero fill of it is
/// written with the square once.
#[test]
fn a_non_zero_fill_that_goes_around_three_times_has_one_outline() {
    use craft_geom::FillRule::{EvenOdd, NonZero};
    let mut square = craft_geom::BezPath::new();
    square.move_to((10.0, 10.0));
    let corners = [(60.0, 10.0), (60.0, 60.0), (10.0, 60.0), (10.0, 10.0)];
    corners.into_iter().cycle().take(11).for_each(|p| square.line_to(p));
    square.close_path();
    assert_eq!(outlines_and_loops(&square, NonZero, DxfVersion::R2018), (vec![4], vec![4]));
    assert_eq!(outlines_and_loops(&square, NonZero, DxfVersion::R12), (vec![4], vec![]));
    assert_eq!(outlines_and_loops(&square, EvenOdd, DxfVersion::R2018), (vec![12], vec![12]));

    // Around one square three times, then around one at its corner three times the other way.
    let mut squares = craft_geom::BezPath::new();
    squares.move_to((50.0, 50.0));
    let one = [(50.0, 10.0), (10.0, 10.0), (10.0, 50.0), (50.0, 50.0)];
    let other = [(90.0, 50.0), (90.0, 90.0), (50.0, 90.0), (50.0, 50.0)];
    [one, one, one, other, other, other].into_iter().flatten().for_each(|p| squares.line_to(p));
    squares.close_path();
    for version in [DxfVersion::R12, DxfVersion::R2018] {
        // The corner that they share is one of each.
        let (outlines, _) = outlines_and_loops(&squares, NonZero, version);
        assert_eq!(outlines.iter().sum::<usize>(), 8, "{version:?}: {outlines:?}");
    }
}

/// A single subpath that goes around a bar twice keeps its original outline with a warning
/// when the union's cleanup drops the bar.
#[test]
fn a_non_zero_fill_too_thin_to_unite_keeps_its_outline_with_a_warning() {
    let mut bp = craft_geom::BezPath::new();
    bp.move_to((10.0, 10.0));
    let corners = [(40.0, 10.0), (40.0, 10.005), (10.0, 10.005), (10.0, 10.0)];
    corners.into_iter().cycle().take(7).for_each(|p| bp.line_to(p));
    bp.close_path();

    let d = filled_doc(&bp, craft_geom::FillRule::NonZero);
    for (version, warning) in [(DxfVersion::R12, crate::scene::UNRESOLVED_OUTLINES), (DxfVersion::R2018, crate::scene::UNRESOLVED_FILLS)] {
        let out = export(&d, &DxfOptions { version, ..opts(&d) }).unwrap();
        assert!(art_warnings(&out).contains(&warning), "{version:?}: {:?}", out.warnings);
        assert_eq!(vertices(&entities(&out), 0).len(), 8, "{version:?}");
    }
}

/// A single subpath with about 4.5 million pairs of overlapping edge boxes exceeds the area
/// probe's limit of 4,194,304 pairs. The fill keeps its original outline with a warning.
#[test]
fn a_non_zero_fill_too_complex_to_probe_keeps_its_outline_with_a_warning() {
    let bp = around(3001, 1500.0 / 3001.0, [40.0, 40.0]);
    let d = filled_doc(&bp, craft_geom::FillRule::NonZero);
    let out = export(&d, &DxfOptions { version: DxfVersion::R2018, ..opts(&d) }).unwrap();
    let e = entities(&out);
    let outlines: Vec<_> = (0..e.len()).filter(|&i| kind(&e[i]) == "LWPOLYLINE").map(|i| vertices(&e, i).len()).collect();
    assert_eq!(outlines, [3001]);
    assert!(art_warnings(&out).contains(&crate::scene::UNRESOLVED_FILLS));
}

/// The outline of a star turns as often as a line that goes around twice, and has no overlap. Its
/// corners are written as they were drawn, in their order.
#[test]
fn a_non_zero_fill_without_an_overlap_keeps_its_line() {
    let star = around(10, 0.1, [15.0, 40.0]);
    let drawn: Vec<Point> = star.elements().iter().filter_map(craft_geom::PathEl::end_point).collect();
    assert_eq!(drawn.len(), 10);
    let d = filled_doc(&star, craft_geom::FillRule::NonZero);
    for version in [DxfVersion::R12, DxfVersion::R2018] {
        let e = entities(&export(&d, &DxfOptions { version, ..opts(&d) }).unwrap());
        let written = vertices(&e, 0);
        assert_eq!(written.len(), drawn.len(), "{version:?}");
        for (p, (x, y, _)) in drawn.iter().zip(written) {
            // y runs up from the bottom of the artboard, which is 100 high.
            assert!(p.distance(Point::new(x, 100.0 - y)) < 1e-4, "{version:?}: {p:?} is written at {x}, {y}");
        }
    }
}

#[test]
fn an_open_path_s_fill_outline_keeps_its_closing_edge() {
    let mut bp = craft_geom::BezPath::new();
    bp.move_to((10.0, 10.0));
    bp.line_to((90.0, 10.0));
    bp.line_to((50.0, 80.0));
    let open = PathData::from_bezpath(&bp);
    let d = doc_with(|d| vec![path(d, open.clone(), Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 1.0)]);
    let closed = |e: &Pairs| get(e, 70).and_then(|v| v.trim().parse::<i64>().ok()).is_some_and(|v| v & 1 == 1);
    for include_hatches in [false, true] {
        let out = export(&d, &DxfOptions { include_hatches, ..opts(&d) }).unwrap();
        let e: Vec<Pairs> = entities(&out).into_iter().filter(|x| kind(x) == "LWPOLYLINE").collect();
        assert_eq!(e.len(), 2, "the fill's outline and the stroke: {:?}", kinds(&out));
        assert!(closed(&e[0]), "the fill's outline closes as the fill does (hatches {include_hatches})");
        assert!(!closed(&e[1]), "the stroke stays open (hatches {include_hatches})");
    }
    // R12 writes the outline alone, closed too.
    let fill_only = doc_with(|d| vec![path(d, open.clone(), Paint::solid(Color::BLACK), Paint::None, 0.0)]);
    let r12 = export(&fill_only, &DxfOptions { version: DxfVersion::R12, ..opts(&fill_only) }).unwrap();
    let e = entities(&r12);
    assert_eq!(kind(&e[0]), "POLYLINE", "{:?}", kinds(&r12));
    assert!(closed(&e[0]), "R12's outline closes as the fill does");
}

#[test]
fn images_can_be_left_out_with_their_files() {
    let d = image_and_fill_doc(Paint::None);
    let out = export(&d, &DxfOptions { include_images: false, ..opts(&d) }).unwrap();
    assert!(entities(&out).is_empty() && out.images.is_empty(), "{:?}", kinds(&out));
    let p = pairs(&out.bytes);
    assert!(!section(&p, "OBJECTS").iter().any(|o| matches!(kind(o), "IMAGEDEF" | "IMAGEDEF_REACTOR" | "RASTERVARIABLES")));
    assert!(!section(&p, "CLASSES").iter().any(|o| get(o, 1) == Some("IMAGE")));
    assert!(art_warnings(&out).is_empty(), "{:?}", out.warnings);
    assert_eq!(out.setting_notes, [IMAGES_OFF]);
    // An image that can't be decoded is not read when images are left out.
    let mut broken = d.clone();
    broken.images.insert(
        "raster-1".into(),
        ImageBlob { mime: "image/png".into(), bytes: Arc::new(b"not a png".to_vec()), proxy: None, file_font: Default::default() },
    );
    let left_out = export(&broken, &DxfOptions { include_images: false, ..opts(&broken) }).unwrap();
    assert!(art_warnings(&left_out).is_empty(), "{:?}", left_out.warnings);
    assert_eq!(left_out.setting_notes, [IMAGES_OFF]);
    assert!(export(&broken, &opts(&broken)).unwrap().warnings.iter().any(|w| w.contains("couldn't be decoded")));
    // R12 has no images anyway: its own note alone.
    let r12 = export(&d, &DxfOptions { version: DxfVersion::R12, include_images: false, ..opts(&d) }).unwrap();
    assert!(r12.warnings.iter().any(|w| w.contains("no images")) && r12.setting_notes.is_empty());
}

/// A fill's raster effect is left out with a warning, and a hidden fill's, which draws nothing,
/// without one.
#[test]
fn a_hidden_fills_raster_effect_gives_no_warning() {
    for visible in [true, false] {
        let mut d = shapes_doc();
        let id = d.layers[0].children().unwrap()[0].id;
        let fill = d.node_mut(id).unwrap().appearance.fill_mut().unwrap();
        fill.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: Default::default(), visible: true });
        fill.visible = visible;
        let out = export(&d, &opts(&d)).unwrap();
        assert_eq!(out.warnings.iter().any(|w| w.contains("raster effects")), visible, "{:?}", out.warnings);
    }
}

/// An image with an EXIF orientation is written with its pixels as stored, as the canvas draws it.
#[test]
fn an_image_with_an_orientation_is_written_as_stored() {
    use image::ImageEncoder as _;
    // A little-endian EXIF block with one entry: Orientation 6, a quarter turn.
    let exif = [b"II".as_slice(), &[0x2a, 0, 8, 0, 0, 0, 1, 0], &[0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0], &[0; 4]].concat();
    let pixels: Vec<u8> = (0..4 * 2).flat_map(|i| [i * 30, 0, 255, 255]).collect();
    let mut file = Vec::new();
    let mut enc = image::codecs::png::PngEncoder::new(&mut file);
    enc.set_exif_metadata(exif).unwrap();
    enc.write_image(&pixels, 4, 2, image::ExtendedColorType::Rgba8).unwrap();
    let mut d = image_and_fill_doc(Paint::None);
    d.images.insert("raster-1".into(), ImageBlob::png(file));
    let out = export(&d, &opts(&d)).unwrap();
    let [image] = out.images.as_slice() else { panic!("{} images", out.images.len()) };
    let written = craft_image_codecs::decode(&image.bytes).unwrap();
    assert_eq!((written.width(), written.height(), written.to_rgba8()), (4, 2, pixels));
    let e = entities(&out).into_iter().find(|e| kind(e) == "IMAGE").expect("an IMAGE");
    assert_eq!([13, 23].map(|c| get(&e, c).unwrap().trim().parse::<f64>().unwrap()), [4.0, 2.0]);
}

/// DXF does not clip, so an image changed by Perspective Distort is written as one image at the
/// placement nearest its corners, with a warning; an undistorted image gets no warning.
#[test]
fn a_distorted_image_is_written_as_its_nearest_parallelogram_with_a_warning() {
    let mut d = image_and_fill_doc(Paint::None);
    let warned = |o: &DxfOutput| o.warnings.iter().any(|w| w.contains("Perspective Distort or Free Distort"));
    assert!(!warned(&export(&d, &opts(&d)).unwrap()));
    let id = d.layers[0].children().unwrap()[1].id;
    let q = [(12.0, 20.0), (28.0, 20.0), (30.0, 30.0), (10.0, 30.0)].map(|(x, y)| Point::new(x, y));
    d.node_mut(id).unwrap().set_image_corners(q).unwrap();
    let out = export(&d, &opts(&d)).unwrap();
    assert!(warned(&out), "{:?}", out.warnings);
    assert_eq!(kinds(&out).iter().filter(|k| *k == "IMAGE").count(), 1, "{:?}", kinds(&out));
    // Placed as an undistorted image with the nearest affine placement as its transform would be.
    let near = vectorcraft_doc::image_quad::nearest_affine(d.node(id).unwrap()).unwrap();
    let mut plain = d.clone();
    let n = plain.node_mut(id).unwrap();
    n.extras_mut().image_quad = None;
    if let NodeKind::Image(im) = &mut n.kind {
        im.xf = near;
    }
    let placement = |o: &DxfOutput| {
        let e = entities(o).into_iter().find(|e| kind(e) == "IMAGE").expect("an IMAGE");
        [10, 20, 11, 21, 12, 22].map(|c| all(&e, c))
    };
    assert_eq!(placement(&out), placement(&export(&plain, &opts(&plain)).unwrap()));
    // With images left out, no IMAGE is written and the distortion warning does not appear.
    let left_out = export(&d, &DxfOptions { include_images: false, ..opts(&d) }).unwrap();
    assert!(!warned(&left_out), "{:?}", left_out.warnings);
}

#[test]
fn images_and_hatches_are_left_out_independently_and_the_cnc_preset_leaves_out_both() {
    let d = image_and_fill_doc(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
    let run = |o: DxfOptions| export(&d, &DxfOptions { region: d.artboards[0].rect, ..o }).unwrap();
    let both = run(DxfOptions::default());
    assert_eq!(kinds(&both), ["LWPOLYLINE", "HATCH", "IMAGE"]);
    assert_eq!(both.images.len(), 1);
    let no_images = run(DxfOptions { include_images: false, ..DxfOptions::default() });
    assert_eq!((kinds(&no_images), no_images.images.len()), (vec!["LWPOLYLINE".to_string(), "HATCH".into()], 0));
    let no_hatches = run(DxfOptions { include_hatches: false, ..DxfOptions::default() });
    assert_eq!((kinds(&no_hatches), no_hatches.images.len()), (vec!["LWPOLYLINE".to_string(), "IMAGE".into()], 1));
    // CNC / CAM: the cutting path alone, with no image file and both notes.
    let cnc = run(DxfPreset::Cnc.options());
    assert_eq!(kinds(&cnc), ["LWPOLYLINE"]);
    assert!(cnc.images.is_empty());
    assert!(cnc.setting_notes.iter().any(|w| w == IMAGES_OFF) && cnc.setting_notes.iter().any(|w| w == HATCHES_OFF), "{:?}", cnc.setting_notes);
    let custom = DxfPreset::Custom.options();
    assert!(custom.include_images && custom.include_hatches, "Custom keeps both");
}

#[test]
fn layers_become_dxf_layers() {
    let mut d = shapes_doc();
    let second = d.add_layer(Some("Dims: <top>"));
    let hidden = d.add_layer(Some("Notes"));
    let template = d.add_layer(Some("Tracing"));
    for l in [second, hidden, template] {
        let n = path(&mut d, shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Paint::solid(Color::BLACK), Paint::None, 0.0);
        d.insert(Some(l), 0, n).unwrap();
    }
    if let Some(n) = d.node_mut(hidden) {
        n.visible = false;
    }
    if let Some(NodeKind::Layer { template, .. }) = d.node_mut(template).map(|n| &mut n.kind) {
        *template = true;
    }
    let out = export(&d, &opts(&d)).unwrap();
    let layers: Vec<(String, String)> =
        table(&out, "LAYER").iter().map(|o| (get(o, 2).unwrap().to_string(), get(o, 62).unwrap().to_string())).collect();
    let names: Vec<&str> = layers.iter().map(|l| l.0.as_str()).collect();
    assert_eq!(names, ["0", "Layer 1", "Dims_ _top_", "Notes"], "the template layer is left out");
    assert!(layers[3].1.starts_with('-'), "a hidden layer is switched off");
    let on: Vec<String> = entities(&out).iter().map(|e| get(e, 8).unwrap().to_string()).collect();
    assert_eq!(on, ["Layer 1", "Layer 1", "Layer 1", "Layer 1", "Dims_ _top_", "Dims_ _top_", "Notes", "Notes"]);
    // Before 2000: capitals, letters, digits and $-_ only.
    let r12 = export(&d, &DxfOptions { version: DxfVersion::R12, ..opts(&d) }).unwrap();
    let names: Vec<String> = table(&r12, "LAYER").iter().map(|o| get(o, 2).unwrap().to_string()).collect();
    assert_eq!(names, ["0", "LAYER_1", "DIMS___TOP_", "NOTES"]);
}

#[test]
fn dashes_become_linetypes_and_opacity_transparency() {
    let d = doc_with(|d| {
        let mut n = path(d, shapes::line(Point::new(0.0, 50.0), Point::new(100.0, 50.0)), Paint::None, Paint::solid(Color::BLACK), 1.0);
        if let Some(st) = n.appearance.stroke_mut() {
            st.dash = Some(Dash { pattern: vec![6.0, 3.0], offset: 0.0, align_corners: false });
        }
        n.opacity = 0.5;
        vec![n]
    });
    let out = export(&d, &opts(&d)).unwrap();
    let e = &entities(&out)[0];
    let alpha = (0x0200_0000 | 128).to_string();
    assert_eq!((get(e, 6), get(e, 440)), (Some("DASHED1"), Some(alpha.as_str())));
    let lt = table(&out, "LTYPE").into_iter().find(|o| get(o, 2) == Some("DASHED1")).unwrap();
    assert_eq!(all(&lt, 49), [6.0, -3.0]);
    let old = export(&d, &DxfOptions { version: DxfVersion::R2000, ..opts(&d) }).unwrap();
    assert!(get(&entities(&old)[0], 440).is_none());
    assert!(old.warnings.iter().any(|w| w.contains("transparency")));
}

/// Before 2004 DXF has no transparency: objects, groups, layers, fills and strokes at 0% opacity,
/// which draw nothing, are left out without a warning, not written opaque. The layer stays.
#[test]
fn art_at_no_opacity_is_left_out_before_dxf_2004() {
    let line = |d: &mut Document| path(d, shapes::line(Point::new(0.0, 50.0), Point::new(100.0, 50.0)), Paint::None, Paint::solid(Color::BLACK), 1.0);
    let square = |d: &mut Document| {
        path(d, shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)), Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::BLACK), 1.0)
    };
    let alone = doc_with(|d| vec![line(d)]);
    let mut d = doc_with(|d| {
        let mut faded = square(d);
        faded.opacity = 0.0;
        faded.blend = vectorcraft_color::BlendMode::Multiply;
        let inner = square(d);
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(inner)]);
        group.opacity = 0.0;
        let mut clear_items = square(d);
        clear_items.appearance.fill_mut().unwrap().opacity = 0.0;
        clear_items.appearance.stroke_mut().unwrap().opacity = 0.0;
        vec![line(d), faded, group, clear_items]
    });
    let layer = d.add_layer(Some("Clear"));
    let on_layer = square(&mut d);
    d.insert(Some(layer), 0, on_layer).unwrap();
    // The look and the clipping of a layer whose art is left out give no warning.
    let clear = d.node_mut(layer).unwrap();
    clear.opacity = 0.0;
    clear.blend = vectorcraft_color::BlendMode::Multiply;
    if let NodeKind::Layer { clip, .. } = &mut clear.kind {
        *clip = true;
    }
    for version in [DxfVersion::R12, DxfVersion::R13, DxfVersion::R14, DxfVersion::R2000] {
        for group_blocks in [false, true] {
            let run = |d: &Document| export(d, &DxfOptions { version, group_blocks, colors: ColorDepth::Aci256, ..opts(d) }).unwrap();
            let (out, only) = (run(&d), run(&alone));
            assert_eq!(kinds(&out), kinds(&only), "{version:?}, blocks {group_blocks}");
            assert_eq!(out.warnings, only.warnings, "{version:?}, blocks {group_blocks}");
            assert_eq!(table(&out, "LAYER").len(), table(&only, "LAYER").len() + 1, "{version:?}: the clear layer");
        }
    }
}

/// From 2004 images keep their opacity and their layer's, as fills do, 0% included. Before, an image
/// at 0% opacity is left out with its file, and a partly transparent one is written opaque with a
/// warning.
#[test]
fn images_keep_their_opacity_from_dxf_2004() {
    let all_kinds = ["LWPOLYLINE", "HATCH", "IMAGE"];
    for (layer, object, alpha) in [(1.0, 1.0, None), (1.0, 0.5, Some(128)), (0.5, 0.5, Some(64)), (1.0, 0.0, Some(0)), (0.0, 1.0, Some(0))] {
        let mut d = image_and_fill_doc(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
        let ids: Vec<_> = d.layers[0].children().unwrap().iter().map(|n| n.id).collect();
        for id in ids {
            d.node_mut(id).unwrap().opacity = object;
        }
        let id = d.layers[0].id;
        d.node_mut(id).unwrap().opacity = layer;
        let run = |version| export(&d, &DxfOptions { version, colors: ColorDepth::Aci256, ..opts(&d) }).unwrap();
        let written = alpha.map(|a| (0x0200_0000 | a).to_string());
        for version in [DxfVersion::R2004, DxfVersion::R2018] {
            let out = run(version);
            assert_eq!((kinds(&out), out.images.len()), (all_kinds.map(String::from).to_vec(), 1), "{version:?}, {layer} × {object}");
            for e in entities(&out) {
                assert_eq!(get(&e, 440), written.as_deref(), "{version:?}, {layer} × {object}: {e:?}");
            }
            assert!(art_warnings(&out).is_empty(), "{:?}", out.warnings);
        }
        for version in [DxfVersion::R14, DxfVersion::R2000] {
            let old = run(version);
            let shown = alpha != Some(0);
            assert_eq!(old.images.len(), usize::from(shown), "{version:?}, {layer} × {object}");
            assert_eq!(kinds(&old).iter().any(|k| k == "IMAGE"), shown, "{version:?}, {layer} × {object}");
            assert!(shown || entities(&old).is_empty(), "{:?}", kinds(&old));
            assert!(entities(&old).iter().all(|e| get(e, 440).is_none()), "{:?}", entities(&old));
            let warned = art_warnings(&old).iter().any(|w| w.contains("transparency"));
            assert_eq!(warned, shown && alpha.is_some(), "{version:?}, {layer} × {object}: {:?}", old.warnings);
        }
    }
}

/// An image alone gives the transparency warning before 2004, and only when it is written.
#[test]
fn a_transparent_image_warns_before_dxf_2004() {
    let mut d = image_and_fill_doc(Paint::None);
    let id = d.layers[0].children().unwrap()[1].id;
    d.node_mut(id).unwrap().opacity = 0.5;
    let run = |version, include_images| export(&d, &DxfOptions { version, include_images, colors: ColorDepth::Aci256, ..opts(&d) }).unwrap();
    let warned = |o: &DxfOutput| o.warnings.iter().any(|w| w.contains("transparency"));
    let old = run(DxfVersion::R2000, true);
    assert_eq!(kinds(&old), ["IMAGE"]);
    assert!(warned(&old), "{:?}", old.warnings);
    assert!(!warned(&run(DxfVersion::R2000, false)), "left out by Include Placed Images");
    assert!(!warned(&run(DxfVersion::R12, true)), "R12 has no images");
}

/// A gradient is written as one colour, without its stops' opacity: one whose every stop is at 0%
/// opacity is left out, and one with a stop above that is written.
#[test]
fn a_gradient_with_only_clear_stops_is_left_out() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    for last in [0.0, 1.0] {
        let stop = |offset, opacity| GradientStop { opacity, ..GradientStop::new(offset, Color::BLACK) };
        let gradient = Gradient::new(GradientKind::Linear, vec![stop(0.0, 0.0), stop(1.0, last)]);
        let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
        let d = doc_with(|d| vec![path(d, shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)), paint.clone(), paint, 1.0)]);
        let out = export(&d, &opts(&d)).unwrap();
        assert_eq!(entities(&out).is_empty(), last == 0.0, "{:?}", kinds(&out));
        assert_eq!(art_warnings(&out).is_empty(), last == 0.0, "{:?}", out.warnings);
    }
}

/// A blending mode, clipping mask or raster effect is reported only for art that was written. Fills
/// and strokes at 0% opacity are written, with that opacity, only from 2004; a gradient with only
/// clear stops never is.
#[test]
fn the_look_of_art_that_is_left_out_gives_no_warning() {
    use vectorcraft_color::{BlendMode, Gradient, GradientKind, GradientPaint, GradientStop};
    let square = |d: &mut Document, fill, stroke| path(d, shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)), fill, stroke, 1.0);
    // One object, and one in a clipping group, each blended.
    let blended = |d: &mut Document, mut n: Node| {
        n.blend = BlendMode::Multiply;
        let (clip, mut inner) = (square(d, Paint::None, Paint::None), n.clone());
        inner.id = d.alloc_id();
        let mut group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(inner)], clip: true });
        group.blend = BlendMode::Multiply;
        vec![n, group]
    };
    let clear_items = doc_with(|d| {
        let mut n = square(d, Paint::solid(Color::BLACK), Paint::solid(Color::BLACK));
        n.appearance.fill_mut().unwrap().opacity = 0.0;
        n.appearance.stroke_mut().unwrap().opacity = 0.0;
        blended(d, n)
    });
    let clear_gradients = doc_with(|d| {
        let stop = |offset| GradientStop { opacity: 0.0, ..GradientStop::new(offset, Color::BLACK) };
        let gradient = Gradient::new(GradientKind::Linear, vec![stop(0.0), stop(1.0)]);
        let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
        let n = square(d, paint.clone(), paint);
        blended(d, n)
    });
    let clear_blurred_fill = doc_with(|d| {
        let mut n = square(d, Paint::solid(Color::BLACK), Paint::solid(Color::BLACK));
        let fill = n.appearance.fill_mut().unwrap();
        fill.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: Default::default(), visible: true });
        fill.opacity = 0.0;
        vec![n]
    });
    for (version, items_written) in [(DxfVersion::R12, false), (DxfVersion::R2000, false), (DxfVersion::R2004, true)] {
        for group_blocks in [false, true] {
            let run = |d: &Document| export(d, &DxfOptions { version, group_blocks, ..opts(d) }).unwrap();
            for (name, d, written) in [("items", &clear_items, items_written), ("gradients", &clear_gradients, false)] {
                let what = format!("{name}, {version:?}, blocks {group_blocks}");
                let out = run(d);
                assert_eq!(entities(&out).is_empty(), !written, "{what}: {:?}", kinds(&out));
                for loss in ["blending modes", "clipping masks"] {
                    assert_eq!(out.warnings.iter().any(|w| w.contains(loss)), written, "{what}, {loss}: {:?}", out.warnings);
                }
            }
            let out = run(&clear_blurred_fill);
            assert!(!out.warnings.iter().any(|w| w.contains("raster effects")), "{version:?}: {:?}", out.warnings);
        }
    }
}

/// The art of a brush draws under a gradient with only clear stops: it is written, or with Maximize
/// Editability the line that stands for it, and the blur of its stroke is reported. A stroke with no
/// brush, or with one that draws with the stroke's paint, is clear.
#[test]
fn brush_art_under_a_clear_gradient_is_written() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let clear = |offset| GradientStop { opacity: 0.0, ..GradientStop::new(offset, Color::BLACK) };
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![clear(0.0), clear(1.0)]))));
    for (brush, art) in [(Some("Leaves"), true), (Some("3 pt. Round"), false), (None, false)] {
        for filled in [false, true] {
            let d = doc_with(|d| {
                let fill = if filled { Paint::solid(Color::BLACK) } else { Paint::None };
                let mut n = path(d, shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), fill, paint.clone(), 1.0);
                let stroke = n.appearance.stroke_mut().unwrap();
                stroke.brush = brush.map(Into::into);
                stroke.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: Default::default(), visible: true });
                vec![n]
            });
            for (preserve, lines) in [(Preserve::Appearance, false), (Preserve::Editability, true)] {
                let what = format!("{brush:?}, filled {filled}, lines {lines}");
                let out = export(&d, &DxfOptions { preserve, alter_paths: false, ..opts(&d) }).unwrap();
                assert_eq!(entities(&out).is_empty(), !art && !filled, "{what}: {:?}", kinds(&out));
                let warned = |loss: &str| out.warnings.iter().any(|w| w.contains(loss));
                assert_eq!(warned("raster effects"), art, "{what}: {:?}", out.warnings);
                assert_eq!(warned("arrowheads and brushes are left out"), art && lines, "{what}: {:?}", out.warnings);
            }
        }
    }
}

/// The blur of a brushed stroke isn't reported when the path is too short for the brush's first
/// copy, so that the stroke draws nothing.
#[test]
fn the_blur_of_a_brush_that_places_no_copy_gives_no_warning() {
    for (side, art) in [(60.0, true), (1.0, false)] {
        let d = doc_with(|d| {
            let (fill, stroke) = (Paint::solid(Color::BLACK), Paint::solid(Color::BLACK));
            let mut n = path(d, shapes::rectangle(Rect::new(20.0, 20.0, 20.0 + side, 20.0 + side)), fill, stroke, 1.0);
            let stroke = n.appearance.stroke_mut().unwrap();
            stroke.brush = Some("Leaves".into());
            stroke.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: Default::default(), visible: true });
            vec![n]
        });
        let out = export(&d, &opts(&d)).unwrap();
        assert!(!entities(&out).is_empty(), "side {side}: the fill is written");
        assert_eq!(out.warnings.iter().any(|w| w.contains("raster effects")), art, "side {side}: {:?}", out.warnings);
    }
}

/// The shadow of a group can reach the artboard from art on both sides of it, so it is reported
/// though the art is cropped off the drawing. The shadow of objects or fills at 0% opacity isn't,
/// except from 2004 on, when a file holds that art and its opacity.
#[test]
fn the_shadow_of_art_cropped_off_the_drawing_gives_a_warning() {
    for (object, fill) in [(1.0, 1.0), (0.0, 1.0), (1.0, 0.0)] {
        let d = doc_with(|d| {
            let sides = [-35.0, 205.0].map(|x| {
                let mut n = path(d, shapes::rectangle(Rect::new(x, 20.0, x + 30.0, 80.0)), Paint::solid(Color::BLACK), Paint::None, 0.0);
                n.opacity = object;
                n.appearance.fill_mut().unwrap().opacity = fill;
                Arc::new(n)
            });
            let mut group = Node::group(d.alloc_id(), sides.to_vec());
            group.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: Default::default(), visible: true });
            vec![group]
        });
        for (version, holds_clear) in [(DxfVersion::R2000, false), (DxfVersion::R2004, true)] {
            let what = format!("{version:?}, object {object}, fill {fill}");
            let out = export(&d, &DxfOptions { version, crop: true, ..opts(&d) }).unwrap();
            assert!(entities(&out).is_empty(), "{what}: {:?}", kinds(&out));
            let warned = out.warnings.iter().any(|w| w.contains("raster effects"));
            assert_eq!(warned, holds_clear || object * fill > 0.0, "{what}: {:?}", out.warnings);
        }
    }
}

/// Images just off both sides of the region, whose brushed strokes leave them room to reach it though
/// no brush art is painted on an image, are left out as art farther off is: the shadow of their group
/// is reported, unless they are at 0% opacity in a version without transparency.
#[test]
fn the_shadow_of_images_near_the_region_gives_a_warning() {
    for opacity in [0.0, 1.0] {
        let mut d = Document::new(200.0, 100.0);
        let placed = image_and_fill_doc(Paint::None);
        let sides = [-27.0, 207.0].map(|x| {
            let mut im = placed.layers[0].children().unwrap()[1].as_ref().clone();
            if let NodeKind::Image(im) = &mut im.kind {
                im.xf = Affine::translate((x, 40.0)) * Affine::scale(5.0);
            }
            im.id = d.alloc_id();
            im.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
            im.appearance.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
            im.opacity = opacity;
            Arc::new(im)
        });
        d.images = placed.images;
        let mut group = Node::group(d.alloc_id(), sides.to_vec());
        group.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: Default::default(), visible: true });
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, group).unwrap();
        for (version, holds_clear) in [(DxfVersion::R2000, false), (DxfVersion::R2004, true)] {
            let what = format!("{version:?}, opacity {opacity}");
            let out = export(&d, &DxfOptions { version, crop: true, preserve: Preserve::Appearance, ..opts(&d) }).unwrap();
            assert!(entities(&out).is_empty(), "{what}: {:?}", kinds(&out));
            let warned = out.warnings.iter().any(|w| w.contains("raster effects"));
            assert_eq!(warned, holds_clear || opacity > 0.0, "{what}: {:?}", out.warnings);
        }
    }
}

/// The shadow of a group of brushed paths is reported when they are close enough to the artboard for
/// their brush art to be tried, and none of it reaches it: the art of a round nib, and the fill of a
/// path too short for its brush's first copy. A clear fill on such a path draws nothing.
#[test]
fn the_shadow_of_brushed_art_cropped_off_the_drawing_gives_a_warning() {
    for (brush, side, fill, draws) in [("3 pt. Round", 30.0, 0.0, true), ("Leaves", 1.0, 1.0, true), ("Leaves", 1.0, 0.0, false)] {
        let d = doc_with(|d| {
            let sides = [-5.0 - side, 205.0].map(|x| {
                let (black, square) = (Paint::solid(Color::BLACK), shapes::rectangle(Rect::new(x, 40.0, x + side, 40.0 + side)));
                let mut n = path(d, square, black.clone(), black, 1.0);
                n.appearance.fill_mut().unwrap().opacity = fill;
                n.appearance.stroke_mut().unwrap().brush = Some(brush.into());
                Arc::new(n)
            });
            let mut group = Node::group(d.alloc_id(), sides.to_vec());
            group.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: Default::default(), visible: true });
            vec![group]
        });
        let what = format!("{brush}, side {side}, fill {fill}");
        let out = export(&d, &DxfOptions { version: DxfVersion::R2000, crop: true, ..opts(&d) }).unwrap();
        assert!(entities(&out).is_empty(), "{what}: {:?}", kinds(&out));
        assert_eq!(out.warnings.iter().any(|w| w.contains("raster effects")), draws, "{what}: {:?}", out.warnings);
    }
}

/// The steps of a blend with hidden keys draw, so the shadow of such blends cropped off the drawing
/// is reported.
#[test]
fn the_shadow_of_blend_steps_cropped_off_the_drawing_gives_a_warning() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec};
    for opacity in [0.0, 1.0] {
        let d = doc_with(|d| {
            let sides = [-35.0, 205.0].map(|x| {
                let keys = [(); 2].map(|()| {
                    let mut key = path(d, shapes::rectangle(Rect::new(x, 20.0, x + 30.0, 80.0)), Paint::solid(Color::BLACK), Paint::None, 0.0);
                    (key.visible, key.opacity) = (false, opacity);
                    Arc::new(key)
                });
                let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() });
                Arc::new(Node::new(d.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec }))
            });
            let mut group = Node::group(d.alloc_id(), sides.to_vec());
            group.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: Default::default(), visible: true });
            vec![group]
        });
        let out = export(&d, &DxfOptions { version: DxfVersion::R2000, crop: true, ..opts(&d) }).unwrap();
        assert_eq!(out.warnings.iter().any(|w| w.contains("raster effects")), opacity > 0.0, "keys at {opacity}: {:?}", out.warnings);
    }
}

/// A blend step that draws two strokes for one, as its keys' alignments differ, is one line where
/// every stroke is written as a line, inside another live object, in a symbol that one holds and
/// under an effect too.
#[test]
fn a_blend_step_with_stroke_edges_is_one_line() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, Effect, StrokeAlign};
    let lines = |stroke_edges: bool, nested: bool, in_symbol: bool, moved: bool| {
        let d = doc_with(|d| {
            let keys = [(20.0, 4.0, StrokeAlign::Inside), (150.0, 8.0, StrokeAlign::Outside)].map(|(x, width, align)| {
                let square = shapes::rectangle(Rect::new(x, 30.0, x + 30.0, 60.0));
                let mut key = path(d, square, Paint::None, Paint::solid(Color::BLACK), width);
                key.appearance.stroke_mut().unwrap().align = align;
                Arc::new(key)
            });
            let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(3), stroke_edges, ..Default::default() });
            let mut blend = Node::new(d.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec });
            if moved {
                blend.appearance.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"moveV": 10}), visible: true });
            }
            if in_symbol {
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Steps".into(), art: Arc::new(blend) });
                blend = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Steps".into(), xf: Affine::IDENTITY });
            }
            if !nested {
                return vec![blend];
            }
            vec![Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![Arc::new(blend)] })]
        });
        kinds(&export(&d, &DxfOptions { preserve: Preserve::Editability, ..opts(&d) }).unwrap())
    };
    for (nested, in_symbol, moved) in
        [(false, false, false), (true, false, false), (false, true, false), (true, true, false), (false, false, true), (true, true, true)]
    {
        let what = format!("nested {nested}, in a symbol {in_symbol}, moved {moved}");
        let off = lines(false, nested, in_symbol, moved);
        assert_eq!(off.len(), 5, "two keys and three steps, {what}: {off:?}");
        assert_eq!(lines(true, nested, in_symbol, moved), off, "{what}");
    }
}

/// A text entity takes the color of its stroke when its fill is a gradient with only clear stops.
#[test]
fn type_with_a_clear_gradient_fill_takes_its_strokes_color() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let clear = |offset| GradientStop { opacity: 0.0, ..GradientStop::new(offset, Color::BLACK) };
    let fill = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![clear(0.0), clear(1.0)]))));
    let written = |stroke: Paint, width: f64| {
        let mut d = text_doc("Plan A", 20.0);
        let id = d.layers[0].children().unwrap()[0].id;
        if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
            for run in &mut t.runs {
                (run.style.fill, run.style.stroke, run.style.stroke_width) = (fill.clone(), stroke.clone(), width);
            }
        }
        entities(&export(&d, &DxfOptions { preserve: Preserve::Editability, ..opts(&d) }).unwrap())
    };
    let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    let e = written(blue.clone(), 1.0);
    assert_eq!(e.len(), 1, "{e:?}");
    assert_eq!((kind(&e[0]), get(&e[0], 420)), ("TEXT", Some("255")), "blue");
    assert!(written(blue, 0.0).is_empty(), "a stroke without a weight paints nothing");
    assert!(written(Paint::None, 1.0).is_empty(), "nothing paints");
}

/// A brushed stroke without a paint writes no brush art, on a path and on type. With a paint the art
/// is written.
#[test]
fn a_brushed_stroke_without_a_paint_writes_no_brush_art() {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Scatter, store};
    let (magenta, blue) = (Paint::solid(Color::rgb8(255, 0, 255)), Paint::solid(Color::rgb8(0, 0, 255)));
    let art = Node::path(vectorcraft_doc::NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 4.0)), Appearance::basic(magenta, Paint::None, 0.0));
    let brushes = [
        ("Scatter", BrushKind::Scatter(Scatter { art: art.clone(), ..Default::default() })),
        ("Art", BrushKind::Art(ArtBrush { art, colorization: vectorcraft_brush::Colorization::None, ..Default::default() })),
    ];
    for (brush, kind) in brushes {
        for object in ["path", "type"] {
            for painted in [false, true] {
                let stroke = if painted { Paint::solid(Color::BLACK) } else { Paint::None };
                let mut d = if object == "path" {
                    doc_with(|d| vec![path(d, shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), blue.clone(), stroke, 2.0)])
                } else {
                    let mut d = text_doc("H", 40.0);
                    let id = d.layers[0].children().unwrap()[0].id;
                    d.node_mut(id).unwrap().appearance = Appearance::basic(blue.clone(), stroke, 2.0).into();
                    d
                };
                let id = d.layers[0].children().unwrap()[0].id;
                d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().brush = Some(brush.into());
                store(&mut d, &[Brush { name: brush.into(), kind: kind.clone() }]);
                // The color's group code and its values for magenta and blue: an index, or 24 bits.
                for (version, colors, code, magenta, blue) in
                    [(DxfVersion::R2000, ColorDepth::Aci8, 62, "6", "5"), (DxfVersion::R2018, ColorDepth::True, 420, "16711935", "255")]
                {
                    let out = entities(&export(&d, &DxfOptions { version, colors, ..opts(&d) }).unwrap());
                    let name = format!("{brush} brush, {object}, painted: {painted}, {version:?}");
                    assert!(out.iter().any(|e| get(e, code) == Some(blue)), "{name}: {out:?}");
                    assert_eq!(out.iter().any(|e| get(e, code) == Some(magenta)), painted, "{name}: {out:?}");
                }
            }
        }
    }
}

#[test]
fn alter_paths_writes_strokes_as_filled_outlines() {
    let fill = ["LWPOLYLINE", "HATCH"];
    let rect_stroke = ["LWPOLYLINE", "LWPOLYLINE", "HATCH"];
    // Strokes a lineweight draws stay lines: the rectangle, the circle and an open arc.
    let mut d = shapes_doc();
    let c = Point::new(150.0, 95.0);
    let k = 20.0 * shapes::KAPPA;
    let mut arc = craft_geom::BezPath::new();
    arc.move_to(Point::new(c.x + 20.0, c.y));
    arc.curve_to(Point::new(c.x + 20.0, c.y - k), Point::new(c.x + k, c.y - 20.0), Point::new(c.x, c.y - 20.0));
    let arc = path(&mut d, PathData::from_bezpath(&arc), Paint::None, Paint::solid(Color::BLACK), 1.0);
    let layer = d.layers[0].id;
    d.insert(Some(layer), usize::MAX, arc).unwrap();
    let out = export(&d, &DxfOptions { alter_paths: true, ..opts(&d) }).unwrap();
    assert_eq!(kinds(&out), [&fill[..], &["LWPOLYLINE", "CIRCLE", "ARC"]].concat());
    assert!(art_warnings(&out).is_empty(), "{:?}", out.warnings);
    // R12 polylines carry any width, so its strokes stay lines too.
    let r12 = export(&d, &DxfOptions { alter_paths: true, version: DxfVersion::R12, ..opts(&d) }).unwrap();
    assert!(!kinds(&r12).iter().any(|k| k == "HATCH"));
    assert!(entities(&r12).iter().any(|e| kind(e) == "POLYLINE" && get(e, 40) == Some("2")));
    // R13 and R14 have no lineweights: every stroke becomes its outline, then its hatch.
    let d = shapes_doc();
    let out = export(&d, &DxfOptions { alter_paths: true, version: DxfVersion::R14, ..opts(&d) }).unwrap();
    assert_eq!(kinds(&out), [&fill[..], &rect_stroke, &["CIRCLE", "CIRCLE", "HATCH"]].concat());
    // The rectangle's stroke: an outer and an inner boundary.
    assert_eq!(get(&entities(&out)[4], 91), Some("2"));
    // A stroke wider than the widest lineweight (2.11 mm) is outlined at its true width.
    let wide = doc_with(|d| vec![path(d, shapes::rectangle(Rect::new(10.0, 10.0, 110.0, 60.0)), Paint::None, Paint::solid(Color::BLACK), 8.0)]);
    let out = export(&wide, &DxfOptions { alter_paths: true, ..opts(&wide) }).unwrap();
    assert_eq!(kinds(&out), rect_stroke);
    assert!(art_warnings(&out).is_empty(), "{:?}", out.warnings);
    let lines = export(&wide, &opts(&wide)).unwrap();
    assert_eq!(kinds(&lines), ["LWPOLYLINE"]);
    assert!(lines.warnings.iter().any(|w| w.contains("2.11 mm")));
    // To the hundredth of a millimetre: 6 pt (2.117 mm) is outlined, 5.98 pt (2.110 mm) is a line.
    for (width, expected) in [(6.0, &rect_stroke[..]), (5.98, &["LWPOLYLINE"][..])] {
        let d = doc_with(|d| vec![path(d, shapes::rectangle(Rect::new(10.0, 10.0, 110.0, 60.0)), Paint::None, Paint::solid(Color::BLACK), width)]);
        assert_eq!(kinds(&export(&d, &DxfOptions { alter_paths: true, ..opts(&d) }).unwrap()), expected, "{width} pt");
    }
    // Preserve Appearance outlines only the strokes a line can't draw.
    let mut d = shapes_doc();
    let rect = d.layers[0].children().and_then(|c| c.first()).map(|n| n.id).unwrap();
    if let Some(st) = d.node_mut(rect).and_then(|n| n.appearance.stroke_mut()) {
        st.align = vectorcraft_doc::StrokeAlign::Outside;
    }
    assert_eq!(kinds(&export(&d, &opts(&d)).unwrap()), [&fill[..], &rect_stroke, &["CIRCLE"]].concat());
    let editable = export(&d, &DxfOptions { preserve: Preserve::Editability, ..opts(&d) }).unwrap();
    assert_eq!(kinds(&editable), ["LWPOLYLINE", "HATCH", "LWPOLYLINE", "CIRCLE"]);
    assert!(editable.warnings.iter().any(|w| w.contains("stroke alignment")));
    // With Maximize Editability, Alter Paths outlines that stroke and keeps the circle a line.
    let altered = export(&d, &DxfOptions { preserve: Preserve::Editability, alter_paths: true, ..opts(&d) }).unwrap();
    assert_eq!(kinds(&altered), [&fill[..], &rect_stroke, &["CIRCLE"]].concat());
    assert!(art_warnings(&altered).is_empty(), "{:?}", altered.warnings);
}

#[test]
fn dashes_that_start_part_way_into_their_pattern_are_outlined() {
    let dashed = |offset: f64| {
        doc_with(|d| {
            let mut n = path(d, shapes::rectangle(Rect::new(10.0, 10.0, 110.0, 60.0)), Paint::None, Paint::solid(Color::BLACK), 1.0);
            if let Some(st) = n.appearance.stroke_mut() {
                st.dash = Some(Dash { pattern: vec![6.0, 3.0, 2.0], offset, align_corners: false });
            }
            vec![n]
        })
    };
    // A linetype starts at the start of its pattern: an offset of a whole period (the odd
    // pattern twice) keeps the line, any other offset needs the dashes' outlines and a hatch.
    for (offset, outlined) in [(0.0, false), (22.0, false), (4.0, true), (11.0, true)] {
        let d = dashed(offset);
        let k = kinds(&export(&d, &opts(&d)).unwrap());
        if outlined {
            assert!(k.len() > 2 && k.last().is_some_and(|k| k == "HATCH"), "offset {offset}: {k:?}");
        } else {
            assert_eq!(k, ["LWPOLYLINE"], "offset {offset}");
        }
        let altered = kinds(&export(&d, &DxfOptions { alter_paths: true, ..opts(&d) }).unwrap());
        assert_eq!(altered, k, "offset {offset}, Alter Paths");
    }
    // Maximize Editability keeps the line and its linetype.
    let d = dashed(4.0);
    let editable = export(&d, &DxfOptions { preserve: Preserve::Editability, ..opts(&d) }).unwrap();
    assert_eq!(kinds(&editable), ["LWPOLYLINE"]);
    assert_eq!(get(&entities(&editable)[0], 6), Some("DASHED1"));
}

#[test]
fn dashed_polylines_continue_their_pattern_around_corners() {
    let rect = |dash: Option<Dash>| {
        doc_with(|d| {
            let mut n = path(d, shapes::rectangle(Rect::new(10.0, 10.0, 110.0, 60.0)), Paint::None, Paint::solid(Color::BLACK), 1.0);
            if let Some(st) = n.appearance.stroke_mut() {
                st.dash = dash.clone();
            }
            vec![n]
        })
    };
    let flags = |out: &DxfOutput| entities(out).first().and_then(|e| get(e, 70).map(str::to_string));
    // Group 70 bit 128 makes the linetype run on through the vertices instead of restarting
    // at each one; a solid polyline keeps only its closed bit.
    let dashed = rect(Some(Dash { pattern: vec![6.0, 3.0], offset: 0.0, align_corners: false }));
    for o in [opts(&dashed), DxfOptions { alter_paths: true, ..opts(&dashed) }, DxfOptions { preserve: Preserve::Editability, ..opts(&dashed) }] {
        assert_eq!(flags(&export(&dashed, &o).unwrap()).as_deref(), Some("129"));
    }
    let r12 = export(&dashed, &DxfOptions { version: DxfVersion::R12, ..opts(&dashed) }).unwrap();
    assert_eq!((kinds(&r12).first().map(String::as_str), flags(&r12).as_deref()), (Some("POLYLINE"), Some("129")));
    let solid = rect(None);
    assert_eq!(flags(&export(&solid, &opts(&solid)).unwrap()).as_deref(), Some("1"));
}

fn text_doc(text: &str, size: f64) -> Document {
    doc_with(|d| {
        let style = CharStyle { size, fill: Paint::solid(Color::rgb(0.0, 0.5, 0.0)), ..CharStyle::default() };
        let t = TextObject::point(Point::new(10.0, 50.0), text, style);
        vec![Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))]
    })
}

/// How high a capital of type of style `st` is drawn: the height of the outline of its `H`.
pub(crate) fn capital_height(st: &CharStyle) -> f64 {
    let n = Node::new(vectorcraft_doc::NodeId(1), NodeKind::Text(Box::new(TextObject::point(Point::ZERO, "H", st.clone()))));
    vectorcraft_effects::outline_text(&n).and_then(|o| o.geometric_bounds()).expect("the outline of an H").height()
}

#[test]
fn type_is_text_or_outlines() {
    let d = text_doc("Plan A", 20.0);
    let editable = export(&d, &DxfOptions { preserve: Preserve::Editability, ..opts(&d) }).unwrap();
    let e = entities(&editable);
    assert_eq!(e.len(), 1);
    assert_eq!((kind(&e[0]), get(&e[0], 1)), ("TEXT", Some("Plan A")));
    let capitals = capital_height(&CharStyle { size: 20.0, ..CharStyle::default() });
    assert!((all(&e[0], 40)[0] - capitals).abs() < 0.01 * 20.0, "the height of the capitals of 20 pt type, {capitals}: {:?}", all(&e[0], 40));
    assert_eq!((all(&e[0], 10)[0], all(&e[0], 20)[0]), (10.0, 50.0), "the baseline start, y up");
    let family = CharStyle::default().font_family;
    let style = table(&editable, "STYLE").into_iter().find(|o| get(o, 3) == Some(&*format!("{family}.ttf"))).unwrap();
    assert_eq!(get(&e[0], 7), get(&style, 2));
    // Outline Text, and Preserve Appearance: the glyphs as filled outlines.
    for o in [DxfOptions { preserve: Preserve::Editability, outline_text: true, ..opts(&d) }, opts(&d)] {
        let k = kinds(&export(&d, &o).unwrap());
        assert!(k.iter().any(|k| k == "HATCH"), "{k:?}");
        assert!(k.iter().all(|k| matches!(k.as_str(), "HATCH" | "LWPOLYLINE" | "SPLINE")), "{k:?}");
        assert_eq!(k.first().map(String::as_str), Some("SPLINE"), "a glyph's outline before its hatch");
    }
}

/// Type that a reader would reorder is outlined with one warning when a Standard composer sets it
/// in typed order and the export options ask for text entities. Each run (`|` starts one here) of each
/// line is an entity of its own, which a reader orders without the characters around it: a
/// left-to-right override holds letters in typed order on its own line alone. Outlines requested by the
/// options need no warning.
#[test]
fn type_in_typed_order_is_outlined() {
    use Composer::{EveryLine, StandardEveryLine};
    use vectorcraft_doc::{Composer, ParaStyle, TextRun};
    let hebrew = "(\u{5D0}\u{5D1}) 1";
    for (text, composers, reordered) in [
        (hebrew, [StandardEveryLine, EveryLine], true),
        (hebrew, [EveryLine, StandardEveryLine], false),
        ("(ab) 1", [StandardEveryLine, EveryLine], false),
        ("ab\n\u{5D0}", [EveryLine, StandardEveryLine], true),
        ("ab\n\u{5D0}", [StandardEveryLine, EveryLine], false),
        ("\u{661}\u{662}", [StandardEveryLine, EveryLine], false),
        ("\u{661}\u{662} / \u{663}\u{664}", [StandardEveryLine, EveryLine], true),
        ("\u{661}\u{662} / |\u{663}\u{664}", [StandardEveryLine, EveryLine], false),
        ("\u{202D}ab\u{2028}\u{5D0}\u{5D1}\u{202C}", [StandardEveryLine, EveryLine], true),
        // An app can take the direction of the entity from its first letter.
        ("\u{202D}\u{5D0}\u{5D1}\u{202C} 1", [StandardEveryLine, EveryLine], true),
        // The entity is written without the control character, which ends a paragraph for a reader.
        ("\u{661}\u{1E} / \u{662}", [StandardEveryLine, EveryLine], true),
    ] {
        let d = doc_with(|d| {
            let mut typed = |y: f64| {
                let style = |size: f64| CharStyle { size, fill: Paint::solid(Color::BLACK), ..CharStyle::default() };
                let mut t = TextObject::point(Point::new(10.0, y), "", style(20.0));
                t.runs = [20.0, 22.0].into_iter().zip(text.split('|')).map(|(size, run)| TextRun::new(run, style(size))).collect();
                let paragraphs = composers.into_iter().take(t.paragraph_count());
                t.set_paragraph_styles(paragraphs.map(|composer| ParaStyle { composer, ..ParaStyle::default() }).collect());
                Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))
            };
            vec![typed(30.0), typed(70.0)]
        });
        let editable = DxfOptions { preserve: Preserve::Editability, ..opts(&d) };
        for (o, keeps) in [(editable.clone(), true), (DxfOptions { outline_text: true, ..editable }, false), (opts(&d), false)] {
            let out = export(&d, &o).unwrap();
            let k = kinds(&out);
            let has = |kind: &str| k.iter().any(|k| k == kind);
            let warned = art_warnings(&out).iter().filter(|w| **w == crate::scene::TYPED_ORDER).count();
            let case = format!("{text:?}, {composers:?}, kept as text: {keeps}: {k:?}");
            assert_eq!((has("TEXT"), has("HATCH")), (keeps && !reordered, !keeps || reordered), "{case}");
            assert_eq!(warned, usize::from(keeps && reordered), "{case}");
        }
    }
    let d = doc_with(|d| {
        let style = CharStyle { size: 20.0, fill: Paint::solid(Color::BLACK), ..CharStyle::default() };
        let mut t = TextObject::point(Point::ZERO, hebrew, style);
        t.para.composer = StandardEveryLine;
        t.para.direction = Some(vectorcraft_doc::ParaDirection::RightToLeft);
        let mut path = craft_geom::BezPath::new();
        path.move_to((10.0, 50.0));
        path.line_to((190.0, 50.0));
        t.kind = vectorcraft_doc::TextKind::OnPath { path: PathData::from_bezpath(&path), start: 0.0, end: None };
        vec![Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))]
    });
    let out = export(&d, &DxfOptions { preserve: Preserve::Editability, outline_text: false, ..opts(&d) }).unwrap();
    let k = kinds(&out);
    assert!(!k.iter().any(|k| k == "TEXT"), "{k:?}");
    assert!(k.iter().any(|k| k == "HATCH"), "{k:?}");
    assert!(!art_warnings(&out).contains(&crate::scene::TYPED_ORDER));
}

/// 100 pt type of an `H` whose crossbar ends inside its stems, crossed by a bar that runs against it,
/// with `fill` and a 1 pt stroke.
fn crossed_type_doc(fill: Paint) -> Document {
    let stroke = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let style = CharStyle { size: 100.0, fill, stroke, stroke_width: 1.0, ..CharStyle::default() };
    doc_with(|d| {
        let t = vectorcraft_text::test_fonts::crossed_type(Point::new(10.0, 80.0), false, style).unwrap();
        vec![Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))]
    })
}

/// The hatch of stroked type fills the spot that two contours of a letter cover under a letter that
/// runs against it, and is open where one contour does.
#[test]
fn the_hatch_of_stroked_type_follows_the_contours_of_its_font() {
    let d = crossed_type_doc(Paint::solid(Color::BLACK));
    let e = entities(&export(&d, &opts(&d)).unwrap());
    // The fill's hatch comes before anything the stroke writes.
    let hatch = e.iter().find(|o| kind(o) == "HATCH").unwrap();
    // The first point is the hatch's elevation.
    let mut points = all(hatch, 10).into_iter().zip(all(hatch, 20)).skip(1).map(|(x, y)| Point::new(x, y));
    let mut area = craft_geom::BezPath::new();
    for count in all(hatch, 93) {
        area.move_to(points.next().unwrap());
        points.by_ref().take(count as usize - 1).for_each(|p| area.line_to(p));
        area.close_path();
    }
    assert_eq!(points.next(), None);
    let shown = |x: f64| area.winding(Point::new(x, 55.0)) % 2 != 0;
    // The end of the crossbar in the left stem, and the crossbar beside the stem.
    assert_eq!((shown(29.0), shown(35.0)), (true, false));
}

/// R12 writes the fill of stroked type as the lines around the area that the hatch of later versions
/// fills.
#[test]
fn r12_draws_the_fill_of_stroked_type_around_its_area() {
    let filled = crossed_type_doc(Paint::solid(Color::BLACK));
    // The fill is written before the stroke.
    let e = entities(&export(&filled, &opts(&filled)).unwrap());
    let fill = e.iter().position(|o| kind(o) == "HATCH").unwrap();
    let later: Vec<_> = (0..fill).map(|i| vertices(&e, i)).collect();
    let e = entities(&export(&filled, &DxfOptions { version: DxfVersion::R12, ..opts(&filled) }).unwrap());
    let starts: Vec<usize> = (0..e.len()).filter(|i| kind(&e[*i]) == "POLYLINE").collect();
    let r12: Vec<_> = starts.iter().take(later.len()).map(|i| vertices(&e, *i)).collect();
    assert!(later.len() > 1, "the bar cuts the letter: {later:?}");
    assert_eq!(r12, later);
}

/// Type written as outlines has the art of its inline graphics.
#[test]
fn outlined_type_has_its_inline_graphics() {
    let hatches = |graphic: bool| {
        let mut d = doc_with(|d| {
            let style = CharStyle { size: 20.0, fill: Paint::solid(Color::BLACK), ..CharStyle::default() };
            let mut t = TextObject::point(Point::new(10.0, 50.0), "Plan", style.clone());
            if graphic {
                t.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("mark"), style));
            }
            vec![Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))]
        });
        let art = path(&mut d, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "mark".into(), art: Arc::new(art) });
        kinds(&export(&d, &opts(&d)).unwrap()).iter().filter(|k| *k == "HATCH").count()
    };
    assert_eq!(hatches(true), hatches(false) + 1);
}

/// A list paragraph's bullet is a TEXT entity of its own where it is drawn, and the paragraph's
/// text starts after it, at the left indent.
#[test]
fn a_bullet_is_text_of_its_own_before_its_paragraph() {
    let mut d = text_doc("Item", 20.0);
    let id = d.layers[0].children().unwrap()[0].id;
    if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
        t.para.list = Some(vectorcraft_doc::text::ParaList::bulleted(vectorcraft_doc::text::Bullet::Dot));
        t.para.left_indent = 18.0;
        t.para.first_line_indent = -18.0;
    }
    let out = export(&d, &DxfOptions { version: DxfVersion::R2018, preserve: Preserve::Editability, ..opts(&d) }).unwrap();
    let e = entities(&out);
    assert_eq!(kinds(&out), ["TEXT", "TEXT"]);
    assert_eq!((get(&e[0], 1), get(&e[1], 1)), (Some("\u{2022}"), Some("Item")));
    assert_eq!((all(&e[0], 10)[0], all(&e[1], 10)[0]), (10.0, 28.0), "the bullet at the anchor, the text 18 pt on");
    // In a right-to-left paragraph the bullet is drawn after the text, at the right, and its tab
    // lies between the two.
    let mut d = text_doc("שלום", 20.0);
    let id = d.layers[0].children().unwrap()[0].id;
    let mut bullet_x = f64::NAN;
    if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
        t.para.list = Some(vectorcraft_doc::text::ParaList::bulleted(vectorcraft_doc::text::Bullet::Dot));
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        let m = &lay.markers[0];
        let bullet = m.glyphs.clone().find(|&i| i != m.tab).unwrap();
        assert!(lay.glyphs[m.tab].origin.x < lay.glyphs[bullet].origin.x, "the tab before the bullet");
        bullet_x = 10.0 + lay.glyphs[bullet].origin.x;
    }
    let out = export(&d, &DxfOptions { version: DxfVersion::R2018, preserve: Preserve::Editability, ..opts(&d) }).unwrap();
    let e = entities(&out);
    assert_eq!(kinds(&out), ["TEXT", "TEXT"]);
    assert_eq!((get(&e[0], 1), get(&e[1], 1)), (Some("שלום"), Some("\u{2022}")));
    assert!((all(&e[1], 10)[0] - bullet_x).abs() < 1e-6, "the bullet where it is drawn: {} and {bullet_x}", all(&e[1], 10)[0]);
}

/// A numbered list paragraph's number and period are a TEXT entity of their own where they are
/// drawn, in the order they are drawn: in a right-to-left paragraph the period comes first, at the
/// number's left, with the marker aligned left or right.
#[test]
fn a_number_is_text_of_its_own_before_its_paragraph() {
    use vectorcraft_doc::text::{ListAlign, NumberStyle, ParaList};
    let numbered_aligned = |text: &str, count: u32, align: ListAlign| {
        let mut d = text_doc(text, 20.0);
        let id = d.layers[0].children().unwrap()[0].id;
        if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
            t.para.list = Some(ParaList::numbered(NumberStyle::Arabic).aligned(align));
            t.para.left_indent = 30.0;
            t.para.first_line_indent = -30.0;
            t.list_count = count;
        }
        let out = export(&d, &DxfOptions { version: DxfVersion::R2018, preserve: Preserve::Editability, ..opts(&d) }).unwrap();
        entities(&out).iter().map(|e| (get(e, 1).map(str::to_string), all(e, 10)[0])).collect::<Vec<_>>()
    };
    let numbered = |text: &str, count: u32| numbered_aligned(text, count, ListAlign::Left);
    assert_eq!(numbered("Item", 11), [(Some("12.".to_string()), 10.0), (Some("Item".to_string()), 40.0)]);
    let rtl = numbered("שלום", 11);
    assert_eq!(rtl.iter().map(|(s, _)| s.clone().unwrap_or_default()).collect::<Vec<_>>(), ["שלום", ".12"]);
    assert!(rtl[1].1 > rtl[0].1, "the number right of the text: {rtl:?}");
    // Aligned right, the number keeps its order and moves right, against the text.
    let right = numbered_aligned("Item", 11, ListAlign::Right);
    assert_eq!((right[0].0.as_deref(), right[1].clone()), (Some("12."), (Some("Item".to_string()), 40.0)));
    assert!(right[0].1 > 10.0 && right[0].1 < 40.0, "{right:?}");
    let rtl = numbered_aligned("שלום", 11, ListAlign::Right);
    assert_eq!(rtl.iter().map(|(s, _)| s.clone().unwrap_or_default()).collect::<Vec<_>>(), ["שלום", ".12"]);
    // A mixed paragraph: the period follows the paragraph's direction, not the script of the
    // words it holds, with either alignment.
    let marker = |text: &str, align: ListAlign| {
        let out = numbered_aligned(text, 11, align);
        out.into_iter().filter_map(|(s, _)| s).find(|s| s.contains("12")).unwrap_or_default()
    };
    for align in [ListAlign::Left, ListAlign::Right] {
        assert_eq!(marker("Item שלום", align), "12.", "{align:?}");
        assert_eq!(marker("שלום Item", align), ".12", "{align:?}");
    }
}

/// Area type that Shrink Text to Fit scales down is written at the height it draws at.
#[test]
fn shrunk_area_type_is_text_at_the_size_it_draws_at() {
    let mut d = text_doc("Plan A, plan B and plan C", 20.0);
    let id = d.layers[0].children().unwrap()[0].id;
    let mut fit = 1.0;
    if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
        t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 120.0, 30.0)) };
        t.area.fit = vectorcraft_doc::AreaFit::ShrinkText { min_percent: 10.0 };
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        assert!(!lay.overflow && lay.fit_scale < 0.9, "the text is shrunk to fit: {}", lay.fit_scale);
        fit = lay.fit_scale;
    }
    let out = export(&d, &DxfOptions { preserve: Preserve::Editability, ..opts(&d) }).unwrap();
    let e = entities(&out);
    assert!(!e.is_empty() && e.iter().all(|e| kind(e) == "TEXT"), "{:?}", kinds(&out));
    let capitals = 20.0 * fit * cap_height(&CharStyle::default());
    for e in &e {
        assert!((all(e, 40)[0] - capitals).abs() < 1e-6, "the cap height of {} pt type, {capitals}: {:?}", 20.0 * fit, all(e, 40));
    }
}

#[test]
fn text_outside_ascii_is_escaped_before_2007() {
    let d = text_doc("Größe", 12.0);
    let text = |v| {
        let out = export(&d, &DxfOptions { version: v, preserve: Preserve::Editability, ..opts(&d) }).unwrap();
        get(&entities(&out)[0], 1).unwrap().to_string()
    };
    assert_eq!(text(DxfVersion::R2004), "Gr\\U+00F6\\U+00DFe");
    assert_eq!(text(DxfVersion::R2018), "Größe");
}

/// Type whose font size measures the cap height is written at the em size it is drawn at: 14 pt
/// measuring a 0.7 em cap height is 20 pt type, whose TEXT height is 14.
#[test]
fn a_font_height_reference_is_written_as_the_size_drawn() {
    use vectorcraft_text::test_fonts::{HEIGHT_FAMILY, height_font};
    vectorcraft_text::FontDb::global().add_font(height_font(true).unwrap());
    let mut d = text_doc("Plan A", 14.0);
    let id = d.layers[0].children().and_then(|c| c.first()).map(|n| n.id).unwrap();
    if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
        t.runs[0].style.font_family = HEIGHT_FAMILY.into();
        t.runs[0].style.font_height_reference = vectorcraft_doc::FontHeightReference::CapHeight;
    }
    let editable = export(&d, &DxfOptions { preserve: Preserve::Editability, ..opts(&d) }).unwrap();
    let e = entities(&editable);
    assert!((all(&e[0], 40)[0] - 14.0).abs() < 1e-6, "{:?}", all(&e[0], 40));
}

/// A family that no computer has, for type whose font is missing.
pub(crate) const MISSING_FAMILY: &str = "Missingcapstest Sans";

/// A font that gives no cap height, or one that a font size can't measure (2.5 em), is written
/// with capitals 0.7 of its size high. So is a font that is missing: the font that stands in for
/// it, whose capitals are not 0.7 of its size high, is not measured.
#[test]
fn type_without_a_cap_height_to_measure_is_text_seven_tenths_of_its_size_high() {
    use vectorcraft_text::test_fonts::{HEIGHT_OUTSIDE_FAMILY, HEIGHTLESS_FAMILY, height_font, height_outside_font};
    vectorcraft_text::FontDb::global().add_font(height_font(false).unwrap());
    vectorcraft_text::FontDb::global().add_font(height_outside_font().unwrap());
    let stand_in = capital_height(&CharStyle { size: 20.0, font_family: MISSING_FAMILY.into(), ..CharStyle::default() });
    assert!((stand_in - 14.0).abs() > 0.1, "the stand-in's capitals at 20 pt: {stand_in}");
    for family in [HEIGHTLESS_FAMILY, HEIGHT_OUTSIDE_FAMILY, MISSING_FAMILY] {
        let mut d = text_doc("Plan A", 20.0);
        let id = d.layers[0].children().and_then(|c| c.first()).map(|n| n.id).unwrap();
        if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
            t.runs[0].style.font_family = family.into();
        }
        let editable = export(&d, &DxfOptions { preserve: Preserve::Editability, ..opts(&d) }).unwrap();
        let e = entities(&editable);
        assert!((all(&e[0], 40)[0] - 14.0).abs() < 1e-6, "{family}: {:?}", all(&e[0], 40));
    }
}

/// `text` at 20 pt in the font `bytes` of family `family` and style `style`, which the document
/// carries and nothing installs.
fn carried_font_doc(text: &str, family: &str, style: &str, bytes: Vec<u8>) -> Document {
    use vectorcraft_doc::{FILE_FONT_MIME, FileFont, FileFonts};
    let mut d = doc_with(|d| {
        let st = CharStyle { size: 20.0, font_family: family.into(), font_style: style.into(), ..CharStyle::default() };
        let mut t = TextObject::point(Point::new(10.0, 50.0), text, st);
        t.file_fonts = Some(Box::new(FileFonts::new(vec![FileFont { family: family.into(), style: style.into(), key: "carried".into() }], text)));
        vec![Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))]
    });
    d.images.insert("carried".into(), ImageBlob::new(FILE_FONT_MIME, bytes));
    assert!(vectorcraft_text::FontDb::global().bind_document_file_fonts(&mut d).is_empty());
    d
}

/// Type in a font the document carries is as high as that font's capitals, not as those of the
/// installed font its name would find: a carried font without a cap height, named as another style
/// of an installed family, is written 0.7 of its size high; one with a cap height, at that height.
#[test]
fn type_in_a_carried_font_is_text_as_high_as_its_own_capitals() {
    use vectorcraft_doc::FontHeightReference::CapHeight;
    use vectorcraft_text::{FileFontInfo, FileGlyph, FontDb, build_file_font};
    let height = |d: &Document| {
        let editable = export(d, &DxfOptions { preserve: Preserve::Editability, ..opts(d) }).unwrap();
        let e = entities(&editable);
        assert_eq!(kind(&e[0]), "TEXT");
        all(&e[0], 40)[0]
    };
    let default = CharStyle::default();
    let stand_in = 20.0 * cap_height(&default);
    assert!((stand_in - 14.0).abs() > 0.1, "the installed family's capitals at 20 pt: {stand_in}");

    let info = FileFontInfo { family: default.font_family.clone(), style: "Carried Poster".into(), ..Default::default() };
    let glyph = FileGlyph { ch: 'H', outline: Rect::new(0.0, 0.0, 500.0, 700.0).to_path(0.1), advance: 600.0 };
    let heightless = carried_font_doc("H", &info.family, &info.style, build_file_font(&info, &[glyph]).unwrap());
    assert!((height(&heightless) - 14.0).abs() < 1e-6, "no cap height: {}, the installed family's {stand_in}", height(&heightless));

    let bytes = include_bytes!("../../../assets/fonts/Inter-Regular.ttf").to_vec();
    let capped = carried_font_doc("Plan A", "Carried Capstest Sans", "Regular", bytes);
    let blob = &capped.images["carried"];
    let own = 20.0 * FontDb::global().keep_file_font(blob).and_then(|f| f.font_height(CapHeight, false)).unwrap();
    assert!((own - 14.0).abs() > 0.1 && (own - stand_in).abs() > 0.1, "a cap height of its own: {own}");
    assert!((height(&capped) - own).abs() < 1e-6, "{} for capitals {own} high", height(&capped));
}

#[test]
fn images_link_png_or_jpeg_files() {
    let png = craft_image_codecs::encode(
        &craft_image_codecs::Image::from_raw(
            4,
            2,
            craft_image_codecs::ChannelLayout::Rgba,
            craft_image_codecs::SampleType::U8,
            [255u8, 0, 0, 128].repeat(8),
        )
        .unwrap(),
        craft_image_codecs::Format::Png,
        &craft_image_codecs::EncodeOptions::default(),
    )
    .unwrap();
    let mut d = doc_with(|d| {
        let im = ImageObject {
            key: "raster-1".into(),
            width: 4,
            height: 2,
            xf: Affine::translate((10.0, 20.0)) * Affine::scale(5.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        vec![Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)))]
    });
    d.images.insert("raster-1".into(), ImageBlob { mime: "image/png".into(), bytes: Arc::new(png), proxy: None, file_font: Default::default() });
    let out = export(&d, &opts(&d)).unwrap();
    let e = entities(&out);
    assert_eq!(kind(&e[0]), "IMAGE");
    // The bottom-left corner (10, 30) is (10, 70) y up; a pixel is 5 units.
    assert_eq!((all(&e[0], 10)[0], all(&e[0], 20)[0]), (10.0, 70.0));
    assert_eq!((all(&e[0], 11)[0], all(&e[0], 22)[0], all(&e[0], 13)[0], all(&e[0], 23)[0]), (5.0, 5.0, 4.0, 2.0));
    assert_eq!(out.images.len(), 1);
    assert!(out.images[0].name.ends_with(".png") && out.images[0].bytes.starts_with(b"\x89PNG"));
    let p = pairs(&out.bytes);
    let objects = section(&p, "OBJECTS");
    let def = objects.iter().find(|o| kind(o) == "IMAGEDEF").unwrap();
    assert_eq!(get(def, 1), Some(out.images[0].name.as_str()));
    assert_eq!(get(&e[0], 340), get(def, 5), "the image points at its definition");
    assert!(objects.iter().any(|o| kind(o) == "IMAGEDEF_REACTOR"));
    assert!(section(&p, "CLASSES").iter().any(|o| get(o, 1) == Some("IMAGE")));
    let jpeg = export(&d, &DxfOptions { raster: RasterFormat::Jpeg, ..opts(&d) }).unwrap();
    assert!(jpeg.images[0].name.ends_with(".jpg") && jpeg.images[0].bytes.starts_with(&[0xFF, 0xD8]));
    let r12 = export(&d, &DxfOptions { version: DxfVersion::R12, ..opts(&d) }).unwrap();
    assert!(entities(&r12).is_empty() && r12.images.is_empty());
    assert!(r12.warnings.iter().any(|w| w.contains("no images")));
}

/// An image in an embedded RGB profile is written with the colors it shows, in sRGB.
#[test]
fn an_image_with_a_profile_is_written_in_srgb() {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image};
    use vectorcraft_color::cms;
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap().to_vec();
    let numbers = [200u8, 40, 90, 255].repeat(4);
    let img = Image::from_u8(2, 2, ChannelLayout::Rgba, numbers.clone()).unwrap().with_icc(Some(icc));
    let shown = vectorcraft_doc::source_icc::shown_rgba8(&img);
    assert_ne!(shown, numbers);
    let png = craft_image_codecs::encode(&img, Format::Png, &EncodeOptions::default()).unwrap();
    let mut d = doc_with(|d| {
        let (link, placement) = (None, Default::default());
        let im = ImageObject { key: "raster-1".into(), width: 2, height: 2, xf: Affine::scale(5.0), link, placement, pixels: None };
        vec![Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)))]
    });
    let original = ImageBlob::new("image/png", png);
    let original_name = format!("{}.png", original.content_key());
    d.images.insert("raster-1".into(), original);
    let out = export(&d, &opts(&d)).unwrap();
    assert_eq!(out.images.len(), 1);
    assert_ne!(out.images[0].name, original_name, "an SVG can link the original PNG beside this drawing");
    let written = craft_image_codecs::decode(&out.images[0].bytes).unwrap();
    assert_eq!((written.to_rgba8(), written.icc), (shown, None));
}

#[test]
fn images_without_pixels_are_left_out_with_one_note() {
    // One image has no data in the document, and the other image's data is empty.
    let mut d = doc_with(|d| {
        ["raster-1", "raster-2"]
            .into_iter()
            .map(|key| {
                let im = ImageObject {
                    key: key.into(),
                    width: 4,
                    height: 2,
                    xf: Affine::IDENTITY,
                    link: None,
                    placement: Default::default(),
                    pixels: None,
                };
                Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)))
            })
            .collect()
    });
    d.images.insert("raster-2".into(), ImageBlob { mime: "image/png".into(), bytes: Arc::new(vec![]), proxy: None, file_font: Default::default() });
    let out = export(&d, &opts(&d)).unwrap();
    assert!(entities(&out).is_empty() && out.images.is_empty());
    assert_eq!(art_warnings(&out), ["an image has no pixels and was left out"]);
}

#[test]
fn crop_leaves_out_art_outside_the_region() {
    let d = shapes_doc();
    // Only the ellipse (120..180) reaches into 115..200.
    let o = DxfOptions { region: Rect::new(115.0, 0.0, 200.0, 100.0), crop: true, ..opts(&d) };
    assert_eq!(kinds(&export(&d, &o).unwrap()), ["CIRCLE"]);
    assert_eq!(kinds(&export(&d, &DxfOptions { crop: false, ..o }).unwrap()).len(), 4);
}

#[test]
fn crop_keeps_an_instance_whose_art_reaches_the_region() {
    // The symbol's red rectangle, (100, 50) to (140, 90), drawn from (-50, -50): on the artboard,
    // while the 20 × 20 square around the origin, moved to (-60, -60) to (-40, -40), is off it.
    let mut d = doc_with(|d| vec![Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Far".into(), xf: Affine::translate((-50.0, -50.0)) })]);
    let art = path(&mut d, shapes::rectangle(Rect::new(100.0, 50.0, 140.0, 90.0)), Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Far".into(), art: Arc::new(art) });
    let o = DxfOptions { crop: true, ..opts(&d) };
    // The red fill: its outline and its hatch.
    assert_eq!(kinds(&export(&d, &o).unwrap()), ["LWPOLYLINE", "HATCH"]);
}

/// Type left of the region whose character stroke's miter spike reaches onto it is written as
/// outlines, alone and in a group and a symbol. As a clipping path, its stroke is written without
/// the art it clips. Without the stroke, and as a text entity, which has no stroke, the type is
/// left out.
#[test]
fn crop_keeps_type_whose_miter_spike_reaches_the_region() {
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let mitered_cases = ["type", "group", "symbol", "clip group"].map(|what| (what, true));
    for (what, mitered) in mitered_cases.into_iter().chain(["type", "group", "symbol"].map(|what| (what, false))) {
        let stroke = if mitered { red.clone() } else { Paint::None };
        let style = CharStyle { fill: red.clone(), stroke, stroke_width: 8.0, stroke_miter_limit: 10.0, ..CharStyle::default() };
        // The wedge's tip is at x = -15 and the spike's point at about x = 13.
        let t = vectorcraft_text::test_fonts::wedge_type(Point::new(-85.0, 60.0), style).unwrap();
        let mut d = Document::new(200.0, 100.0);
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        let n = match what {
            "group" => Node::group(d.alloc_id(), vec![Arc::new(text)]),
            "clip group" => {
                let green = Paint::solid(Color::rgb(0.0, 1.0, 0.0));
                let member = path(&mut d, shapes::rectangle(Rect::new(-80.0, 0.0, 150.0, 100.0)), green, Paint::None, 0.0);
                Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(text), Arc::new(member)], clip: true })
            }
            "symbol" => {
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Wedge".into(), art: Arc::new(text) });
                Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Wedge".into(), xf: Affine::IDENTITY })
            }
            _ => text,
        };
        let layer = d.layers[0].id;
        d.insert(Some(layer), usize::MAX, n).unwrap();
        // Alter Paths writes the 8 pt stroke, too wide for a lineweight, as its outline.
        let outlined = DxfOptions { crop: true, alter_paths: true, ..opts(&d) };
        let out = export(&d, &outlined).unwrap();
        let right = entities(&out).iter().flat_map(|e| all(e, 10)).reduce(f64::max);
        assert_eq!(right.is_some_and(|x| x > 10.0), mitered, "{what}: {right:?}");
        assert_eq!(right.is_some(), mitered, "{what}: {right:?}");

        if what == "clip group" {
            assert!(right.is_some_and(|x| x < 20.0), "{right:?}");
            assert!(entities(&out).iter().filter_map(|e| get(e, 420)).all(|c| c.trim() == "16711680"));
            assert!(!out.warnings.iter().any(|w| w.contains("clipping masks")), "{:?}", out.warnings);
            continue;
        }

        let editable = DxfOptions { preserve: Preserve::Editability, ..opts(&d) };
        assert_eq!(kinds(&export(&d, &editable).unwrap()), ["TEXT"], "{what}");
        let cropped = kinds(&export(&d, &DxfOptions { crop: true, ..editable }).unwrap());
        assert!(cropped.is_empty(), "{what}: {cropped:?}");
    }
}

/// Area type whose frame is right of the region, and whose negative left indent sets its characters
/// on it, is written as a text entity and as outlines.
#[test]
fn crop_keeps_area_type_whose_glyphs_hang_past_its_frame_onto_the_region() {
    let mut d = text_doc("Plan A", 20.0);
    let id = d.layers[0].children().and_then(|c| c.first()).map(|n| n.id).unwrap();
    for (indent, written) in [(-60.0, true), (0.0, false)] {
        if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
            t.xf = Affine::IDENTITY;
            t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(210.0, 10.0, 300.0, 60.0)) };
            t.para.left_indent = indent;
            t.cached_bounds = None;
        }
        for preserve in [Preserve::Editability, Preserve::Appearance] {
            let out = export(&d, &DxfOptions { preserve, crop: true, ..opts(&d) }).unwrap();
            assert_eq!(!entities(&out).is_empty(), written, "{preserve:?}, indent {indent}");
        }
    }
}

/// Area type whose frame is right of the region and whose glyphs reach onto it clips a rectangle. The
/// note about clipping masks is given when the rectangle is written, and not when it is off the
/// region and left out.
#[test]
fn a_clip_group_whose_clipped_art_is_off_the_region_gives_no_clipping_note() {
    for (left, written) in [(150.0, true), (220.0, false)] {
        let mut d = text_doc("Plan A", 20.0);
        let id = d.layers[0].children().unwrap()[0].id;
        let mut text = d.remove(id).unwrap();
        if let NodeKind::Text(t) = &mut Arc::make_mut(&mut text).kind {
            t.xf = Affine::IDENTITY;
            t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(210.0, 10.0, 300.0, 60.0)) };
            t.para.left_indent = -60.0;
            t.cached_bounds = None;
        }
        let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let member = path(&mut d, shapes::rectangle(Rect::new(left, 10.0, 290.0, 60.0)), red, Paint::None, 0.0);
        let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![text, Arc::new(member)], clip: true });
        d.insert(Some(d.layers[0].id), 0, group).unwrap();
        let out = export(&d, &DxfOptions { crop: true, ..opts(&d) }).unwrap();
        let red_entities = entities(&out).iter().filter(|e| get(e, 420).is_some_and(|c| c.trim() == "16711680")).count();
        assert!(!entities(&out).is_empty(), "the glyphs' fill, from {left}");
        assert_eq!(red_entities > 0, written, "from {left}: {:?}", kinds(&out));
        assert_eq!(out.warnings.iter().any(|w| w.contains("clipping masks")), written, "from {left}: {:?}", out.warnings);
    }
}

/// Make layer `id` of `d` clip by its first member.
fn clip_layer(d: &mut Document, id: vectorcraft_doc::NodeId) {
    let Some(NodeKind::Layer { clip, .. }) = d.node_mut(id).map(|n| &mut n.kind) else { panic!("a layer") };
    *clip = true;
}

/// A layer's clipping path clips a rectangle that crosses the region, in a sublayer of a locked
/// sublayer. Cropped, the rectangle is written, with the notes about the clipping mask and the
/// layer's blending mode, when the clipping path is on the region. When the path is left of the
/// region, neither the rectangle nor a note is written, and the drawing has the same DXF layers.
/// Without the crop the rectangle is written either way.
#[test]
fn crop_leaves_out_what_a_layer_clips_off_the_region() {
    let layers = |out: &DxfOutput| -> Vec<(String, String)> {
        table(out, "LAYER").iter().map(|o| (get(o, 2).unwrap().to_string(), get(o, 70).unwrap().trim().to_string())).collect()
    };
    for (left, on) in [(10.0, true), (-60.0, false)] {
        let mut d = Document::new(200.0, 100.0);
        let layer = d.layers[0].id;
        let clip = path(&mut d, shapes::rectangle(Rect::new(left, 40.0, left + 50.0, 60.0)), Paint::None, Paint::None, 0.0);
        let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let member = path(&mut d, shapes::rectangle(Rect::new(-60.0, 40.0, 60.0, 60.0)), red, Paint::None, 0.0);
        let sublayer = |d: &mut Document, name: &str, parent| {
            let n = Node::layer(d.alloc_id(), name, vectorcraft_doc::LayerColor::Preset(0));
            d.insert(Some(parent), usize::MAX, n).unwrap()
        };
        d.insert(Some(layer), 0, clip).unwrap();
        let cuts = sublayer(&mut d, "Cuts", layer);
        let lines = sublayer(&mut d, "Lines", cuts);
        d.insert(Some(lines), 0, member).unwrap();
        d.node_mut(cuts).unwrap().locked = true;
        d.node_mut(layer).unwrap().blend = vectorcraft_color::BlendMode::Multiply;
        clip_layer(&mut d, layer);

        let whole = export(&d, &DxfOptions { crop: false, ..opts(&d) }).unwrap();
        assert_eq!(kinds(&whole), ["LWPOLYLINE", "HATCH"], "clip from {left}, not cropped");
        let out = export(&d, &DxfOptions { crop: true, ..opts(&d) }).unwrap();
        assert_eq!(!entities(&out).is_empty(), on, "clip from {left}: {:?}", kinds(&out));
        for note in ["clipping masks", "blending modes"] {
            assert_eq!(out.warnings.iter().any(|w| w.contains(note)), on, "clip from {left}, {note}: {:?}", out.warnings);
        }
        let expected = [("0", "0"), ("Layer 1", "0"), ("Cuts", "4"), ("Lines", "4")].map(|(name, flags)| (name.to_string(), flags.to_string()));
        assert_eq!(layers(&out), expected, "clip from {left}");
    }
}

/// A clipping layer holds groups with a layer in each: one that crosses the region, one that is
/// hidden, one off the region, and a clip group that clips by a layer. The drawing has the same DXF
/// layers, without that of the hidden group, of the group off the region or of the clipping path,
/// whether the clipping layer's path is on the region or left of it, where no art is written.
#[test]
fn layers_in_groups_that_a_layer_clips_off_the_region_are_kept() {
    for (left, on) in [(10.0, true), (-60.0, false)] {
        let mut d = Document::new(200.0, 100.0);
        let square = |d: &mut Document, x: f64| {
            let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
            Arc::new(path(d, shapes::rectangle(Rect::new(x, 40.0, x + 100.0, 60.0)), red, Paint::None, 0.0))
        };
        let layer = |d: &mut Document, name: &str, x: f64| {
            let mut n = Node::layer(d.alloc_id(), name, vectorcraft_doc::LayerColor::Preset(0));
            n.children_mut().unwrap().push(square(d, x));
            Arc::new(n)
        };
        let clip = path(&mut d, shapes::rectangle(Rect::new(left, 40.0, left + 50.0, 60.0)), Paint::None, Paint::None, 0.0);
        let cuts = layer(&mut d, "Cuts", -50.0);
        let crossing = Node::group(d.alloc_id(), vec![cuts]);
        let unseen = layer(&mut d, "Unseen", -50.0);
        let mut hidden = Node::group(d.alloc_id(), vec![unseen]);
        hidden.visible = false;
        let far = layer(&mut d, "Far", 400.0);
        let outside = Node::group(d.alloc_id(), vec![far]);
        let (mask, inner) = (layer(&mut d, "Mask", -50.0), layer(&mut d, "Inner", -50.0));
        let clipped = Node::new(d.alloc_id(), NodeKind::Group { children: vec![mask, inner], clip: true });
        let top = d.layers[0].id;
        for n in [clip, crossing, hidden, outside, clipped] {
            d.insert(Some(top), usize::MAX, n).unwrap();
        }
        clip_layer(&mut d, top);

        let out = export(&d, &DxfOptions { crop: true, ..opts(&d) }).unwrap();
        let names: Vec<String> = table(&out, "LAYER").iter().map(|o| get(o, 2).unwrap().to_string()).collect();
        assert_eq!(names, ["0", "Layer 1", "Cuts", "Inner"], "clip from {left}");
        assert_eq!(!entities(&out).is_empty(), on, "clip from {left}: {:?}", kinds(&out));
    }
}

/// A clipping path with a 10 pt blue stroke clips a red rectangle that crosses the region, in a
/// layer and in a group. When the path ends 3 pt left of the region, so that only its stroke reaches
/// it, a cropped drawing holds the stroke, without the rectangle and the note about clipping masks.
/// It holds all of them when the path reaches the region, and so does a drawing that is not cropped.
#[test]
fn crop_leaves_out_what_a_path_clips_when_only_its_stroke_reaches_the_region() {
    let (red, blue) = (Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
    for (right, reaches) in [(-3.0, false), (10.0, true)] {
        for layer in [true, false] {
            let mut d = doc_with(|d| {
                let clip = path(d, shapes::rectangle(Rect::new(-60.0, 40.0, right, 60.0)), Paint::None, blue.clone(), 10.0);
                let member = path(d, shapes::rectangle(Rect::new(-60.0, 40.0, 60.0, 60.0)), red.clone(), Paint::None, 0.0);
                if layer {
                    vec![clip, member]
                } else {
                    vec![Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member)], clip: true })]
                }
            });
            if layer {
                let id = d.layers[0].id;
                clip_layer(&mut d, id);
            }
            for (crop, group_blocks) in [(true, false), (true, true), (false, false)] {
                let out = export(&d, &DxfOptions { crop, group_blocks, ..opts(&d) }).unwrap();
                let case = format!("path to {right}, layer={layer}, crop={crop}, blocks={group_blocks}");
                let written = reaches || !crop;
                assert_eq!(out.warnings.iter().any(|w| w.contains("clipping masks")), written, "{case}: {:?}", out.warnings);
                // A group written as a block has its entities there.
                if layer || !group_blocks {
                    let colors: Vec<String> = entities(&out).iter().filter_map(|e| get(e, 420).map(|c| c.trim().to_string())).collect();
                    assert!(colors.iter().any(|c| c == "255"), "{case}: {colors:?}");
                    assert_eq!(colors.iter().any(|c| c == "16711680"), written, "{case}: {colors:?}");
                }
            }
        }
    }
}

/// A clip group whose clipping path is a group of two rectangles, clipping by their overlap, holds a
/// rectangle on the region. When the two do not overlap they clip to nothing, and the rectangle is
/// left out without the note about clipping masks, whether the drawing is cropped or not.
#[test]
fn what_a_path_without_an_outline_clips_is_left_out() {
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    for (second, overlap) in [(20.0, true), (50.0, false)] {
        let d = doc_with(|d| {
            let parts =
                [10.0, second].map(|x| Arc::new(path(d, shapes::rectangle(Rect::new(x, 40.0, x + 20.0, 60.0)), Paint::None, Paint::None, 0.0)));
            let mut clip = Node::group(d.alloc_id(), parts.to_vec());
            clip.extras_mut().clip_intersect = true;
            let member = path(d, shapes::rectangle(Rect::new(0.0, 40.0, 100.0, 60.0)), red.clone(), Paint::None, 0.0);
            vec![Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member)], clip: true })]
        });
        for crop in [true, false] {
            let out = export(&d, &DxfOptions { crop, ..opts(&d) }).unwrap();
            assert_eq!(!entities(&out).is_empty(), overlap, "second from {second}, crop={crop}: {:?}", kinds(&out));
            let noted = out.warnings.iter().any(|w| w.contains("clipping masks"));
            assert_eq!(noted, overlap, "second from {second}, crop={crop}: {:?}", out.warnings);
        }
    }
}

/// The strokes of two rectangles that clip by their overlap are written when they overlap. Apart they clip
/// to nothing, and their strokes are left out, whether the drawing is cropped or not.
#[test]
fn strokes_of_clipping_pieces_apart_are_left_out() {
    let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    for (second, overlap) in [(20.0, true), (50.0, false)] {
        let d = doc_with(|d| {
            let parts =
                [10.0, second].map(|x| Arc::new(path(d, shapes::rectangle(Rect::new(x, 40.0, x + 20.0, 60.0)), Paint::None, blue.clone(), 2.0)));
            let mut clip = Node::group(d.alloc_id(), parts.to_vec());
            clip.extras_mut().clip_pieces = true;
            clip.extras_mut().clip_intersect = true;
            vec![Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip)], clip: true })]
        });
        for crop in [true, false] {
            let out = export(&d, &DxfOptions { crop, ..opts(&d) }).unwrap();
            assert_eq!(!entities(&out).is_empty(), overlap, "second from {second}, crop={crop}: {:?}", kinds(&out));
        }
    }
}

/// An open clipping path of three points on the region clips a rectangle. With the points on one
/// line the path encloses no area, and the rectangle is left out without the note about clipping
/// masks, whether the drawing is cropped or not. With a bend it is written.
#[test]
fn what_a_straight_clipping_path_clips_is_left_out() {
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    for (middle, bent) in [(50.0, false), (80.0, true)] {
        let d = doc_with(|d| {
            let mut line = craft_geom::BezPath::new();
            line.move_to((10.0, 40.0));
            line.line_to((50.0, middle));
            line.line_to((90.0, 60.0));
            let clip = path(d, PathData::from_bezpath(&line), Paint::None, Paint::None, 0.0);
            let member = path(d, shapes::rectangle(Rect::new(0.0, 40.0, 100.0, 60.0)), red.clone(), Paint::None, 0.0);
            vec![Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member)], clip: true })]
        });
        for crop in [true, false] {
            let out = export(&d, &DxfOptions { crop, ..opts(&d) }).unwrap();
            assert_eq!(!entities(&out).is_empty(), bent, "middle at {middle}, crop={crop}: {:?}", kinds(&out));
            let noted = out.warnings.iter().any(|w| w.contains("clipping masks"));
            assert_eq!(noted, bent, "middle at {middle}, crop={crop}: {:?}", out.warnings);
        }
    }
}

/// A clipping path of two alike rectangles on the region clips a rectangle. By the even-odd rule the
/// two cancel one another, and the rectangle is left out without the note about clipping masks,
/// whether the drawing is cropped or not. By the nonzero rule it is written.
#[test]
fn what_contours_that_cancel_one_another_clip_is_left_out() {
    use craft_geom::FillRule::{EvenOdd, NonZero};
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    for (fill_rule, written) in [(NonZero, true), (EvenOdd, false)] {
        let d = doc_with(|d| {
            let rectangle = shapes::rectangle(Rect::new(10.0, 40.0, 90.0, 60.0)).subpaths;
            let mut clip = path(d, PathData::new([rectangle.clone(), rectangle].concat()), Paint::None, Paint::None, 0.0);
            let NodeKind::Path { rule, .. } = &mut clip.kind else { panic!("a path") };
            *rule = fill_rule;
            let member = path(d, shapes::rectangle(Rect::new(0.0, 40.0, 100.0, 60.0)), red.clone(), Paint::None, 0.0);
            vec![Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member)], clip: true })]
        });
        for crop in [true, false] {
            let out = export(&d, &DxfOptions { crop, ..opts(&d) }).unwrap();
            assert_eq!(!entities(&out).is_empty(), written, "{fill_rule:?}, crop={crop}: {:?}", kinds(&out));
            let noted = out.warnings.iter().any(|w| w.contains("clipping masks"));
            assert_eq!(noted, written, "{fill_rule:?}, crop={crop}: {:?}", out.warnings);
        }
    }
}

/// A green path on the region, with a fill and a stroke, clips a red rectangle. The path is written
/// either way, and the note about clipping masks is given only when the rectangle is written too.
#[test]
fn a_painted_clip_on_the_region_gives_the_clipping_note_only_with_clipped_art() {
    for (left, written) in [(30.0, true), (220.0, false)] {
        let d = doc_with(|d| {
            let green = || Paint::solid(Color::rgb(0.0, 1.0, 0.0));
            let clip = path(d, shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)), green(), green(), 2.0);
            let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
            let member = path(d, shapes::rectangle(Rect::new(left, 10.0, left + 60.0, 60.0)), red, Paint::None, 0.0);
            vec![Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member)], clip: true })]
        });
        for group_blocks in [false, true] {
            let out = export(&d, &DxfOptions { crop: true, group_blocks, ..opts(&d) }).unwrap();
            let what = format!("from {left}, blocks {group_blocks}");
            assert!(!entities(&out).is_empty(), "{what}: the clipping path's paint");
            assert_eq!(out.warnings.iter().any(|w| w.contains("clipping masks")), written, "{what}: {:?}", out.warnings);
        }
    }
}

/// Area type whose glyphs are outside the region is written when its brush art reaches the region,
/// both alone and as a symbol's art.
#[test]
fn crop_keeps_area_type_whose_brush_art_reaches_the_region() {
    let mut d = text_doc("Plan A", 20.0);
    let mut lib = vectorcraft_brush::library(&d);
    let Some(vectorcraft_brush::BrushKind::Calligraphic(c)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
        panic!("the 3 pt. Round brush")
    };
    c.size = 40.0;
    vectorcraft_brush::store(&mut d, &lib);
    let id = d.layers[0].children().unwrap()[0].id;
    let n = d.node_mut(id).unwrap();
    if let NodeKind::Text(t) = &mut n.kind {
        t.xf = Affine::IDENTITY;
        t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(260.0, 10.0, 350.0, 60.0)) };
        t.para.left_indent = -50.0;
        t.cached_bounds = None;
    }
    n.appearance = Appearance::basic(Paint::None, Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 1.0).into();
    for brushed in [true, false] {
        d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().brush = brushed.then(|| "3 pt. Round".into());
        for what in ["type", "symbol"] {
            let mut d = d.clone();
            if what == "symbol" {
                let art = d.remove(id).unwrap();
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Type".into(), art });
                let n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Type".into(), xf: Affine::IDENTITY });
                d.insert(Some(d.layers[0].id), 0, n).unwrap();
            }
            let out = export(&d, &DxfOptions { preserve: Preserve::Appearance, crop: true, ..opts(&d) }).unwrap();
            assert_eq!(!entities(&out).is_empty(), brushed, "{what}, brushed={brushed}");
        }
    }
}

/// Area type right of the region with an inline graphic wider than the region: where a left indent
/// sets only the graphic on the region, no text entity is written, since text entities leave it out,
/// also with characters on both sides of the region. Characters on the region are written, and
/// outlined type is, as it has the graphic's art, also type that is outlined to keep its typed order.
#[test]
fn crop_leaves_out_text_entities_whose_inline_graphic_alone_reaches_the_region() {
    use vectorcraft_doc::{InlineArt, TextRun};
    let mut d = text_doc("Plan A", 20.0);
    let art = path(&mut d, shapes::rectangle(Rect::new(0.0, 0.0, 260.0, 20.0)), Paint::solid(Color::BLACK), Paint::None, 0.0);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(art) });
    let mark = InlineArt { bounds: d.symbol_art_bounds("Mark"), ..InlineArt::new("Mark") };
    let id = d.layers[0].children().and_then(|c| c.first()).map(|n| n.id).unwrap();
    // Where the line starts, and whether characters stand before the graphic as well as after it.
    for (start, before, written) in [(100.0, false, false), (-100.0, false, true), (-80.0, true, false)] {
        let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { panic!("the type") };
        t.xf = Affine::IDENTITY;
        t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(210.0, 10.0, 500.0, 60.0)) };
        t.para.left_indent = start - 210.0;
        t.cached_bounds = None;
        let words = t.runs.iter().find(|r| r.inline.is_none()).cloned().unwrap();
        t.runs = vec![TextRun::inline(mark.clone(), words.style.clone()), words.clone()];
        if before {
            t.runs.insert(0, words);
        }
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        let graphic = layout.inlines[0].bounds;
        assert!(graphic.x0 < 200.0 && graphic.x1 > 0.0, "the graphic is on the region: {graphic:?}");
        assert_eq!(layout.glyph_inks().any(|g| g.x0 < 200.0 && g.x1 > 0.0), written, "the characters, from {start}");
        assert_eq!(layout.glyph_inks().any(|g| g.x1 <= 0.0), before, "characters left of the region, from {start}");
        // The box saved with the type holds the graphic too.
        for cached in [None, Some(layout.bounds)] {
            if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
                t.cached_bounds = cached;
            }
            for (preserve, written) in [(Preserve::Editability, written), (Preserve::Appearance, true)] {
                let out = export(&d, &DxfOptions { preserve, crop: true, ..opts(&d) }).unwrap();
                assert_eq!(!entities(&out).is_empty(), written, "{preserve:?}, from {start}, {cached:?}");
            }
        }
        let mut typed = d.clone();
        if let Some(NodeKind::Text(t)) = typed.node_mut(id).map(|n| &mut n.kind) {
            (t.para.composer, t.para.direction) = (vectorcraft_doc::Composer::StandardEveryLine, Some(vectorcraft_doc::ParaDirection::LeftToRight));
            t.runs.iter_mut().filter(|r| r.inline.is_none()).for_each(|r| r.text = "\u{5D0}".into());
            t.cached_bounds = None;
        }
        let out = export(&typed, &DxfOptions { preserve: Preserve::Editability, crop: true, ..opts(&typed) }).unwrap();
        assert!(!entities(&out).is_empty(), "in typed order, from {start}");
    }
}

/// Area type whose glyphs are outside the region and whose character stroke reaches it is written when it
/// is outlined to keep its typed order, also where the box saved with it is off the region. A text entity
/// has no stroke, so type that stays text is left out.
#[test]
fn crop_keeps_type_in_typed_order_whose_stroke_reaches_the_region() {
    use vectorcraft_doc::Composer::{EveryLine, StandardEveryLine};
    let mut d = text_doc("\u{5D0}", 20.0);
    let id = d.layers[0].children().unwrap()[0].id;
    for (composer, written) in [(StandardEveryLine, true), (EveryLine, false)] {
        for saved in [false, true] {
            let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { panic!("the type") };
            t.xf = Affine::IDENTITY;
            t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(260.0, 10.0, 350.0, 60.0)) };
            (t.para.composer, t.para.direction, t.para.left_indent) = (composer, Some(vectorcraft_doc::ParaDirection::LeftToRight), -50.0);
            (t.runs[0].style.stroke, t.runs[0].style.stroke_width) = (Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 40.0);
            t.cached_bounds = None;
            let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
            assert!(layout.bounds.x0 > 200.0 && layout.bounds.x0 < 220.0, "right of the region: {:?}", layout.bounds);
            t.cached_bounds = saved.then_some(layout.bounds);
            let out = export(&d, &DxfOptions { preserve: Preserve::Editability, crop: true, ..opts(&d) }).unwrap();
            assert_eq!(!entities(&out).is_empty(), written, "{composer:?}, saved box: {saved}");
        }
    }
}

/// A path left of the region whose 20 pt round nib paints 10 pt either side of its 1 pt red stroke,
/// onto the region, is written as that brush art: alone, in a group, as a compound path and as a
/// symbol's art. So is a path 40 pt left of the region whose nib is 100 pt wide, alone and as a
/// symbol's art. Its blue fill, which is off the region, is left out. So is the whole path without
/// its brush, where the nib stops short of the region, and with Maximize Editability, which writes no
/// brush art. As the clipping path of a clip group or layer it is written the same way, without the
/// art it clips, which shows inside it alone, off the region. An image with that stroke, which paints
/// no brush art on it, is left out. An object left out gives no note about its blending mode.
#[test]
fn crop_keeps_a_path_whose_brush_art_reaches_the_region() {
    let cases = [
        ("path", -7.0, true, true),
        ("group", -7.0, true, true),
        ("compound path", -7.0, true, true),
        ("symbol", -7.0, true, true),
        ("clip group", -7.0, true, true),
        ("clip layer", -7.0, true, true),
        ("wide path", -40.0, true, true),
        ("wide symbol", -40.0, true, true),
        ("unbrushed path", -7.0, false, false),
        ("short path", -15.0, true, false),
        ("short group", -15.0, true, false),
        ("short symbol", -15.0, true, false),
        ("short instance", -15.0, true, false),
        ("short clip group", -15.0, true, false),
        ("short clip layer", -15.0, true, false),
        ("image", -7.0, true, false),
        ("distorted image", -7.0, true, false),
    ];
    for (what, right, brushed, written) in cases {
        let mut d = Document::new(200.0, 100.0);
        let mut lib = vectorcraft_brush::library(&d);
        let Some(vectorcraft_brush::BrushKind::Calligraphic(c)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
            panic!("the 3 pt. Round brush")
        };
        c.size = if what.starts_with("wide") { 100.0 } else { 20.0 };
        vectorcraft_brush::store(&mut d, &lib);
        let (red, blue) = (Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
        let mut n = path(&mut d, shapes::rectangle(Rect::new(right - 20.0, 40.0, right, 60.0)), blue, red, 1.0);
        n.blend = vectorcraft_color::BlendMode::Multiply;
        if brushed {
            n.appearance.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
        }
        let n = match what {
            "group" | "short group" => {
                let blend = n.blend;
                let mut g = Node::group(d.alloc_id(), vec![Arc::new(n)]);
                g.blend = blend;
                g
            }
            "compound path" => {
                let (blend, appearance) = (n.blend, n.appearance.clone());
                let rule = craft_geom::FillRule::NonZero;
                let mut c = Node::new(d.alloc_id(), NodeKind::Compound { children: vec![Arc::new(n)], rule });
                (c.blend, c.appearance) = (blend, appearance);
                c
            }
            "symbol" | "wide symbol" | "short symbol" => {
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nib".into(), art: Arc::new(n) });
                Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Nib".into(), xf: Affine::IDENTITY })
            }
            // The instance blends, and its art does not.
            "short instance" => {
                let blend = std::mem::take(&mut n.blend);
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nib".into(), art: Arc::new(n) });
                let mut i = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Nib".into(), xf: Affine::IDENTITY });
                i.blend = blend;
                i
            }
            // The path clips a green rectangle that crosses the region.
            "clip group" | "short clip group" | "clip layer" | "short clip layer" => {
                let green = Paint::solid(Color::rgb(0.0, 1.0, 0.0));
                let member = path(&mut d, shapes::rectangle(Rect::new(right - 20.0, 40.0, 150.0, 60.0)), green, Paint::None, 0.0);
                if what.ends_with("layer") {
                    // The layer clips by the path, and the rectangle goes above it.
                    let layer = d.layers[0].id;
                    d.insert(Some(layer), 0, n).unwrap();
                    clip_layer(&mut d, layer);
                    member
                } else {
                    Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(n), Arc::new(member)], clip: true })
                }
            }
            // An image with the path's fill and stroke, which paint nothing on it.
            "image" | "distorted image" => {
                let placed = image_and_fill_doc(Paint::None);
                let mut im = placed.layers[0].children().unwrap()[1].as_ref().clone();
                d.images = placed.images;
                if let NodeKind::Image(im) = &mut im.kind {
                    im.xf = Affine::translate((right - 20.0, 40.0)) * Affine::scale(5.0);
                }
                if what == "distorted image" {
                    let q = [(right - 18.0, 40.0), (right - 2.0, 40.0), (right, 50.0), (right - 20.0, 50.0)].map(|(x, y)| Point::new(x, y));
                    im.set_image_corners(q).unwrap();
                }
                (im.id, im.blend, im.appearance) = (d.alloc_id(), n.blend, n.appearance.clone());
                im
            }
            _ => n,
        };
        let layer = d.layers[0].id;
        d.insert(Some(layer), usize::MAX, n).unwrap();
        if what.ends_with("image") {
            assert_eq!(kinds(&export(&d, &opts(&d)).unwrap()), ["IMAGE"], "{what}, not cropped");
        }

        let out = export(&d, &DxfOptions { crop: true, ..opts(&d) }).unwrap();
        let colors: std::collections::BTreeSet<String> = entities(&out).iter().filter_map(|e| get(e, 420).map(|c| c.trim().to_string())).collect();
        assert_eq!(colors.iter().map(String::as_str).collect::<Vec<_>>(), if written { vec!["16711680"] } else { vec![] }, "{what}");
        assert_eq!(!entities(&out).is_empty(), written, "{what}");
        assert_eq!(out.warnings.iter().any(|w| w.contains("blending modes")), written, "{what}: {:?}", out.warnings);
        // No clipped art is written, so nothing is written unclipped.
        assert!(!out.warnings.iter().any(|w| w.contains("clipping masks")), "{what}: {:?}", out.warnings);

        // A group written as a block is an INSERT, and one that writes nothing gives no note.
        let blocks = export(&d, &DxfOptions { crop: true, group_blocks: true, ..opts(&d) }).unwrap();
        assert_eq!(!entities(&blocks).is_empty(), written, "{what}, as a block");
        assert_eq!(blocks.warnings.iter().any(|w| w.contains("blending modes")), written, "{what}, as a block: {:?}", blocks.warnings);

        let editable = export(&d, &DxfOptions { crop: true, preserve: Preserve::Editability, ..opts(&d) }).unwrap();
        assert!(entities(&editable).is_empty(), "{what}: {:?}", kinds(&editable));
    }
}

/// An open path that Document Setup leaves unfilled is written as plain lines when nothing else paints
/// it. Left of the region it is left out, even where the brush of a stroke at 0% opacity has room to
/// reach the region.
#[test]
fn crop_leaves_out_an_unpainted_open_path_whose_clear_brush_could_reach_the_region() {
    let mut d = Document::new(200.0, 100.0);
    d.setup.dont_fill_open_paths = true;
    let (red, blue) = (Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
    let open = PathData::from_bezpath(&craft_geom::BezPath::from_svg("M-27 40 L-7 40 L-7 60").unwrap());
    let mut n = path(&mut d, open, blue, red, 1.0);
    let stroke = n.appearance.stroke_mut().unwrap();
    (stroke.brush, stroke.opacity) = (Some("3 pt. Round".into()), 0.0);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, n).unwrap();
    for crop in [false, true] {
        let out = export(&d, &DxfOptions { crop, ..opts(&d) }).unwrap();
        assert_eq!(entities(&out).is_empty(), crop, "crop={crop}: {:?}", kinds(&out));
    }
}

/// An instance stained blue by its fill writes its symbol's red art in blue, as the canvas draws it.
#[test]
fn a_stained_instance_is_written_in_its_stained_color() {
    let mut d = doc_with(|d| {
        let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::translate((30.0, 30.0)) });
        n.appearance = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0).into();
        vec![n]
    });
    let art = path(&mut d, shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(art) });
    let out = export(&d, &opts(&d)).unwrap();
    let colors: Vec<Option<String>> = entities(&out).iter().map(|e| get(e, 420).map(str::to_string)).collect();
    assert!(!colors.is_empty() && colors.iter().all(|c| c.as_deref() == Some("255")), "{colors:?}");
}

#[test]
fn symbol_art_effects_are_written_where_they_draw() {
    // A line and the symbol's line below it, each moved 100 pt right by a Transform effect, start
    // at the same x.
    let moved = |mut n: Node| {
        n.appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: serde_json::json!({"moveH": 100.0}),
            visible: true,
        });
        n
    };
    let mut d = doc_with(|d| {
        let line = path(d, shapes::line((10.0, 10.0).into(), (20.0, 10.0).into()), Paint::None, Paint::solid(Color::BLACK), 1.0);
        vec![moved(line), Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Moved".into(), xf: Affine::IDENTITY })]
    });
    let art = path(&mut d, shapes::line((10.0, 40.0).into(), (20.0, 40.0).into()), Paint::None, Paint::solid(Color::BLACK), 1.0);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Moved".into(), art: Arc::new(moved(art)) });
    let starts: Vec<f64> = entities(&export(&d, &opts(&d)).unwrap()).iter().map(|e| all(e, 10).into_iter().fold(f64::INFINITY, f64::min)).collect();
    assert_eq!(starts.len(), 2, "{starts:?}");
    assert!((starts[0] - starts[1]).abs() < 1e-6, "{starts:?}");
}

/// Symbols nested 8 deep are written without a warning, and those nested deeper are left out with one. An
/// instance that deep of a symbol the document lacks gives no warning.
#[test]
fn symbols_nested_too_deep_are_left_out_with_a_warning() {
    for (depth, missing, written, warned) in [(8, false, 1, false), (9, false, 0, true), (9, true, 0, false)] {
        let mut d = doc_with(|d| {
            let top = format!("s{}", depth - 1);
            vec![Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: top, xf: Affine::IDENTITY })]
        });
        let mut art = path(&mut d, shapes::line((10.0, 10.0).into(), (20.0, 10.0).into()), Paint::None, Paint::solid(Color::BLACK), 1.0);
        for i in 0..depth {
            let name = format!("s{i}");
            let next = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.clone(), xf: Affine::IDENTITY });
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name, art: Arc::new(std::mem::replace(&mut art, next)) });
        }
        if missing {
            d.symbols.remove(0);
        }
        let out = export(&d, &opts(&d)).unwrap();
        let what = format!("{depth} deep, the innermost symbol missing: {missing}");
        assert_eq!(entities(&out).len(), written, "{what}");
        assert_eq!(out.warnings.iter().any(|w| w == crate::scene::NESTED), warned, "{what}: {:?}", out.warnings);
    }
}

/// A brushed line inside 8 nested symbols is written as the outline of its stroke, with the warning when
/// its brush art would write a symbol. Maximize Editability writes a line and no brush art, so it gives no
/// warning. `large` art
/// spends the work limit of the check in a few copies: the warning then says that symbols may have been
/// left out, unless one was found before that or the art shows none.
#[test]
fn symbols_in_brush_art_nested_too_deep_give_a_warning() {
    use crate::scene::{NESTED, NESTED_UNCHECKED};
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
    let (appearance, editability) = (Preserve::Appearance, Preserve::Editability);
    for (art, preserve, crop, large, warning) in [
        ("instance", appearance, false, false, Some(NESTED)),
        ("instance", appearance, true, false, Some(NESTED)),
        ("instance off the region", appearance, true, false, None),
        ("instance off the region", appearance, true, true, Some(NESTED_UNCHECKED)),
        ("instance off the region", appearance, false, false, Some(NESTED)),
        ("instance", editability, false, false, None),
        ("instance in a group", appearance, false, false, Some(NESTED)),
        ("instance in a group", appearance, false, true, Some(NESTED)),
        ("hidden instance in a group", appearance, false, false, None),
        ("hidden instance in a group", appearance, false, true, None),
        ("instance in a hidden group", appearance, false, true, None),
        ("instance in a template layer", appearance, false, true, None),
        ("instance in a hidden layer", appearance, false, true, Some(NESTED)),
        ("clipped instance", appearance, false, false, Some(NESTED)),
        ("instance in an empty clip", appearance, false, false, None),
        ("instance of a missing symbol", appearance, false, false, None),
        ("path", appearance, false, false, None),
    ] {
        let mut d = doc_with(|d| vec![Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "s7".into(), xf: Affine::IDENTITY })]);
        let mut line = path(&mut d, shapes::line((10.0, 10.0).into(), (20.0, 10.0).into()), Paint::None, Paint::solid(Color::BLACK), 1.0);
        line.appearance.stroke_mut().unwrap().brush = Some("Dots".into());
        for i in 0..8 {
            let name = format!("s{i}");
            let next = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.clone(), xf: Affine::IDENTITY });
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name, art: Arc::new(std::mem::replace(&mut line, next)) });
        }
        let shape = if large {
            // A zigzag of 20,000 anchors, so 5 copies spend the limit.
            let anchors: Vec<Point> = (0..20_000).map(|i| Point::new(f64::from(i) / 5000.0, f64::from(i % 2) * 4.0)).collect();
            PathData::new(vec![craft_geom::SubPath::polyline(&anchors, true)])
        } else {
            shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 4.0))
        };
        let dot = path(&mut d, shape, Paint::solid(Color::BLACK), Paint::None, 0.0);
        let symbol = if art == "instance of a missing symbol" { "Gone" } else { "Dot" };
        // The middle of the art is on the line, so with the instance 2000 pt below the dot both are off
        // the region.
        let far = if art == "instance off the region" { 2000.0 } else { 0.0 };
        let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::translate((0.0, far)) });
        instance.visible = art != "hidden instance in a group";
        let tile = match art {
            "path" => dot.clone(),
            "instance" | "instance of a missing symbol" => instance,
            "clipped instance" | "instance in an empty clip" => {
                let shape = if art == "clipped instance" {
                    shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 4.0))
                } else {
                    shapes::line((0.0, 0.0).into(), (4.0, 4.0).into())
                };
                let mut clip = path(&mut d, shape, Paint::None, Paint::None, 0.0);
                clip.set_clipping_path(true);
                Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(instance)], clip: true })
            }
            "instance in a hidden group" => {
                let mut group = Node::group(d.alloc_id(), vec![Arc::new(instance)]);
                group.visible = false;
                Node::group(d.alloc_id(), vec![Arc::new(dot.clone()), Arc::new(group)])
            }
            "instance in a template layer" | "instance in a hidden layer" => {
                let mut layer = Node::layer(d.alloc_id(), "Inner", vectorcraft_doc::LayerColor::Preset(0));
                layer.children_mut().unwrap().push(Arc::new(instance));
                if let NodeKind::Layer { template, .. } = &mut layer.kind {
                    *template = art == "instance in a template layer";
                }
                layer.visible = art != "instance in a hidden layer";
                Node::group(d.alloc_id(), vec![Arc::new(dot.clone()), Arc::new(layer)])
            }
            _ => Node::group(d.alloc_id(), vec![Arc::new(dot.clone()), Arc::new(instance)]),
        };
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Dot".into(), art: Arc::new(dot) });
        // Close copies, so that several of the art are on the 10 pt line.
        let brush = Scatter { art: tile, spacing: (1.0, 1.0), ..Default::default() };
        store(&mut d, &[Brush { name: "Dots".into(), kind: BrushKind::Scatter(brush) }]);
        let out = export(&d, &DxfOptions { preserve, crop, ..opts(&d) }).unwrap();
        let what = format!("{art}, {preserve:?}, crop: {crop}, large: {large}");
        let stroke: &[&str] = if preserve == appearance { &["LWPOLYLINE", "HATCH"] } else { &["LINE"] };
        assert_eq!(kinds(&out), stroke, "{what}");
        let nested: Vec<&str> = out.warnings.iter().map(String::as_str).filter(|w| [NESTED, NESTED_UNCHECKED].contains(w)).collect();
        assert_eq!(nested, Vec::from_iter(warning), "{what}: {:?}", out.warnings);
    }
}

/// A document with the 4 pt symbol "Dot" and, inside 8 nested symbols, `lines` lines from (10, 10) to
/// (20, 10) that draw with a scatter brush of `art`.
fn brushed_lines_8_deep(lines: usize, art: impl FnOnce(&mut Document) -> Node) -> Document {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
    let mut d = doc_with(|d| vec![instance(d, "s7", 0.0)]);
    let mut line = path(&mut d, shapes::line((10.0, 10.0).into(), (20.0, 10.0).into()), Paint::None, Paint::solid(Color::BLACK), 1.0);
    line.appearance.stroke_mut().unwrap().brush = Some("Dots".into());
    let line = Arc::new(line);
    let mut nested = Node::group(d.alloc_id(), vec![line; lines]);
    for i in 0..8 {
        let name = format!("s{i}");
        let next = instance(&mut d, &name, 0.0);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name, art: Arc::new(std::mem::replace(&mut nested, next)) });
    }
    let dot = dot_at(&mut d, 0.0);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Dot".into(), art: Arc::new(dot) });
    let brush = Scatter { art: art(&mut d), spacing: (1.0, 1.0), ..Default::default() };
    store(&mut d, &[Brush { name: "Dots".into(), kind: BrushKind::Scatter(brush) }]);
    d
}

/// An instance of `symbol`, `y` pt down.
fn instance(d: &mut Document, symbol: &str, y: f64) -> Node {
    Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::translate((0.0, y)) })
}

/// A black 4 pt square, `y` pt down.
fn dot_at(d: &mut Document, y: f64) -> Node {
    path(d, shapes::rectangle(Rect::new(0.0, y, 4.0, y + 4.0)), Paint::solid(Color::BLACK), Paint::None, 0.0)
}

/// The warnings of `out` about symbols nested too deep.
fn nesting_warnings(out: &DxfOutput) -> Vec<&str> {
    use crate::scene::{NESTED, NESTED_UNCHECKED};
    out.warnings.iter().map(String::as_str).filter(|w| [NESTED, NESTED_UNCHECKED].contains(w)).collect()
}

/// Live objects in brush art past the nesting limit are checked for symbols as they are written: by the
/// copies of a repeat, the steps of a blend, the bent art of an envelope and the art of a placed file.
/// Copies past the work limit of the check are not made, and the warning then says that symbols may have
/// been left out.
#[test]
fn live_objects_in_brush_art_nested_too_deep_are_checked_as_they_are_written() {
    use crate::scene::{NESTED, NESTED_UNCHECKED};
    use vectorcraft_doc::live::EnvelopeKind;
    use vectorcraft_doc::{BlendSpacing, BlendSpec, RepeatKind, RepeatSpec};

    // The instances in the repeats and blends are 2000 pt off the line, so off the region.
    let mirrored = |d: &mut Document, axis: f64| {
        let source = vec![Arc::new(instance(d, "Dot", -2000.0))];
        let kind = RepeatKind::Mirror { angle: 0.0, center: Point::new(0.0, axis) };
        Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec { kind, source }))
    };
    let blended = |d: &mut Document, steps: u32, visible: bool| {
        let children = [-2000.0, 2000.0].map(|y| {
            let mut key = instance(d, "Dot", y);
            key.visible = visible;
            Arc::new(key)
        });
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(steps), ..Default::default() });
        Node::new(d.alloc_id(), NodeKind::Blend { children: children.to_vec(), spec })
    };
    for (live, uncropped, cropped) in [
        ("a repeat with a copy on the region", Some(NESTED), Some(NESTED)),
        ("a repeat with no copy on the region", Some(NESTED), None),
        ("a repeat with copies past the limit", Some(NESTED), Some(NESTED_UNCHECKED)),
        ("a blend with a step on the region", Some(NESTED), Some(NESTED)),
        ("a blend with no step on the region", Some(NESTED), None),
        ("a blend of hidden instances", Some(NESTED), Some(NESTED)),
        ("an envelope", None, None),
        ("a repeater bounded by an instance", None, None),
    ] {
        let d = brushed_lines_8_deep(1, |d| {
            let live = match live {
                "a repeat with a copy on the region" => mirrored(d, -1000.0),
                "a repeat with no copy on the region" => mirrored(d, -500.0),
                "a repeat with copies past the limit" => {
                    // 150 copies of 1,000 anchors, which fit the limit as objects and not with their
                    // anchors. Without the copies, the art of the whole line fits. The zigzag is
                    // higher than the instance, so the copies are 24 pt apart.
                    let zigzag: Vec<Point> = (0..1000).map(|i| Point::new(f64::from(i) / 1000.0, -2012.0 + f64::from(i % 2) * 24.0)).collect();
                    let zigzag = PathData::new(vec![craft_geom::SubPath::polyline(&zigzag, true)]);
                    let zigzag = path(d, zigzag, Paint::solid(Color::BLACK), Paint::None, 0.0);
                    let source = vec![Arc::new(zigzag), Arc::new(instance(d, "Dot", -2000.0))];
                    let (h_spacing, v_spacing, rows, cols) = (0.0, 0.0, 150, 1);
                    let kind =
                        RepeatKind::Grid { h_spacing, v_spacing, rows, cols, grid_type: Default::default(), flip_rows: false, flip_cols: false };
                    Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec { kind, source }))
                }
                "a blend with a step on the region" => blended(d, 1, true),
                "a blend with no step on the region" => blended(d, 2, true),
                "a blend of hidden instances" => blended(d, 1, false),
                "a repeater bounded by an instance" => {
                    let source = vec![Arc::new(dot_at(d, 0.0)), Arc::new(instance(d, "Dot", 0.0))];
                    let grid = vectorcraft_doc::repeater::RepeaterGrid::for_source(Rect::new(0.0, 0.0, 4.0, 4.0));
                    Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Repeater(Box::new(grid)), source }))
                }
                _ => {
                    let content = vec![Arc::new(dot_at(d, 0.0)), Arc::new(instance(d, "Dot", 0.0))];
                    let kind = Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 });
                    let frame = Box::new(Affine::IDENTITY);
                    Node::new(d.alloc_id(), NodeKind::Envelope { content, kind, frame, options: Default::default(), fidelity: 50.0, editing: false })
                }
            };
            // The squares keep the middle of the art, which goes on the line, where the step and the
            // copy in the middle are.
            Node::group(d.alloc_id(), vec![Arc::new(dot_at(d, -3000.0)), Arc::new(live), Arc::new(dot_at(d, 2996.0))])
        });
        for (crop, warning) in [(false, uncropped), (true, cropped)] {
            let out = export(&d, &DxfOptions { preserve: Preserve::Appearance, crop, ..opts(&d) }).unwrap();
            assert_eq!(nesting_warnings(&out), Vec::from_iter(warning), "{live}, crop: {crop}: {:?}", out.warnings);
        }
    }
}

/// A symbol that a file placed in brush art shows gives the warning of symbols nested too deep.
#[test]
fn a_symbol_of_a_file_placed_in_brush_art_nested_too_deep_gives_a_warning() {
    for (key, holds_symbol) in [("dxf-deep-brush-symbol", true), ("dxf-deep-brush-path", false)] {
        let d = brushed_lines_8_deep(1, |d| {
            let mut file = Document::new(4.0, 4.0);
            let own = dot_at(&mut file, 0.0);
            file.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Own".into(), art: Arc::new(own.clone()) });
            let art = if holds_symbol { instance(&mut file, "Own", 0.0) } else { own };
            let placed = vectorcraft_doc::PlacedDocument {
                link: vectorcraft_doc::LinkInfo::new("own.vectorcraft"),
                key: key.into(),
                bounding: false,
                page_box: Default::default(),
                width: 4.0,
                height: 4.0,
                xf: Affine::IDENTITY,
                placement: Default::default(),
            };
            let blob = ImageBlob::new("application/json", key.as_bytes().to_vec());
            let read = (file, Node::group(vectorcraft_doc::NodeId(0), vec![Arc::new(art)]), Rect::new(0.0, 0.0, 4.0, 4.0));
            vectorcraft_doc::placed_document::prime(&placed, blob.bytes.clone(), read);
            d.images.insert(placed.key.clone(), blob);
            Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(placed)))
        });
        let d = vectorcraft_brush::with_placed_brushes(&d).with_placed_art().into_owned();
        for crop in [false, true] {
            let out = export(&d, &DxfOptions { preserve: Preserve::Appearance, crop, ..opts(&d) }).unwrap();
            let warning = holds_symbol.then_some(crate::scene::NESTED);
            assert_eq!(nesting_warnings(&out), Vec::from_iter(warning), "{key}, crop: {crop}: {:?}", out.warnings);
        }
    }
}

/// The art of a brush whose symbols are all hidden is looked at once, however many strokes past the
/// nesting limit draw with it.
#[test]
fn the_art_of_a_brush_nested_too_deep_is_looked_at_once_for_all_its_strokes() {
    let looked_at = |lines: usize| {
        let d = brushed_lines_8_deep(lines, |d| {
            let mut hidden = instance(d, "Dot", 0.0);
            hidden.visible = false;
            let dot = Arc::new(dot_at(d, 0.0));
            let mut children = vec![dot; 1000];
            children.push(Arc::new(hidden));
            Node::group(d.alloc_id(), children)
        });
        let options = DxfOptions { preserve: Preserve::Appearance, ..opts(&d) };
        let (looked, out) = crate::expansion_test::counting_looked_at(|| export(&d, &options).unwrap());
        assert_eq!(nesting_warnings(&out), [""; 0], "{lines} lines: {:?}", out.warnings);
        looked
    };
    // The group, its 1000 squares and the hidden instance.
    assert_eq!([1, 50].map(looked_at), [1002, 1002]);
}

#[test]
fn symbols_fanning_out_into_empty_symbols_stop_at_the_symbol_budget() {
    // Five levels of 100 instances of the level below, ending in an empty symbol: 10^10 empty
    // instances, which write no entities, past the million objects tests export with.
    let mut d = doc_with(|d| vec![Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "L5".into(), xf: Affine::IDENTITY })]);
    let empty = Node::group(d.alloc_id(), vec![]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "L0".into(), art: Arc::new(empty) });
    for level in 1..=5 {
        let below = format!("L{}", level - 1);
        let children =
            (0..100).map(|_| Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: below.clone(), xf: Affine::IDENTITY }))).collect();
        let art = Node::group(d.alloc_id(), children);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: format!("L{level}"), art: Arc::new(art) });
    }
    let out = crate::expansion_test::with_used(vectorcraft_doc::MAX_SYMBOL_NODES - 1_000_000, || export(&d, &opts(&d)).unwrap());
    assert!(entities(&out).is_empty());
    assert!(out.warnings.iter().any(|w| w.contains("symbols placed inside symbols")), "{:?}", out.warnings);
}

#[test]
fn rejected_symbol_keeps_the_budget_for_a_later_fitting_symbol() {
    let mut d = doc_with(|_| vec![]);
    let leaf = path(&mut d, shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 40.0)), Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let big = Node::group(d.alloc_id(), vec![Arc::new(leaf.clone()), Arc::new(leaf.clone())]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "big".into(), art: Arc::new(big) });
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "small".into(), art: Arc::new(leaf) });
    let mut first = None;
    for name in ["big", "small"] {
        let id = d.alloc_id();
        first.get_or_insert(id);
        let layer = d.layers[0].id;
        d.insert(Some(layer), usize::MAX, Node::new(id, NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY })).unwrap();
    }
    let mut expected = d.clone();
    expected.remove(first.unwrap()).unwrap();
    crate::expansion_test::with_used(vectorcraft_doc::MAX_SYMBOL_NODES - 1, || {
        let actual = export(&d, &opts(&d)).unwrap();
        let control = export(&expected, &opts(&expected)).unwrap();
        assert!(actual.warnings.iter().any(|w| w.contains("symbols placed inside symbols")), "{:?}", actual.warnings);
        assert!(!entities(&control).is_empty());
        assert_eq!(kinds(&actual), kinds(&control), "DXF keeps the later fitting instance");
    });
}

#[test]
fn export_bytes_match_shared_writer_goldens() {
    use std::path::PathBuf;
    // The crate's folder where the test runs, which a test archive can take to another machine.
    let krate = std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_else(|| env!("CARGO_MANIFEST_DIR").into());
    let dir = PathBuf::from(krate).join("tests/data");
    let cases: [(&str, DxfVersion, Document); 2] =
        [("shapes_r12.dxf", DxfVersion::R12, shapes_doc()), ("shapes_r2018.dxf", DxfVersion::R2018, shapes_doc())];
    for (name, version, doc) in cases {
        let out = export(&doc, &DxfOptions { version, ..opts(&doc) }).unwrap();
        let got = std::str::from_utf8(&out.bytes).expect("UTF-8 DXF");
        let path = dir.join(name);
        let expected = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        assert_holds_shapes_doc(&expected, version);
        if got != expected {
            // Written for review only; a golden file changes by hand after its drawing checks pass.
            let actual = std::env::temp_dir().join(format!("{name}.actual"));
            let saved = std::fs::write(&actual, got).map_or_else(|e| format!("not saved: {e}"), |()| format!("saved to {}", actual.display()));
            panic!("DXF bytes changed versus {} (output {saved})", path.display());
        }
    }
}

/// Checks that a golden file holds [`shapes_doc`] as the DXF Reference describes it, in a 200 × 100 pt
/// region with y up: the red fill and the black 1 pt stroke of the rectangle (10, 40)–(110, 90), and
/// the blue 2 pt circle of radius 30 around (150, 50). ACI colors 1, 5 and 7 are red, blue and
/// black/white; code 420 holds 0xRRGGBB; code 370 is lineweight in hundredths of a millimeter
/// (1 pt = 0.3528 mm gives 35, 2 pt gives 70); a POLYLINE vertex's bulge is tan(arc angle / 4).
fn assert_holds_shapes_doc(golden: &str, version: DxfVersion) {
    let ents = section(&pairs(golden.as_bytes()), "ENTITIES");
    let colored = |aci: &str| -> Vec<&Pairs> { ents.iter().filter(|e| get(e, 62) == Some(aci)).collect() };
    // Every drawn point of the entities in one color; (0, 0) is the elevation point of POLYLINE
    // and HATCH headers, which no shape of the drawing reaches.
    let points = |aci: &str| -> Vec<(f64, f64)> {
        colored(aci).iter().flat_map(|e| all(e, 10).into_iter().zip(all(e, 20))).filter(|p| *p != (0.0, 0.0)).collect()
    };
    let bbox = |pts: &[(f64, f64)]| {
        pts.iter().fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |b, p| (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1)))
    };
    for aci in ["1", "7"] {
        let pts = points(aci);
        assert_eq!(pts.len() % 4, 0, "{version:?} ACI {aci}: rectangle corners {pts:?}");
        assert_eq!(bbox(&pts), (10.0, 40.0, 110.0, 90.0), "{version:?} ACI {aci}");
        // Each run of four points is one outline of the rectangle: all four corners, each joined to
        // the next (and the last to the first) by a horizontal or vertical edge.
        let corners = [(10.0, 40.0), (110.0, 40.0), (110.0, 90.0), (10.0, 90.0)];
        for quad in pts.chunks(4) {
            assert!(corners.iter().all(|c| quad.contains(c)), "{version:?} ACI {aci}: corners {quad:?}");
            for (i, a) in quad.iter().enumerate() {
                let b = quad[(i + 1) % 4];
                assert!((a.0 == b.0) != (a.1 == b.1), "{version:?} ACI {aci}: edge {a:?} to {b:?} in {quad:?}");
            }
        }
    }
    let circle = colored("5");
    assert!(!circle.is_empty(), "{version:?}: the blue circle");
    if let Some(c) = circle.iter().find(|e| kind(e) == "CIRCLE") {
        assert_eq!((all(c, 10), all(c, 20), all(c, 40)), (vec![150.0], vec![50.0], vec![30.0]), "{version:?}");
    } else {
        let pts = points("5");
        assert!(pts.len() >= 2, "{version:?}: circle vertices {pts:?}");
        for (x, y) in &pts {
            assert!(((x - 150.0).hypot(y - 50.0) - 30.0).abs() < 1e-4, "{version:?}: vertex ({x}, {y}) off the circle");
        }
        let turn: f64 = circle.iter().flat_map(|e| all(e, 42)).map(|b| 4.0 * b.atan()).sum();
        assert!((turn.abs() - std::f64::consts::TAU).abs() < 1e-4, "{version:?}: bulges sweep {turn} rad");
        // Each segment, the closing one included, is an arc of the circle: the point halfway along it,
        // which lies bulge × chord / 2 to the right of the chord's middle, is on the circle too.
        let mut verts: Vec<((f64, f64), f64)> = Vec::new();
        for e in &circle {
            let mut x = None;
            for (c, v) in e.iter() {
                let n = || v.trim().parse::<f64>().expect("a number");
                match c {
                    10 => x = Some(n()),
                    20 => {
                        let p = (x.take().unwrap_or(f64::NAN), n());
                        if p != (0.0, 0.0) {
                            verts.push((p, 0.0));
                        }
                    }
                    42 => {
                        if let Some(last) = verts.last_mut() {
                            last.1 = n();
                        }
                    }
                    _ => {}
                }
            }
        }
        for (i, &((px, py), b)) in verts.iter().enumerate() {
            let (qx, qy) = verts[(i + 1) % verts.len()].0;
            let (mx, my) = (px + (qx - px) / 2.0 + b * (qy - py) / 2.0, py + (qy - py) / 2.0 - b * (qx - px) / 2.0);
            assert!(
                ((mx - 150.0).hypot(my - 50.0) - 30.0).abs() < 1e-4,
                "{version:?}: segment ({px}, {py}) to ({qx}, {qy}) with bulge {b} leaves the circle at ({mx}, {my})"
            );
        }
    }
    if version >= DxfVersion::R2000 {
        let code = |aci: &str, c: i32| -> Vec<String> { colored(aci).iter().filter_map(|e| get(e, c)).map(str::to_string).collect() };
        assert!(code("1", 420).iter().all(|v| v == "16711680") && !code("1", 420).is_empty(), "{version:?}: red true color");
        assert_eq!(code("7", 420), ["0"], "{version:?}: black true color");
        assert_eq!(code("5", 420), ["255"], "{version:?}: blue true color");
        assert_eq!(code("7", 370), ["35"], "{version:?}: 1 pt stroke");
        assert_eq!(code("5", 370), ["70"], "{version:?}: 2 pt stroke");
    } else {
        let stroke = colored("7");
        assert_eq!((all(stroke[0], 40), all(stroke[0], 41)), (vec![1.0], vec![1.0]), "{version:?}: 1 pt polyline width");
    }
}

/// The live effect in the art of each kind of brush with art is written as what it draws in each copy the
/// brush makes: as in the document that holds those copies as objects.
#[test]
fn a_live_effect_in_a_brush_is_written_as_it_draws() {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Colorization, PatternBrush, Scatter};
    let kinds = |effect: &str| {
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
        let mut art = Node::path(vectorcraft_doc::NodeId(0), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        art.appearance.effects.push(vectorcraft_doc::Effect { id: effect.into(), params: Default::default(), visible: true });
        let none = Colorization::None;
        [
            BrushKind::Scatter(Scatter { art: art.clone(), size: (60.0, 60.0), rotation: (30.0, 30.0), ..Default::default() }),
            BrushKind::Art(ArtBrush { art: art.clone(), colorization: none, ..Default::default() }),
            BrushKind::Pattern(PatternBrush { side: art, scale: 50.0, colorization: none, ..Default::default() }),
        ]
    };
    let bez = craft_geom::BezPath::from_svg("M20 50H80").unwrap();
    let points = |d: &Document| -> Vec<(i32, String)> {
        let out = export_baking_alone(d, &DxfOptions::default());
        entities(&out).into_iter().flatten().filter(|(code, _)| matches!(code, 10 | 20 | 11 | 21 | 42)).collect()
    };
    let cases = ["distort.zigZag", "path.offsetPath"].into_iter().flat_map(|effect| kinds(effect).map(|kind| (effect, kind)));
    for (effect, brush) in cases.map(|(effect, kind)| (effect, Brush { name: "Zig".into(), kind })) {
        let label = format!("{effect} in a {}", brush.kind.label());
        let mut live = doc_with(|d| {
            let mut n = path(d, PathData::from_bezpath(&bez), Paint::None, Paint::solid(Color::BLACK), 1.0);
            n.appearance.stroke_mut().unwrap().brush = Some("Zig".into());
            vec![n]
        });
        let stroke = live.layers[0].children().unwrap()[0].appearance.stroke().unwrap().clone();
        let pieces = vectorcraft_brush::stroke_pieces(&live, &brush, &bez, &stroke);
        let plain = doc_with(|d| {
            let with_id = |mut n: Node| {
                n.id = d.alloc_id();
                n
            };
            pieces.into_iter().map(with_id).collect()
        });
        vectorcraft_brush::store(&mut live, &[brush]);
        let want = points(&plain);
        assert!(!want.is_empty(), "{label}");
        assert_eq!(points(&live), want, "{label}");
    }
}

/// A drawing cropped to its region holds brush art that reaches the region only by its live effects.
#[test]
fn live_effects_bring_brush_art_into_a_cropped_drawing() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    let entities_with = |offset: f64| {
        let d = doc_with(|d| {
            let mut art = path(d, shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Paint::solid(Color::BLACK), Paint::None, 0.0);
            let params = serde_json::json!({"offset": offset});
            art.appearance.effects.push(vectorcraft_doc::Effect { id: "path.offsetPath".into(), params, visible: true });
            vectorcraft_brush::store(d, &[Brush { name: "Stamps".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
            let line = shapes::line(Point::new(-60.0, 20.0), Point::new(-60.0, 80.0));
            let mut n = path(d, line, Paint::None, Paint::solid(Color::BLACK), 1.0);
            n.appearance.stroke_mut().unwrap().brush = Some("Stamps".into());
            vec![n]
        });
        kinds(&export_baking_alone(&d, &DxfOptions { crop: true, preserve: Preserve::Appearance, ..opts(&d) })).len()
    };
    assert_eq!(entities_with(5.0), 0, "the art ends off the region");
    assert!(entities_with(70.0) > 0);
}

/// One drawing written by applying the live effects for it alone and walking the result, as each
/// drawing of a multi-drawing export was written before [`export_drawings`].
fn export_baking_alone(doc: &Document, opts: &DxfOptions) -> DxfOutput {
    let baked = crate::bake_for_drawings(doc);
    crate::scene::Scene::new(baked.as_ref().unwrap_or(doc), opts).run()
}

/// A written drawing's bytes, linked images (name and bytes), warnings and setting notes.
type Written = (Vec<u8>, Vec<(String, Vec<u8>)>, Vec<String>, Vec<String>);

/// Every field of a written drawing, for comparing two.
fn written(out: &DxfOutput) -> Written {
    let images = out.images.iter().map(|i| (i.name.clone(), i.bytes.clone())).collect();
    (out.bytes.clone(), images, out.warnings.clone(), out.setting_notes.clone())
}

/// A Transform effect that moves its object `x` pt right.
fn moved_by(mut n: Node, x: f64) -> Node {
    n.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": x}), visible: true });
    n
}

/// A line moved by a Transform effect, an instance of a symbol whose art carries the same effect
/// stained by its fill, a semi-transparent line in a blending mode, and a placed PNG image.
fn drawings_doc() -> Document {
    let png = craft_image_codecs::encode(
        &craft_image_codecs::Image::from_raw(
            2,
            2,
            craft_image_codecs::ChannelLayout::Rgba,
            craft_image_codecs::SampleType::U8,
            [0u8, 128, 255, 255].repeat(4),
        )
        .unwrap(),
        craft_image_codecs::Format::Png,
        &craft_image_codecs::EncodeOptions::default(),
    )
    .unwrap();
    let mut d = doc_with(|d| {
        let line = path(d, shapes::line((10.0, 10.0).into(), (20.0, 10.0).into()), Paint::None, Paint::solid(Color::BLACK), 1.0);
        let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Moved".into(), xf: Affine::IDENTITY });
        instance.appearance = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0).into();
        let mut faint = path(d, shapes::line((10.0, 90.0).into(), (190.0, 90.0).into()), Paint::None, Paint::solid(Color::BLACK), 1.0);
        faint.opacity = 0.5;
        faint.blend = vectorcraft_color::BlendMode::Multiply;
        let im = ImageObject {
            key: "raster-1".into(),
            width: 2,
            height: 2,
            xf: Affine::translate((150.0, 20.0)) * Affine::scale(10.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        vec![moved_by(line, 100.0), instance, faint, Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)))]
    });
    let art = path(&mut d, shapes::rectangle(Rect::new(10.0, 40.0, 30.0, 60.0)), Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Moved".into(), art: Arc::new(moved_by(art, 20.0)) });
    d.images.insert("raster-1".into(), ImageBlob { mime: "image/png".into(), bytes: Arc::new(png), proxy: None, file_font: Default::default() });
    d
}

/// Each drawing reports only the fallbacks its writer encounters.
#[test]
fn drawings_report_lobe_fallbacks_per_file() {
    use vectorcraft_effects::stroke::{STROKE_OUTLINE_LOBES, note_lobe_fallback, with_trim_inner_lobes};

    let d = shapes_doc();
    let o = opts(&d);
    let left = Rect::new(0.0, 0.0, 115.0, 100.0);
    let right = Rect::new(115.0, 0.0, 200.0, 100.0);
    let off = Rect::new(250.0, 0.0, 300.0, 100.0);
    let drawings = [(left, true), (right, true), (right, false), (off, true)];
    let outputs = with_trim_inner_lobes(true, || {
        crate::export_drawings_with(
            &d,
            &o,
            &drawings,
            |doc| {
                note_lobe_fallback(); // A report from discarded preparation.
                let mut baked = doc.clone();
                let children = Arc::make_mut(&mut baked.layers[0]).children_mut().unwrap();
                Arc::make_mut(&mut children[0]).extras_mut().baked_stroke_lobes = true;
                Some(baked)
            },
            |doc, opts| {
                if opts.region == left || opts.region == off {
                    note_lobe_fallback();
                }
                crate::write_drawing(doc, opts)
            },
        )
    })
    .unwrap();
    assert_eq!(outputs.len(), drawings.len());
    for (out, expected) in outputs.iter().zip([1, 0, 1, 1]) {
        assert_eq!(out.warnings.iter().filter(|w| w.as_str() == STROKE_OUTLINE_LOBES).count(), expected);
    }
}

#[test]
fn drawings_apply_the_live_effects_once_and_match_drawings_written_alone() {
    let d = drawings_doc();
    assert!(crate::bake_for_drawings(&d).is_some(), "the document has live effects to apply");
    // The left and right halves cropped, the whole page uncropped, and a region off the page.
    let drawings = [
        (Rect::new(0.0, 0.0, 100.0, 100.0), true),
        (Rect::new(100.0, 0.0, 200.0, 100.0), true),
        (Rect::new(0.0, 0.0, 200.0, 100.0), false),
        (Rect::new(300.0, 0.0, 400.0, 100.0), true),
    ];
    // With every option, and with images and hatches left out (which adds setting notes).
    let all_in = opts(&d);
    for o in [all_in.clone(), DxfOptions { include_images: false, include_hatches: false, ..all_in }] {
        let bakes = std::cell::Cell::new(0);
        let bake = |doc: &Document| {
            bakes.set(bakes.get() + 1);
            crate::bake_for_drawings(doc)
        };
        let outs = crate::export_drawings_with(&d, &o, &drawings, bake, crate::write_drawing).unwrap();
        assert_eq!(bakes.get(), 1, "the live effects are applied once for every drawing");
        assert_eq!(outs.len(), drawings.len());
        for ((region, crop), out) in drawings.iter().zip(&outs) {
            let alone = export_baking_alone(&d, &DxfOptions { region: *region, crop: *crop, ..o.clone() });
            assert_eq!(written(out), written(&alone), "the drawing over {region:?}, crop {crop}");
            let one = export(&d, &DxfOptions { region: *region, crop: *crop, ..o.clone() }).unwrap();
            assert_eq!(written(&one), written(&alone), "export over {region:?}, crop {crop}");
        }
        let public: Vec<_> = export_drawings(&d, &o, &drawings).unwrap().iter().map(written).collect();
        assert_eq!(public, outs.iter().map(written).collect::<Vec<_>>());
        // The halves hold different art, the left half a line with losses, and the region off the
        // page nothing.
        assert!(!entities(&outs[0]).is_empty() && !entities(&outs[1]).is_empty() && !outs[0].warnings.is_empty());
        assert_ne!(outs[0].bytes, outs[1].bytes);
        assert!(entities(&outs[3]).is_empty() && outs[3].images.is_empty());
        if o.include_images {
            assert_eq!(outs[2].images.len(), 1);
        } else {
            assert!(!outs[2].setting_notes.is_empty() && outs[2].images.is_empty());
        }
    }
}

#[test]
fn drawings_are_checked_before_the_live_effects_are_applied() {
    let d = drawings_doc();
    let o = opts(&d);
    let bakes = std::cell::Cell::new(0);
    let count = |doc: &Document| {
        bakes.set(bakes.get() + 1);
        crate::bake_for_drawings(doc)
    };
    let page = (d.artboards[0].rect, false);
    let off = (Rect::new(0.0, 0.0, f64::NAN, 100.0), false);
    assert_eq!(crate::export_drawings_with(&d, &o, &[page, off], count, crate::write_drawing).unwrap_err(), "the export region is not finite");
    let e = crate::export_drawings_with(&d, &DxfOptions { scale: 0.0, ..o.clone() }, &[page], count, crate::write_drawing).unwrap_err();
    assert!(e.starts_with("scale must be a number"), "{e}");
    assert!(crate::export_drawings_with(&d, &o, &[], count, crate::write_drawing).unwrap().is_empty());
    assert_eq!(bakes.get(), 0, "nothing is applied for drawings that are refused or for none");
}

/// The thread's time on the CPU in nanoseconds where Linux reports it, otherwise `None`.
fn thread_cpu_ns() -> Option<u64> {
    std::fs::read_to_string("/proc/thread-self/schedstat").ok()?.split_whitespace().next()?.parse().ok()
}

/// Time a Use Artboards export of eight artboards whose art has live effects, written drawing by
/// drawing with the effects applied for each (as before [`export_drawings`]) and with
/// [`export_drawings`], alternating, seven times each, and check that both write the same
/// drawings. Prints the median of each in milliseconds of the thread's CPU time (on Linux) and of
/// wall-clock time.
/// Run with `cargo test --release -p vectorcraft-cad --lib dxf_artboards_bake_perf -- --ignored --nocapture`.
#[test]
#[ignore = "manual timing probe; wall-clock performance depends on machine load"]
fn dxf_artboards_bake_perf() {
    const BOARDS: usize = 8;
    let mut d = Document::new(200.0 * BOARDS as f64, 200.0);
    let layer = d.layers[0].id;
    let effect = |id: &str, params: serde_json::Value| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let mut art = vec![];
    for i in 0..50 {
        let (x, y) = (f64::from(i % 10) * 5.0, f64::from(i / 10) * 5.0);
        art.push(Arc::new(path(&mut d, shapes::rectangle(Rect::new(x, y, x + 4.0, y + 4.0)), Paint::None, Paint::solid(Color::BLACK), 0.5)));
    }
    let mut cell = Node::group(d.alloc_id(), art);
    cell.appearance.effects.push(effect("distort.zigZag", serde_json::json!({"size": 1.0, "relative": false, "ridges": 4, "points": "smooth"})));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Cell".into(), art: Arc::new(cell) });
    for b in 0..BOARDS {
        let x0 = 200.0 * b as f64;
        for i in 0..250 {
            let (x, y) = (x0 + f64::from(i % 25) * 8.0, f64::from(i / 25) * 8.0);
            let mut n = path(&mut d, shapes::ellipse(Rect::new(x, y, x + 6.0, y + 6.0)), Paint::None, Paint::solid(Color::BLACK), 0.5);
            let params = serde_json::json!({"size": 1.0, "relative": false, "detail": 10.0, "points": "smooth", "seed": i});
            n.appearance.effects.push(effect("distort.roughen", params));
            d.insert(Some(layer), usize::MAX, n).unwrap();
        }
        for i in 0..20 {
            let xf = Affine::translate((x0 + f64::from(i % 5) * 40.0, 100.0 + f64::from(i / 5) * 25.0));
            let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Cell".into(), xf });
            d.insert(Some(layer), usize::MAX, instance).unwrap();
        }
    }
    let o = DxfOptions { unit: Unit::Points, ..DxfOptions::default() };
    let drawings: Vec<(Rect, bool)> = (0..BOARDS).map(|b| (Rect::new(200.0 * b as f64, 0.0, 200.0 * (b + 1) as f64, 200.0), true)).collect();
    let before = || drawings.iter().map(|&(region, crop)| export_baking_alone(&d, &DxfOptions { region, crop, ..o.clone() })).collect::<Vec<_>>();
    let after = || export_drawings(&d, &o, &drawings).unwrap();
    let time = |f: &dyn Fn() -> Vec<DxfOutput>| {
        let (cpu, wall) = (thread_cpu_ns(), std::time::Instant::now());
        let outs = f();
        let wall = wall.elapsed().as_secs_f64() * 1000.0;
        let cpu = cpu.zip(thread_cpu_ns()).map(|(a, b)| (b - a) as f64 / 1e6);
        (outs, cpu, wall)
    };
    let (mut runs_before, mut runs_after) = (vec![], vec![]);
    for _ in 0..7 {
        let (a, cpu_a, wall_a) = time(&before);
        let (b, cpu_b, wall_b) = time(&after);
        assert_eq!(a.len(), BOARDS);
        assert_eq!(a.iter().map(written).collect::<Vec<_>>(), b.iter().map(written).collect::<Vec<_>>(), "both write the same drawings");
        runs_before.push((cpu_a, wall_a));
        runs_after.push((cpu_b, wall_b));
    }
    let median = |runs: &[(Option<f64>, f64)], cpu: bool| {
        let mut v: Vec<f64> = runs.iter().filter_map(|r| if cpu { r.0 } else { Some(r.1) }).collect();
        v.sort_by(f64::total_cmp);
        v.get(v.len() / 2).copied()
    };
    for (name, runs) in [("drawing by drawing", &runs_before), ("export_drawings", &runs_after)] {
        println!(
            "{name}: {BOARDS} artboards, median CPU {:?} ms, median wall {:?} ms; runs (CPU ms, wall ms) {runs:?}",
            median(runs, true),
            median(runs, false)
        );
    }
}

/// A clipping frame exports like separate frame artwork followed by the glyph clip.
#[test]
fn review10_clip_frame_background_matches_separate_art() {
    for content in ["", "H"] {
        let d = doc_with(|d| {
            let mut t = TextObject::point(Point::ZERO, content, CharStyle::default());
            t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 90.0)) };
            t.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), Paint::solid(Color::rgb8(0, 0, 255)), 2.0)));
            let clip = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip)]);
            group.set_clips(true);
            vec![group]
        });
        let mut expected = d.clone();
        let group_id = expected.layers[0].children().unwrap()[0].id;
        let mut group = expected.node(group_id).unwrap().clone();
        let mut clip = (**group.children().unwrap().first().unwrap()).clone();
        let mut frame = clip.type_path_shape().unwrap();
        frame.id = expected.alloc_id();
        group.id = expected.alloc_id();
        let NodeKind::Text(t) = &mut clip.kind else { panic!("expected text") };
        t.type_path_paint = None;
        *group.children_mut().unwrap() = vec![Arc::new(clip)];
        *expected.node_mut(group_id).unwrap() = Node::group(group_id, vec![Arc::new(frame), Arc::new(group)]);
        for preserve in [Preserve::Appearance, Preserve::Editability] {
            let o = DxfOptions { preserve, ..opts(&d) };
            let out = export(&d, &o).unwrap();
            let reference = export(&expected, &o).unwrap();
            assert!(!entities(&reference).is_empty(), "frame artwork must export with empty text");
            assert_eq!(entities(&out), entities(&reference), "{content:?}, {preserve:?}");
        }
    }
}

/// A marked clipping path above the art it clips exports its fill below that art and its stroke
/// over it, as one below the art does.
#[test]
fn a_clipping_path_above_its_art_exports_the_same() {
    let (red, blue) = (Paint::solid(Color::rgb8(255, 0, 0)), Paint::solid(Color::rgb8(0, 0, 255)));
    let mut above = doc_with(|d| {
        let clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), Appearance::basic(red, blue, 2.0));
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(30.0, 30.0, 90.0, 90.0)), Appearance::default_art());
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(art)]);
        group.set_clips(true);
        vec![group]
    });
    above.put_clipping_paths(vectorcraft_doc::ClippingPathAt::Top);
    assert_eq!(above.layers[0].children().unwrap()[0].clipping_path_index(), Some(1));
    let mut below = above.clone();
    below.put_clipping_paths(vectorcraft_doc::ClippingPathAt::First);
    let of = |d: &Document| entities(&export(d, &opts(d)).unwrap());
    assert!(!of(&below).is_empty());
    assert_eq!(of(&above), of(&below));
}

/// A marked clipping path with a blue stroke lies above the red rectangle it clips, in a layer and in
/// a group. The rectangle crosses the region. When only the stroke of the path reaches the region, a
/// cropped drawing holds the stroke, without the rectangle and the note about clipping masks. It holds
/// all of them when the path reaches the region. A clipping path below the rectangle gives the same.
#[test]
fn crop_tests_a_clipping_path_above_its_art() {
    let (red, blue) = (Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
    for (right, reaches) in [(-3.0, false), (10.0, true)] {
        for layer in [true, false] {
            let case = format!("path to {right}, layer={layer}");
            let mut above = doc_with(|d| {
                let clip = path(d, shapes::rectangle(Rect::new(-60.0, 40.0, right, 60.0)), Paint::None, blue.clone(), 10.0);
                let member = path(d, shapes::rectangle(Rect::new(-60.0, 40.0, 60.0, 60.0)), red.clone(), Paint::None, 0.0);
                if layer {
                    vec![clip, member]
                } else {
                    vec![Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member)], clip: true })]
                }
            });
            if layer {
                let id = above.layers[0].id;
                clip_layer(&mut above, id);
            }
            above.put_clipping_paths(vectorcraft_doc::ClippingPathAt::Top);
            let top = &above.layers[0];
            let holder = if layer { top } else { &top.children().unwrap()[0] };
            assert_eq!(holder.clipping_path_index(), Some(1), "{case}");
            let mut below = above.clone();
            below.put_clipping_paths(vectorcraft_doc::ClippingPathAt::First);

            let out = export(&above, &DxfOptions { crop: true, ..opts(&above) }).unwrap();
            let colors: Vec<String> = entities(&out).iter().filter_map(|e| get(e, 420).map(|c| c.trim().to_string())).collect();
            assert!(colors.iter().any(|c| c == "255"), "{case}: {colors:?}");
            assert_eq!(colors.iter().any(|c| c == "16711680"), reaches, "{case}: {colors:?}");
            assert_eq!(out.warnings.iter().any(|w| w.contains("clipping masks")), reaches, "{case}: {:?}", out.warnings);
            let same = export(&below, &DxfOptions { crop: true, ..opts(&below) }).unwrap();
            assert_eq!((entities(&out), &out.warnings), (entities(&same), &same.warnings), "{case}");
        }
    }
}

/// Editable ordinary area text exports its frame once, including when the characters are empty.
#[test]
fn review11_editable_text_keeps_frame() {
    for content in ["", "Hi"] {
        let d = doc_with(|d| {
            let mut t = TextObject::point(Point::ZERO, content, CharStyle::default());
            t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 90.0)) };
            t.type_path_paint = Some(Box::new(Appearance::default_art()));
            vec![Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))]
        });
        let n = &d.layers[0].children().unwrap()[0];
        let expected = doc_with(|_| vec![n.type_path_shape().unwrap()]);
        let o = DxfOptions { preserve: Preserve::Editability, outline_text: false, ..opts(&d) };
        let out = entities(&export(&d, &o).unwrap());
        let reference = entities(&export(&expected, &o).unwrap());
        assert!(!reference.is_empty());
        assert_eq!(out.iter().filter(|e| kind(e) != "TEXT").cloned().collect::<Vec<_>>(), reference);
    }
}

#[test]
fn editable_dxf_reports_lobes_independently_of_stroke_extras() {
    use vectorcraft_doc::StrokeAlign;
    use vectorcraft_effects::stroke::with_trim_inner_lobes;

    for (svg, tight) in [("M60 30 C60 46.57 46.57 60 30 60", true), ("M60 30 L30 60", false)] {
        let d = doc_with(|d| {
            let p = PathData::from_bezpath(&craft_geom::BezPath::from_svg(svg).unwrap());
            let mut n = path(d, p, Paint::None, Paint::solid(Color::BLACK), 150.0);
            n.appearance.stroke_mut().unwrap().align = StrokeAlign::Inside;
            vec![n]
        });
        for (trim, alter_paths) in [(true, false), (false, false), (true, true)] {
            let o = DxfOptions { version: DxfVersion::R12, preserve: Preserve::Editability, alter_paths, ..opts(&d) };
            let out = with_trim_inner_lobes(trim, || export(&d, &o)).unwrap();
            let lines = entities(&out);
            let line = lines.iter().find(|e| kind(e) == "POLYLINE").expect("a polyline");
            assert_eq!(all(line, 40).iter().any(|w| *w > 0.0), !alter_paths, "{:?}", out.warnings);
            assert_eq!(out.warnings.iter().any(|w| w.contains("stroke alignment")), !alter_paths, "{:?}", out.warnings);
            assert_eq!(out.warnings.iter().any(|w| w.contains("paint the inner lobes")), tight && trim && !alter_paths, "{:?}", out.warnings);
        }
    }
}

#[test]
fn editable_dxf_checks_for_lobes_at_the_written_width() {
    use vectorcraft_doc::StrokeAlign;
    use vectorcraft_effects::stroke::with_trim_inner_lobes;

    let d = doc_with(|d| {
        let circle = shapes::ellipse(Rect::new(20.0, 20.0, 40.0, 40.0));
        let mut n = path(d, circle, Paint::None, Paint::solid(Color::BLACK), 15.0);
        n.appearance.stroke_mut().unwrap().align = StrokeAlign::Outside;
        vec![n]
    });
    let o = DxfOptions { version: DxfVersion::R12, preserve: Preserve::Editability, alter_paths: false, ..opts(&d) };
    let out = with_trim_inner_lobes(true, || export(&d, &o)).unwrap();
    assert!(out.warnings.iter().any(|w| w.contains("stroke alignment")), "{:?}", out.warnings);
    assert!(!out.warnings.iter().any(|w| w.contains("paint the inner lobes")), "{:?}", out.warnings);
}

#[test]
fn editable_dxf_lobe_warning_uses_the_version_line_width() {
    use vectorcraft_doc::StrokeAlign;
    use vectorcraft_effects::stroke::with_trim_inner_lobes;

    for (svg, r14_entity) in [("M60 30 C60 46.57 46.57 60 30 60", "ARC"), ("M60 5 L60 30 C60 46.57 46.57 60 30 60", "LWPOLYLINE")] {
        for align in [StrokeAlign::Center, StrokeAlign::Inside] {
            let d = doc_with(|d| {
                let p = PathData::from_bezpath(&craft_geom::BezPath::from_svg(svg).unwrap());
                let mut n = path(d, p, Paint::None, Paint::solid(Color::BLACK), 150.0);
                n.appearance.stroke_mut().unwrap().align = align;
                vec![n]
            });
            for (version, warns) in [(DxfVersion::R12, true), (DxfVersion::R14, r14_entity == "LWPOLYLINE"), (DxfVersion::R2000, false)] {
                let o = DxfOptions { version, preserve: Preserve::Editability, alter_paths: false, ..opts(&d) };
                let out = with_trim_inner_lobes(true, || export(&d, &o)).unwrap();
                if version == DxfVersion::R14 {
                    let entities = entities(&out);
                    assert_eq!(kind(&entities[0]), r14_entity);
                    if r14_entity == "LWPOLYLINE" {
                        assert!(all(&entities[0], 42).iter().any(|b| *b != 0.0));
                        assert!(all(&entities[0], 43).iter().any(|w| *w > 0.0));
                    }
                }
                assert_eq!(out.warnings.iter().any(|w| w.contains("paint the inner lobes")), warns, "{version:?}, {align:?}: {:?}", out.warnings);
            }
        }
    }
}

#[test]
fn editable_dxf_lobe_warning_uses_unscaled_lineweight_at_the_drawing_scale() {
    use vectorcraft_effects::stroke::with_trim_inner_lobes;

    let d = doc_with(|d| {
        let p = PathData::from_bezpath(&craft_geom::BezPath::from_svg("M60 30 C60 46.57 46.57 60 30 60").unwrap());
        vec![path(d, p, Paint::None, Paint::solid(Color::BLACK), 4.0)]
    });
    for (scale, warns) in [(0.02, true), (1.0, false)] {
        let o = DxfOptions {
            version: DxfVersion::R2000,
            preserve: Preserve::Editability,
            alter_paths: false,
            scale_lineweights: false,
            scale,
            ..opts(&d)
        };
        let out = with_trim_inner_lobes(true, || export(&d, &o)).unwrap();
        assert_eq!(out.warnings.iter().any(|w| w.contains("paint the inner lobes")), warns, "{scale}: {:?}", out.warnings);
    }
}

#[test]
fn editable_dxf_lobe_warning_uses_the_written_dash_phase() {
    use vectorcraft_effects::stroke::{centered_stroke_loses_inner_lobe, with_trim_inner_lobes};

    let d = doc_with(|d| {
        let bp = craft_geom::BezPath::from_svg("M60 5 L60 30 C60 46.57 46.57 60 30 60").unwrap();
        let mut n = path(d, PathData::from_bezpath(&bp), Paint::None, Paint::solid(Color::BLACK), 150.0);
        let st = n.appearance.stroke_mut().unwrap();
        st.dash = Some(Dash { pattern: vec![100.0, 200.0], offset: 100.0, align_corners: false });
        assert!(!centered_stroke_loses_inner_lobe(&bp, st, st.width));
        vec![n]
    });
    let o = DxfOptions { version: DxfVersion::R12, preserve: Preserve::Editability, alter_paths: false, ..opts(&d) };
    let out = with_trim_inner_lobes(true, || export(&d, &o)).unwrap();
    assert!(out.warnings.iter().any(|w| w.contains("paint the inner lobes")), "{:?}", out.warnings);
}

#[test]
fn editable_dxf_reports_lobes_on_a_turn_covered_by_an_arrowhead() {
    use vectorcraft_doc::{ArrowAlign, Arrowhead};
    use vectorcraft_effects::stroke::with_trim_inner_lobes;

    let d = doc_with(|d| {
        let p = PathData::from_bezpath(&craft_geom::BezPath::from_svg("M60 5 L60 60 C60 76.57 46.57 90 30 90").unwrap());
        let mut n = path(d, p, Paint::None, Paint::solid(Color::BLACK), 150.0);
        let st = n.appearance.stroke_mut().unwrap();
        st.end_arrow = Some(Arrowhead::Triangle);
        st.arrow_align = ArrowAlign::Tip;
        st.arrow_scale.1 = 25.0;
        vec![n]
    });
    let o = DxfOptions { version: DxfVersion::R12, preserve: Preserve::Editability, alter_paths: false, ..opts(&d) };
    let out = with_trim_inner_lobes(true, || export(&d, &o)).unwrap();
    assert!(out.warnings.iter().any(|w| w.contains("paint the inner lobes")), "{:?}", out.warnings);
}

/// An envelope around a stretched instance of a symbol whose gradient crosses its 9-slice guides is
/// written with as many hatches as one around the gradient's shape itself: DXF has no clipped cells.
#[test]
fn an_envelope_writes_9_sliced_art_once() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    use vectorcraft_doc::EnvelopeKind;
    let gradient = || {
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::rgb8(0, 0, 255))];
        Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))))
    };
    let hatches = |sliced: bool| {
        let mut d = doc_with(|d| {
            // The red rectangle gives the envelope its size.
            let all = shapes::rectangle(Rect::new(20.0, 40.0, 140.0, 80.0));
            let sized = path(d, all.clone(), Paint::solid(Color::rgb8(255, 0, 0)), Paint::None, 0.0);
            let art = if sliced {
                let xf = Affine::new([3.0, 0.0, 0.0, 1.0, 20.0, 40.0]);
                Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Panel".into(), xf })
            } else {
                path(d, all, gradient(), Paint::None, 0.0)
            };
            let kind = Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 });
            let content = vec![Arc::new(sized), Arc::new(art)];
            let frame = Box::new(Affine::IDENTITY);
            let envelope = NodeKind::Envelope { content, kind, frame, options: Default::default(), fidelity: 50.0, editing: false };
            vec![Node::new(d.alloc_id(), envelope)]
        });
        let art = path(&mut d, shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), gradient(), Paint::None, 0.0);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Panel".into(), art: Arc::new(art) });
        d.set_symbol_nine_slice("Panel", Some(Default::default()));
        kinds(&export(&d, &opts(&d)).unwrap()).iter().filter(|k| *k == "HATCH").count()
    };
    assert_eq!([hatches(false), hatches(true)], [2, 2]);
}

/// A file placed at half its size that holds a stretched instance of a symbol whose gradient crosses
/// its 9-slice guides is written with one hatch, as a file with the gradient's shape itself is.
#[test]
fn a_scaled_placed_file_writes_9_sliced_art_once() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let gradient = || {
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::rgb8(0, 0, 255))];
        Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))))
    };
    let hatches = |key: &str, sliced: bool| {
        let mut file = Document::new(200.0, 100.0);
        let square = path(&mut file, shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), gradient(), Paint::None, 0.0);
        file.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Panel".into(), art: Arc::new(square) });
        file.set_symbol_nine_slice("Panel", Some(Default::default()));
        let art = if sliced {
            let xf = Affine::new([3.0, 0.0, 0.0, 1.0, 20.0, 40.0]);
            Node::new(file.alloc_id(), NodeKind::SymbolInstance { symbol: "Panel".into(), xf })
        } else {
            path(&mut file, shapes::rectangle(Rect::new(20.0, 40.0, 140.0, 80.0)), gradient(), Paint::None, 0.0)
        };
        let art = Node::group(vectorcraft_doc::NodeId(0), vec![Arc::new(art)]);
        let placed = vectorcraft_doc::PlacedDocument {
            link: vectorcraft_doc::LinkInfo::new("panel.vectorcraft"),
            key: key.into(),
            bounding: false,
            page_box: Default::default(),
            width: 200.0,
            height: 100.0,
            xf: Affine::scale(0.5),
            placement: Default::default(),
        };
        let blob = ImageBlob::new("application/json", vec![48]);
        vectorcraft_doc::placed_document::prime(&placed, blob.bytes.clone(), (file, art, Rect::new(0.0, 0.0, 200.0, 100.0)));
        let d = doc_with(|d| {
            d.images.insert(placed.key.clone(), blob);
            vec![Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(placed)))]
        });
        kinds(&export(&d.with_placed_art(), &opts(&d)).unwrap()).iter().filter(|k| *k == "HATCH").count()
    };
    assert_eq!([hatches("dxf-placed-whole", false), hatches("dxf-placed-sliced", true)], [1, 1]);
}

/// The file of a CMYK image has the colors a fill of its inks has. An object that shows through
/// the image's own profile has a file of its own, and so has a drawing with another profile, whose
/// file would replace this one's in the same folder.
#[test]
fn cmyk_images_have_the_colors_the_canvas_shows() {
    use vectorcraft_color::cms;
    let fogra = cms::icc_bytes(cms::FOGRA51_CMYK).unwrap();
    let inks = vectorcraft_doc::cmyk::Inks::new(2, 2, [0, 204, 51, 0].repeat(4)).unwrap();
    let blob = ImageBlob::cmyk_tiff_with_icc(&inks, Some(&fogra)).unwrap();
    cms::with_active(Arc::new(cms::Cms::default()), || {
        let mut d = doc_with(|d| {
            [false, true]
                .map(|embedded| {
                    let im = ImageObject {
                        key: "pic".into(),
                        width: 2,
                        height: 2,
                        xf: Affine::scale(20.0),
                        link: None,
                        placement: Default::default(),
                        pixels: None,
                    };
                    let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
                    n.extras_mut().embedded_profile = embedded;
                    n
                })
                .into()
        });
        d.images.insert("pic".into(), blob);
        let out = export(&d, &opts(&d)).unwrap();
        assert_eq!(out.images.len(), 2);
        assert_ne!(out.images[0].name, out.images[1].name);
        let [own, others] = [1, 0].map(|i| craft_image_codecs::decode(&out.images[i].bytes).unwrap().to_rgba8());
        let fill = Color::cmyk(0.0, 0.8, 0.2, 0.0).to_rgba8(1.0);
        let near = |a: &[u8]| a.iter().zip(fill).all(|(a, b)| a.abs_diff(b) <= 2);
        assert!(near(&others[..4]), "{:?}, not {fill:?}", &others[..4]);
        assert!(!near(&own[..4]), "{:?}", &own[..4]);
        let other = cms::with_active(cms::for_document(None, Some(cms::FOGRA51_CMYK)), || export(&d, &opts(&d)).unwrap());
        assert_ne!(other.images[0].name, out.images[0].name);
        // The same export again gives the same names.
        assert_eq!(export(&d, &opts(&d)).unwrap().images[0].name, out.images[0].name);
    });
}
