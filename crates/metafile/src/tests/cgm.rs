//! Binary Computer Graphics Metafiles read from hand-built elements: the picture's frame and its
//! scale, lines, shapes, arcs, figures, markers, text, cell arrays and clips; elements written in
//! partitions; and files that aren't binary CGM, hold no picture, are cut short or hold more than
//! one picture.

use craft_geom::{Point, Rect};
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeKind};

use crate::{import_cgm, is_cgm};

/// Big-endian 16-bit words.
fn be(v: &[i16]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_be_bytes()).collect()
}

/// One element in the short form (or the long form past 30 bytes, in one partition), padded to
/// an even length.
fn el(class: u16, id: u16, data: &[u8]) -> Vec<u8> {
    let mut b = Vec::new();
    if data.len() < 31 {
        b.extend(((class << 12) | (id << 5) | data.len() as u16).to_be_bytes());
    } else {
        b.extend(((class << 12) | (id << 5) | 31).to_be_bytes());
        b.extend((data.len() as u16).to_be_bytes());
    }
    b.extend(data);
    if data.len() % 2 == 1 {
        b.push(0);
    }
    b
}

/// A string parameter.
fn s(text: &str) -> Vec<u8> {
    [vec![text.len() as u8], text.as_bytes().to_vec()].concat()
}

/// A metafile of one picture: `descriptor` after METAFILE VERSION, `picture` after BEGIN PICTURE
/// and `body` after BEGIN PICTURE BODY.
fn cgm(descriptor: &[Vec<u8>], picture: &[Vec<u8>], body: &[Vec<u8>]) -> Vec<u8> {
    let mut b = el(0, 1, &s("test"));
    b.extend(el(1, 1, &be(&[1])));
    descriptor.iter().for_each(|e| b.extend(e));
    b.extend(el(0, 3, &s("p1")));
    picture.iter().for_each(|e| b.extend(e));
    b.extend(el(0, 4, &[]));
    body.iter().for_each(|e| b.extend(e));
    b.extend(el(0, 5, &[]));
    b.extend(el(0, 2, &[]));
    b
}

/// A VDC extent of 1000 × 500 units: abstract, so 576 × 288 pt (0.576 pt a unit).
fn extent() -> Vec<u8> {
    el(2, 6, &be(&[0, 0, 1000, 500]))
}

/// Direct color selection: colors as 8-bit RGB.
fn direct() -> Vec<u8> {
    el(2, 2, &be(&[1]))
}

/// A VDC point (x, y) in points: y runs up from the bottom of the 1000 × 500 extent.
fn pt(x: f64, y: f64) -> Point {
    Point::new(x * 0.576, (500.0 - y) * 0.576)
}

fn all(d: &Document) -> Vec<Node> {
    let mut v = vec![];
    for l in &d.layers {
        for c in l.children().into_iter().flatten() {
            c.walk(&mut |n| v.push(n.clone()));
        }
    }
    v
}

fn paths(d: &Document) -> Vec<Node> {
    all(d).into_iter().filter(|n| matches!(n.kind, NodeKind::Path { clipping: false, .. })).collect()
}

fn near(a: Rect, b: Rect, tol: f64) -> bool {
    [(a.x0, b.x0), (a.y0, b.y0), (a.x1, b.x1), (a.y1, b.y1)].iter().all(|(x, y)| (x - y).abs() <= tol)
}

fn fill_rgb(n: &Node) -> Option<[u8; 3]> {
    n.appearance.items.iter().find_map(|i| match i {
        AppearanceItem::Fill(f) => f.paint.color().map(|c| {
            let [r, g, b, _] = c.to_rgba8(1.0);
            [r, g, b]
        }),
        _ => None,
    })
}

fn stroke(n: &Node) -> Option<([u8; 3], f64)> {
    n.appearance.items.iter().find_map(|i| match i {
        AppearanceItem::Stroke(s) => s.paint.color().map(|c| {
            let [r, g, b, _] = c.to_rgba8(1.0);
            ([r, g, b], s.width)
        }),
        _ => None,
    })
}

fn images(d: &Document) -> Vec<(Node, image::RgbaImage)> {
    all(d)
        .into_iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Image(im) => {
                let decoded = craft_image_codecs::decode(&d.images[&im.key].bytes).unwrap();
                Some((n.clone(), image::RgbaImage::from_raw(decoded.width(), decoded.height(), decoded.to_rgba8()).unwrap()))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn a_picture_opens_on_its_extent_with_the_first_corner_at_the_bottom_left() {
    let bytes = cgm(&[], &[extent(), direct()], &[el(5, 22, &be(&[1])), el(5, 23, &[255, 0, 0]), el(4, 11, &be(&[100, 100, 300, 200]))]);
    assert!(is_cgm(&bytes));
    let p = import_cgm(&bytes).unwrap();
    assert!(p.warnings.is_empty(), "{:?}", p.warnings);
    assert!(near(p.document.artboards[0].rect, Rect::new(0.0, 0.0, 576.0, 288.0), 1e-9));
    let v = paths(&p.document);
    assert_eq!(v.len(), 1, "{v:?}");
    assert_eq!(fill_rgb(&v[0]), Some([255, 0, 0]));
    assert!(v[0].appearance.stroke().is_none(), "edges are off by default");
    let b = v[0].geometric_bounds().unwrap();
    assert!(near(b, Rect::from_points(pt(100.0, 100.0), pt(300.0, 200.0)), 1e-4), "{b:?}");

    // An extent whose first corner is its top left turns the picture over: the same rectangle
    // is then as far from the top as it was from the bottom.
    let flipped = cgm(&[], &[el(2, 6, &be(&[0, 500, 1000, 0])), direct()], &[el(5, 22, &be(&[1])), el(4, 11, &be(&[100, 100, 300, 200]))]);
    let b = paths(&import_cgm(&flipped).unwrap().document)[0].geometric_bounds().unwrap();
    assert!(near(b, Rect::new(57.6, 57.6, 172.8, 115.2), 1e-4), "{b:?}");
}

#[test]
fn a_metric_picture_keeps_its_size() {
    // 0.1 mm a unit: 100 × 50 mm.
    let metric = el(2, 1, &[be(&[1]), 0.1f32.to_be_bytes().to_vec()].concat());
    let p = import_cgm(&cgm(&[], &[metric, extent()], &[el(4, 1, &be(&[0, 0, 1000, 500]))])).unwrap();
    let size = p.document.artboards[0].rect.size();
    let mm = 72.0 / 25.4;
    assert!((size.width - 100.0 * mm).abs() < 1e-3 && (size.height - 50.0 * mm).abs() < 1e-3, "{size:?}");
}

#[test]
fn lines_take_their_width_color_type_caps_and_joins() {
    let bytes = cgm(
        &[],
        // Widths in VDC units.
        &[extent(), el(2, 3, &be(&[0])), el(2, 17, &be(&[-1, 200, 1, 3]))],
        &[
            // Color 9 from the color table: green.
            el(5, 34, &[9, 0, 200, 0]),
            el(5, 4, &[9]),
            el(5, 3, &be(&[10])),
            el(5, 2, &be(&[2])),
            el(5, 37, &be(&[2, 2])),
            el(5, 38, &be(&[4])),
            el(4, 1, &be(&[0, 0, 500, 0, 500, 250])),
            // Default color index 1 (black), a disjoint polyline: two separate lines.
            el(5, 4, &[1]),
            el(5, 2, &be(&[1])),
            el(4, 2, &be(&[0, 400, 100, 400, 200, 400, 300, 400])),
            // Line type -1 as the picture defines it: 200 units, a quarter on and three off.
            el(5, 2, &be(&[-1])),
            el(4, 1, &be(&[0, 450, 1000, 450])),
        ],
    );
    let p = import_cgm(&bytes).unwrap();
    let v = paths(&p.document);
    assert_eq!(v.len(), 3, "{v:?}");
    let dash = v[2].appearance.stroke().unwrap().dash.clone().unwrap();
    assert!(dash.pattern.len() == 2 && (dash.pattern[0] - 28.8).abs() < 1e-3 && (dash.pattern[1] - 86.4).abs() < 1e-3, "{dash:?}");
    let (rgb, w) = stroke(&v[0]).unwrap();
    assert_eq!(rgb, [0, 200, 0]);
    assert!((w - 5.76).abs() < 1e-4, "{w}");
    let st = v[0].appearance.stroke().unwrap();
    assert!(st.dash.as_ref().is_some_and(|d| d.is_dashed()), "line type 2 is dashed");
    assert_eq!((st.cap, st.join), (vectorcraft_doc::LineCap::Butt, vectorcraft_doc::LineJoin::Bevel));
    let NodeKind::Path { path, .. } = &v[1].kind else { panic!("a path") };
    assert_eq!(path.subpaths.len(), 2);
    assert_eq!(stroke(&v[1]).unwrap().0, [0, 0, 0]);
}

#[test]
fn circles_ellipses_and_arcs_are_curves_in_their_place() {
    let bytes = cgm(
        &[],
        &[extent()],
        &[
            el(5, 22, &be(&[1])),
            // A circle of radius 100 at (500, 250).
            el(4, 12, &be(&[500, 250, 100])),
            // An ellipse 200 across and 50 high at (200, 100).
            el(4, 17, &be(&[200, 100, 300, 100, 200, 125])),
            // A half circle from (900, 250) through (800, 350) to (700, 250): the top half.
            el(4, 13, &be(&[900, 250, 800, 350, 700, 250])),
            // A quarter circle around (100, 400), from east to north, closed as a pie.
            el(4, 16, &be(&[100, 400, 1, 0, 0, 1, 50, 0])),
        ],
    );
    let p = import_cgm(&bytes).unwrap();
    assert!(p.warnings.is_empty(), "{:?}", p.warnings);
    let v = paths(&p.document);
    assert_eq!(v.len(), 4, "{v:?}");
    // Cubic Béziers stand in for the curves: within 0.03% of the radius.
    let tol = 0.05;
    assert!(near(v[0].geometric_bounds().unwrap(), Rect::from_points(pt(400.0, 150.0), pt(600.0, 350.0)), tol));
    assert!(near(v[1].geometric_bounds().unwrap(), Rect::from_points(pt(100.0, 75.0), pt(300.0, 125.0)), tol));
    assert!(near(v[2].geometric_bounds().unwrap(), Rect::from_points(pt(700.0, 250.0), pt(900.0, 350.0)), tol));
    assert!(v[2].appearance.fill().is_none(), "an open arc is stroked");
    assert!(near(v[3].geometric_bounds().unwrap(), Rect::from_points(pt(100.0, 400.0), pt(150.0, 450.0)), tol));
    assert!(fill_rgb(&v[3]).is_some(), "a closed arc is filled");
}

#[test]
fn edges_outline_shapes_and_polygon_sets_skip_their_hidden_edges() {
    let bytes = cgm(
        &[],
        &[extent(), direct()],
        &[
            el(5, 22, &be(&[1])),
            el(5, 30, &be(&[1])),
            el(5, 29, &[0, 0, 255]),
            // Two squares; the first one's left edge (from its last point) is hidden.
            el(4, 8, &be(&[0, 0, 1, 100, 0, 1, 100, 100, 1, 0, 100, 2, 200, 0, 1, 300, 0, 1, 300, 100, 1, 200, 100, 3])),
        ],
    );
    let p = import_cgm(&bytes).unwrap();
    let v = paths(&p.document);
    assert_eq!(v.len(), 2, "a fill and its edges: {v:?}");
    let NodeKind::Path { path, .. } = &v[0].kind else { panic!("a path") };
    assert_eq!(path.subpaths.len(), 2, "both squares fill");
    assert_eq!(stroke(&v[1]).unwrap().0, [0, 0, 255]);
    let NodeKind::Path { path, .. } = &v[1].kind else { panic!("a path") };
    // The first square's three visible edges are one open line, and the second square is one
    // closed outline.
    assert_eq!(path.subpaths.len(), 2, "one outline for each square");
    assert_eq!(path.subpaths.iter().filter(|s| s.closed).count(), 1, "{:?}", path.subpaths);
}

#[test]
fn a_figure_fills_its_lines_as_one_shape() {
    let bytes = cgm(
        &[],
        &[extent()],
        &[
            el(5, 22, &be(&[1])),
            el(0, 8, &[]),
            el(4, 1, &be(&[0, 0, 100, 0])),
            el(4, 15, &be(&[100, 50, 0, -1, 0, 1, 50])),
            el(4, 1, &be(&[100, 100, 0, 100])),
            el(0, 9, &[]),
        ],
    );
    let p = import_cgm(&bytes).unwrap();
    let v = paths(&p.document);
    assert_eq!(v.len(), 1, "{v:?}");
    assert!(fill_rgb(&v[0]).is_some() && v[0].appearance.stroke().is_none());
    let NodeKind::Path { path, .. } = &v[0].kind else { panic!("a path") };
    assert_eq!(path.subpaths.len(), 1);
    assert!(near(v[0].geometric_bounds().unwrap(), Rect::from_points(pt(0.0, 0.0), pt(150.0, 100.0)), 0.05));
}

#[test]
fn text_comes_in_as_point_type_at_its_character_height() {
    let bytes = cgm(
        &[el(1, 13, &[s("Times-Roman"), s("Helvetica-BoldOblique")].concat())],
        &[extent()],
        &[
            el(5, 10, &be(&[2])),
            el(5, 15, &be(&[70])),
            // Not final: the rest of the string follows in APPEND TEXT.
            el(4, 4, &[be(&[100, 200, 0]), s("Hel")].concat()),
            el(4, 6, &[be(&[1]), s("lo")].concat()),
            // Restricted text: its box is not applied, and a warning says so.
            el(4, 5, &[be(&[300, 70, 100, 50, 1]), s("Box")].concat()),
        ],
    );
    let p = import_cgm(&bytes).unwrap();
    assert_eq!(p.warnings, ["restricted text was set at its character height without fitting it to its box"]);
    let texts: Vec<_> = all(&p.document).into_iter().filter(|n| matches!(n.kind, NodeKind::Text(_))).collect();
    assert_eq!(texts.len(), 2);
    let NodeKind::Text(t) = &texts[0].kind else { panic!("text") };
    assert_eq!(t.plain_text(), "Hello");
    let st = &t.runs[0].style;
    assert_eq!((st.font_family.as_str(), st.font_style.as_str()), ("Helvetica", "Bold Italic"));
    // The character height (70 units, 40.32 pt) is the cap height: 0.7 of the size.
    assert!((st.size - 57.6).abs() < 1e-3, "{}", st.size);
    assert!((t.xf.translation().to_point() - pt(100.0, 200.0)).hypot() < 1e-3, "{:?}", t.xf);
}

#[test]
fn what_the_reader_left_out_or_set_differently_is_warned_about() {
    let bytes = cgm(
        &[],
        &[extent()],
        &[
            // Character spacing 0.5, then a rectangle with one corner and a circle without its radius.
            el(5, 13, &[0, 0, 0x80, 0]),
            el(4, 4, &[be(&[0, 0, 1]), s("spaced")].concat()),
            el(4, 11, &be(&[0, 0])),
            el(4, 12, &be(&[10, 10])),
            el(4, 11, &be(&[0, 0, 10, 10])),
        ],
    );
    let p = import_cgm(&bytes).unwrap();
    assert!(p.warnings.iter().any(|w| w == "character spacing was not applied"), "{:?}", p.warnings);
    assert!(p.warnings.iter().any(|w| w == "2 drawing elements cut short or describing no shape were left out"), "{:?}", p.warnings);
    assert_eq!(paths(&p.document).len(), 1);

    let bytes = cgm(&[], &[extent()], &[el(4, 11, &be(&[0, 0])), el(4, 11, &be(&[0, 0, 10, 10]))]);
    let p = import_cgm(&bytes).unwrap();
    assert_eq!(p.warnings, ["1 drawing element cut short or describing no shape was left out"]);

    // Continuous horizontal alignment before a text, and a marker type past cross before a marker.
    let bytes = cgm(
        &[],
        &[extent()],
        &[el(5, 18, &be(&[4, 0, 0, 0, 0, 0])), el(4, 4, &[be(&[100, 100, 1]), s("x")].concat()), el(5, 6, &be(&[6])), el(4, 3, &be(&[100, 100]))],
    );
    let p = import_cgm(&bytes).unwrap();
    assert!(p.warnings.iter().any(|w| w == "text with continuous alignment was aligned left or on its baseline"), "{:?}", p.warnings);
    let markers = "markers of types other than dot, plus, asterisk, circle and cross were drawn as plus signs";
    assert!(p.warnings.iter().any(|w| w == markers), "{:?}", p.warnings);
}

#[test]
fn cell_arrays_become_images_packed_or_run_length() {
    // 2 × 2 cells over (0, 0) to (200, 100), first row along the bottom: red, green, then blue,
    // white.
    let corners = be(&[0, 0, 200, 100, 200, 0]);
    let packed = [corners.clone(), be(&[2, 2, 8, 1]), vec![255, 0, 0, 0, 255, 0], vec![0, 0, 255, 255, 255, 255]].concat();
    // Runs: a count (16 bits) and a color.
    let run = |color: [u8; 3]| [be(&[1]), color.to_vec()].concat();
    let runs = [corners.clone(), be(&[2, 2, 8, 0]), run([255, 0, 0]), run([0, 255, 0]), run([0, 0, 255]), run([255, 255, 255])].concat();
    // 4-bit indexed cells: each row of two cells takes one byte and is padded to a word.
    let indexed = [corners, be(&[2, 2, 4, 1]), vec![0x23, 0, 0x41, 0]].concat();
    for data in [packed, runs] {
        let p = import_cgm(&cgm(&[], &[extent(), direct()], &[el(4, 9, &data)])).unwrap();
        assert!(p.warnings.is_empty(), "{:?}", p.warnings);
        let imgs = images(&p.document);
        assert_eq!(imgs.len(), 1);
        let (n, px) = &imgs[0];
        assert_eq!(px.dimensions(), (2, 2));
        assert_eq!(px.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(px.get_pixel(1, 0).0, [0, 255, 0, 255]);
        assert_eq!(px.get_pixel(0, 1).0, [0, 0, 255, 255]);
        // The first row is at the bottom of the picture: drawn upward from P.
        let b = n.geometric_bounds().unwrap();
        assert!(near(b, Rect::from_points(pt(0.0, 0.0), pt(200.0, 100.0)), 1e-3), "{b:?}");
    }
    // Indexed cells through the default color table.
    let p = import_cgm(&cgm(&[], &[extent()], &[el(4, 9, &indexed)])).unwrap();
    let px = &images(&p.document)[0].1;
    let row = |y| [px.get_pixel(0, y).0, px.get_pixel(1, y).0];
    assert_eq!(row(0), [[255, 0, 0, 255], [0, 255, 0, 255]]);
    assert_eq!(row(1), [[0, 0, 255, 255], [0, 0, 0, 255]]);
}

#[test]
fn markers_are_drawn_at_their_points() {
    let bytes = cgm(&[], &[extent()], &[el(5, 6, &be(&[4])), el(4, 3, &be(&[100, 100, 900, 400]))]);
    let v = paths(&import_cgm(&bytes).unwrap().document);
    assert_eq!(v.len(), 2);
    // A nominal marker is 1/100 of the longer side across: 5.76 pt.
    let b = v[1].geometric_bounds().unwrap();
    assert!((b.center() - pt(900.0, 400.0)).hypot() < 1e-3 && (b.width() - 5.76).abs() < 1e-2, "{b:?}");
}

#[test]
fn the_clip_rectangle_clips_what_follows() {
    let bytes = cgm(
        &[],
        &[extent()],
        &[el(5, 22, &be(&[1])), el(4, 11, &be(&[0, 0, 100, 100])), el(3, 5, &be(&[0, 0, 500, 250])), el(4, 11, &be(&[0, 0, 1000, 500]))],
    );
    let p = import_cgm(&bytes).unwrap();
    let layer = p.document.layers[0].children().unwrap();
    assert!(matches!(layer[0].kind, NodeKind::Path { .. }), "the picture's own extent clips nothing");
    let NodeKind::Group { children, clip: true } = &layer[1].kind else { panic!("a clipping group: {:?}", layer[1].kind) };
    assert!(near(children[0].geometric_bounds().unwrap(), Rect::from_points(pt(0.0, 0.0), pt(500.0, 250.0)), 1e-3));
    // With the clip indicator off, nothing is clipped.
    let off = [el(3, 5, &be(&[0, 0, 500, 250])), el(3, 6, &be(&[0])), el(5, 22, &be(&[1])), el(4, 11, &be(&[0, 0, 1000, 500]))];
    let off = cgm(&[], &[extent()], &off);
    let p = import_cgm(&off).unwrap();
    assert!(matches!(p.document.layers[0].children().unwrap()[0].kind, NodeKind::Path { .. }));
}

#[test]
fn precisions_real_coordinates_partitions_and_default_replacements() {
    // Real VDC (fixed point 16.16), a line width set in the metafile's defaults, and a polyline
    // in two partitions.
    let fixed = |v: f64| ((v * 65536.0) as i32).to_be_bytes().to_vec();
    let mdr = el(1, 12, &[el(2, 3, &be(&[0])), el(5, 3, &fixed(100.0))].concat());
    let real_extent = el(2, 6, &[fixed(0.0), fixed(0.0), fixed(1000.0), fixed(500.0)].concat());
    let points: Vec<u8> = [0.0, 0.0, 500.0, 0.0, 500.0, 250.0, 1000.0, 500.0].iter().flat_map(|v| fixed(*v)).collect();
    let mut body = vec![];
    body.extend(((4u16 << 12) | (1 << 5) | 31).to_be_bytes());
    body.extend((0x8000u16 | 16).to_be_bytes());
    body.extend(&points[..16]);
    body.extend(16u16.to_be_bytes());
    body.extend(&points[16..]);
    let bytes = cgm(&[el(1, 3, &be(&[1])), mdr], &[real_extent], &[body]);
    let p = import_cgm(&bytes).unwrap();
    assert!(p.warnings.is_empty(), "{:?}", p.warnings);
    let v = paths(&p.document);
    assert_eq!(v.len(), 1);
    assert!(near(v[0].geometric_bounds().unwrap(), Rect::new(0.0, 0.0, 576.0, 288.0), 1e-3));
    assert!((stroke(&v[0]).unwrap().1 - 57.6).abs() < 1e-3, "{:?}", stroke(&v[0]));
}

#[test]
fn files_that_are_not_binary_cgm_are_refused() {
    assert_eq!(import_cgm(b"").unwrap_err(), "not a CGM file");
    assert_eq!(import_cgm(&[0; 64]).unwrap_err(), "not a CGM file");
    assert!(!is_cgm(&[0; 64]));
    let clear = import_cgm(b"BEGMF 'drawing';\nmfversion 1;\n").unwrap_err();
    assert!(clear.contains("only binary CGM files"), "{clear}");
    // A metafile without a picture.
    let mut b = el(0, 1, &s("empty"));
    b.extend(el(1, 1, &be(&[1])));
    b.extend(el(0, 2, &[]));
    assert!(is_cgm(&b));
    assert_eq!(import_cgm(&b).unwrap_err(), "the CGM file holds no picture");
}

#[test]
fn a_picture_cut_short_keeps_what_came_before() {
    let full = cgm(&[], &[extent()], &[el(5, 22, &be(&[1])), el(4, 11, &be(&[0, 0, 100, 100])), el(4, 11, &be(&[200, 0, 300, 100]))]);
    // Cut inside the second rectangle.
    let cut = &full[..full.len() - 10];
    let p = import_cgm(cut).unwrap();
    assert_eq!(paths(&p.document).len(), 1);
    assert!(p.warnings.iter().any(|w| w.contains("cut short")), "{:?}", p.warnings);
}

/// When free memory is known, each 4 MiB chunk gets its own element budget.
#[cfg(not(target_family = "wasm"))]
#[test]
fn the_elements_of_a_picture_are_limited_for_each_chunk() {
    use crate::import::PICT_TRUNCATED;
    use vectorcraft_doc::source::with_free;

    let no_ops = vec![0; 2 * ((1 << 24) + 1)];
    let bytes = cgm(&[], &[extent()], &[el(5, 22, &be(&[1])), el(4, 11, &be(&[0, 0, 100, 100])), no_ops, el(4, 11, &be(&[200, 0, 300, 100]))]);

    let p = with_free(None, None, || import_cgm(&bytes)).unwrap();
    assert_eq!(paths(&p.document).len(), 1);
    assert!(p.warnings.iter().any(|w| w == PICT_TRUNCATED), "{:?}", p.warnings);
    let p = with_free(Some(u64::MAX), None, || import_cgm(&bytes)).unwrap();
    assert_eq!(paths(&p.document).len(), 2);
    assert!(!p.warnings.iter().any(|w| w == PICT_TRUNCATED), "{:?}", p.warnings);
}

#[test]
fn only_the_first_picture_is_read() {
    let mut b = cgm(&[], &[extent()], &[el(5, 22, &be(&[1])), el(4, 11, &be(&[0, 0, 100, 100]))]);
    // Drop END METAFILE and add a second picture.
    b.truncate(b.len() - 2);
    b.extend(el(0, 3, &s("p2")));
    b.extend(el(0, 4, &[]));
    b.extend(el(4, 11, &be(&[0, 0, 500, 500])));
    b.extend(el(0, 5, &[]));
    b.extend(el(0, 2, &[]));
    let p = import_cgm(&b).unwrap();
    assert_eq!(paths(&p.document).len(), 1);
    assert!(p.warnings.iter().any(|w| w.contains("only the first")), "{:?}", p.warnings);
}
