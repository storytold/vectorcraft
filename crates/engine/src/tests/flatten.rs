//! Object → Flatten Transparency (M3.91): atomic regions with the composited colours, rasterized
//! complex regions, the options and presets, undo and the look of the result.

use craft_geom::{BezPath, Point, Rect, Shape};
use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{AppearanceItem, Node, NodeKind};
use vectorcraft_render::{Rendered, Renderer};

use crate::tests_expand::{RANDOM_CASES, random_transforms};
use crate::tests_menucmds::{place_undecodable_png, warns_undecoded};
use crate::*;

/// Colours here go through the process-wide colour settings, which the colour management tests
/// change: one at a time with them.
fn settings_lock() -> std::sync::MutexGuard<'static, ()> {
    crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner())
}

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap()
}

/// An unstroked rectangle filled with `color`.
fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64, color: &str) -> u64 {
    let id = run(s, "shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h}))["id"].as_u64().unwrap();
    run(s, "paint.setFill", json!({"color": color, "ids": [id]}));
    run(s, "paint.setStroke", json!({"none": true, "ids": [id]}));
    id
}

fn node(s: &Session, id: u64) -> Node {
    s.doc().unwrap().doc.node(NodeId(id)).unwrap().clone()
}

fn exists(s: &Session, id: u64) -> bool {
    s.doc().unwrap().doc.node(NodeId(id)).is_some()
}

/// The document over white at 1 px per point.
fn picture(s: &Session) -> Rendered {
    Renderer::new().render_region(&s.doc().unwrap().doc, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true)
}

fn flatten(s: &mut Session, p: Value) -> (Vec<u64>, u64, u64) {
    let r = run(s, "object.flattenTransparency", p);
    let ids = r["ids"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
    (ids, r["vector"].as_u64().unwrap(), r["rasterized"].as_u64().unwrap())
}

fn outline(n: &Node) -> BezPath {
    match &n.kind {
        NodeKind::Path { path, .. } => path.to_bezpath(),
        NodeKind::Compound { children, .. } => children.iter().fold(BezPath::new(), |mut bp, c| {
            bp.extend(outline(c));
            bp
        }),
        _ => panic!("a region is a path: {}", n.kind_label()),
    }
}

/// The flat-colour regions in a flattened group.
fn regions(s: &Session, group: u64) -> Vec<Node> {
    let g = node(s, group);
    g.children().unwrap().iter().filter(|c| matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })).map(|c| (**c).clone()).collect()
}

/// A pixel centre well inside `n` (2 pt from its edges).
fn interior(n: &Node) -> Option<Point> {
    let bp = outline(n);
    let b = bp.bounding_box();
    let inside = |p: Point| [(0.0, 0.0), (2.0, 0.0), (-2.0, 0.0), (0.0, 2.0), (0.0, -2.0)].iter().all(|(dx, dy)| bp.winding(p + (*dx, *dy)) != 0);
    (b.y0.floor() as i32..b.y1.ceil() as i32)
        .flat_map(|y| (b.x0.floor() as i32..b.x1.ceil() as i32).map(move |x| Point::new(x as f64 + 0.5, y as f64 + 0.5)))
        .find(|p| inside(*p))
}

/// A region's colour over white, as 8-bit RGB.
fn shown(n: &Node) -> [u8; 3] {
    let AppearanceItem::Fill(f) = &n.appearance.items[0] else { panic!("a region has one fill") };
    let [r, g, b] = f.paint.color().unwrap().to_rgb();
    let a = n.opacity;
    let q = |v: f32| ((v * a + 1.0 - a) * 255.0).round() as u8;
    [q(r), q(g), q(b)]
}

fn pixel(img: &Rendered, p: Point) -> [u8; 3] {
    let [r, g, b, _] = img.pixel(p.x as u32, p.y as u32);
    [r, g, b]
}

/// Every region of `group` shows the colour `before` had inside it, within `tol`/255: 1 where the
/// renderer composites once, 2 where it rounds a group's 8-bit pixels again (the regions' own
/// colours are exact).
fn assert_regions_match(s: &Session, before: &Rendered, group: u64, tol: u8, what: &str) {
    let regions = regions(s, group);
    assert!(!regions.is_empty(), "{what}: no regions");
    for r in &regions {
        let Some(p) = interior(r) else { continue };
        let (want, got) = (pixel(before, p), shown(r));
        assert!(want.iter().zip(got).all(|(a, b)| a.abs_diff(b) <= tol), "{what}: at {p:?} the art showed {want:?}, the region has {got:?}");
    }
}

/// Share of pixels whose colour moved by more than 8/255.
fn changed(a: &Rendered, b: &Rendered) -> f64 {
    let n = a
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.pixels.as_chunks::<4>().0)
        .filter(|(p, q)| p.iter().zip(q.iter()).any(|(x, y)| x.abs_diff(*y) > 8))
        .count();
    n as f64 / (a.pixels.len() / 4) as f64
}

/// Our synthetic clipping type has a painted frame larger than its glyph and transparent art.
fn painted_type_clip(layer: bool) -> (Session, NodeId) {
    let mut s = session();
    let id =
        run(&mut s, "text.create", json!({"x": 20, "y": 20, "size": 48, "area": {"width": 160, "height": 120}, "text": "H"}))["id"].as_u64().unwrap();
    let root = s
        .edit("Clipping fixture", |d, _| {
            let mut text = d.node(NodeId(id)).unwrap().clone();
            let NodeKind::Text(t) = &mut text.kind else { panic!("text fixture") };
            for run in &mut t.runs {
                run.style.stroke = Paint::solid(Color::BLACK);
                run.style.stroke_width = 1.0;
            }
            t.type_path_paint = Some(Box::new(vectorcraft_doc::Appearance::basic(
                Paint::solid(Color::from_hex("#ff0000").unwrap()),
                Paint::solid(Color::from_hex("#00ff00").unwrap()),
                4.0,
            )));
            let mut art = Node::path(
                d.alloc_id(),
                craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)),
                vectorcraft_doc::Appearance::basic(Paint::solid(Color::from_hex("#0000ff").unwrap()), Paint::None, 0.0),
            );
            art.opacity = 0.5;
            let mut clip = if layer {
                Node::layer(d.alloc_id(), "Clipping type", vectorcraft_doc::LayerColor::Preset(0))
            } else {
                Node::group(d.alloc_id(), vec![])
            };
            *clip.children_mut().unwrap() = vec![Arc::new(text), Arc::new(art)];
            clip.set_clips(true);
            // Keep the clipping layer inside an object so the same traversal sees both kinds.
            let root = Node::group(d.alloc_id(), vec![Arc::new(clip)]);
            let id = root.id;
            *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = vec![Arc::new(root)];
            Ok(id)
        })
        .unwrap();
    (s, root)
}

fn assert_painted_type_clip(before: &Rendered, after: &Rendered) {
    let outside = before.pixel(140, 100);
    assert!(outside[0] > outside[2], "the frame paints outside the glyph without the clipped blue artwork");
    assert_eq!(after.pixel(140, 100), before.pixel(140, 100), "frame paint must not enlarge the glyph clip");
    let stroke = before.pixel(20, 100);
    assert!(stroke[1] > stroke[0] && stroke[1] > stroke[2], "the frame stroke paints outside the glyph");
    assert_eq!(after.pixel(20, 100), stroke, "retain the painted frame stroke");
    assert!(changed(before, after) < 0.02, "retain the glyph artwork and frame paint order");
}

#[test]
fn flatten_painted_type_clip_preserves_glyph_region() {
    let _settings = settings_lock();
    for layer in [false, true] {
        let (mut s, root) = painted_type_clip(layer);
        let before = picture(&s);
        let (_, vector, rasterized) = flatten(&mut s, json!({"ids": [root.0], "preset": "high"}));
        assert!(vector > 0 && rasterized == 0, "solid artwork stays vector");
        assert_painted_type_clip(&before, &picture(&s));
    }
}

#[test]
fn flatten_painted_type_clip_preserves_glyph_region_for_export() {
    let _settings = settings_lock();
    for layer in [false, true] {
        let (s, _) = painted_type_clip(layer);
        let before = picture(&s);
        let options = crate::cmd::FlattenOptions { no_transparency: Some(Default::default()), ..Default::default() };
        let doc = crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, &options).unwrap().unwrap();
        let after = Renderer::new().render_region(&doc, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
        assert_painted_type_clip(&before, &after);
    }
}

#[test]
fn two_half_transparent_rects_give_three_regions_with_their_pixels() {
    let _settings = settings_lock();
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#ff0000");
    let b = rect(&mut s, 60.0, 60.0, 100.0, 100.0, "#0000ff");
    run(&mut s, "transparency.set", json!({"ids": [a, b], "opacity": 50}));
    let before = picture(&s);
    let (ids, vector, rasterized) = flatten(&mut s, json!({"ids": [a, b]}));
    assert_eq!((ids.len(), vector, rasterized), (1, 3, 0));
    assert!(!exists(&s, a) && !exists(&s, b), "the objects are replaced");
    let rs = regions(&s, ids[0]);
    assert_eq!(rs.len(), 3);
    assert!(rs.iter().all(|r| r.opacity == 1.0 && r.has_default_transparency()), "regions are opaque");
    assert_regions_match(&s, &before, ids[0], 1, "50% rects");
    // Red alone over white is pink; blue over red over white is purple.
    let at = |p: Point| rs.iter().find(|r| outline(r).winding(p) != 0).map(shown).unwrap();
    assert_eq!(at(Point::new(30.0, 30.0)), [255, 128, 128]);
    // test-lint: allow all-unguarded a sampled color is a `[u8; 3]`, never empty
    assert!(at(Point::new(85.0, 85.0)).iter().zip([128, 64, 191]).all(|(x, y)| x.abs_diff(y) <= 1), "{:?}", at(Point::new(85.0, 85.0)));
    assert_eq!(s.doc().unwrap().selection.objects, vec![NodeId(ids[0])]);
}

#[test]
fn every_blend_mode_flattens_to_its_pixels() {
    let _settings = settings_lock();
    for mode in BlendMode::ALL {
        // Normal at full opacity is no transparency: nothing to flatten.
        for opacity in if mode == BlendMode::Normal { &[70][..] } else { &[100, 70][..] } {
            let mut s = session();
            let a = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#cc6633");
            let b = rect(&mut s, 60.0, 60.0, 100.0, 100.0, "#4d99e6");
            run(&mut s, "transparency.set", json!({"ids": [b], "blend": mode.label(), "opacity": opacity}));
            let before = picture(&s);
            let (ids, vector, _) = flatten(&mut s, json!({"ids": [a, b]}));
            assert_eq!(vector, 3, "{mode:?}");
            // The renderer rounds the blended source again before mixing it in by its opacity.
            assert_regions_match(&s, &before, ids[0], 2, &format!("{mode:?} at {opacity}%"));
            // The overlap is the reference formula's colour.
            let [r, g, b] = [0xcc, 0x66, 0x33].map(|v| v as f32 / 255.0);
            let src = [0x4d, 0x99, 0xe6].map(|v| v as f32 / 255.0);
            let want = vectorcraft_color::blend::composite(mode, [r, g, b, 1.0], [src[0], src[1], src[2], *opacity as f32 / 100.0]);
            let overlap = regions(&s, ids[0]).into_iter().find(|r| outline(r).winding(Point::new(85.0, 85.0)) != 0).unwrap();
            let got = shown(&overlap);
            assert!((0..3).all(|i| (want[i] * 255.0 - got[i] as f32).abs() <= 0.5 + 1e-3), "{mode:?} at {opacity}%: {got:?} vs {want:?}");
        }
    }
}

#[test]
fn groups_flatten_as_they_composite() {
    let _settings = settings_lock();
    type Setup = fn(&mut Session, u64, u64, u64);
    let cases: [(&str, Setup); 8] = [
        ("group with its own fill", |s, _, b, c| {
            run(s, "select.set", json!({"ids": [b, c]}));
            let g = run(s, "object.group", json!({}))["id"].clone();
            run(s, "appearance.addFill", json!({"ids": [g]}));
            run(s, "appearance.setItem", json!({"ids": [g], "index": 0, "color": "#ffff00", "opacity": 50, "blend": "Multiply"}));
        }),
        ("knockout shape", |s, _, b, c| {
            run(s, "transparency.set", json!({"ids": [b], "opacity": 50}));
            run(s, "transparency.set", json!({"ids": [c], "opacity": 40, "knockoutShape": true}));
            run(s, "select.set", json!({"ids": [b, c]}));
            run(s, "object.group", json!({}));
            run(s, "transparency.set", json!({"knockout": "on"}));
        }),
        ("knockout group", |s, _, b, c| {
            run(s, "transparency.set", json!({"ids": [b, c], "opacity": 50}));
            run(s, "select.set", json!({"ids": [b, c]}));
            run(s, "object.group", json!({}));
            run(s, "transparency.set", json!({"knockout": "on"}));
        }),
        ("non-isolated group with opacity", |s, _, b, c| {
            run(s, "transparency.set", json!({"ids": [c], "blend": "Multiply"}));
            run(s, "select.set", json!({"ids": [b, c]}));
            run(s, "object.group", json!({}));
            run(s, "transparency.set", json!({"opacity": 60}));
        }),
        ("isolated group", |s, _, b, c| {
            run(s, "transparency.set", json!({"ids": [c], "blend": "Difference"}));
            run(s, "select.set", json!({"ids": [b, c]}));
            run(s, "object.group", json!({}));
            run(s, "transparency.set", json!({"opacity": 80, "isolate": true}));
        }),
        ("blending group with blending content", |s, _, b, c| {
            run(s, "transparency.set", json!({"ids": [c], "blend": "Multiply"}));
            run(s, "select.set", json!({"ids": [b, c]}));
            run(s, "object.group", json!({}));
            run(s, "transparency.set", json!({"blend": "Screen", "opacity": 90}));
        }),
        ("non-isolated knockout group", |s, _, b, c| {
            run(s, "transparency.set", json!({"ids": [b], "opacity": 50}));
            run(s, "transparency.set", json!({"ids": [c], "blend": "Multiply", "opacity": 80}));
            run(s, "select.set", json!({"ids": [b, c]}));
            run(s, "object.group", json!({}));
            run(s, "transparency.set", json!({"knockout": "on"}));
        }),
        ("clip group", |s, _, b, c| {
            run(s, "transparency.set", json!({"ids": [b], "opacity": 50}));
            let e = run(s, "shape.ellipse", json!({"x": 40, "y": 40, "width": 120, "height": 120}))["id"].clone();
            run(s, "select.set", json!({"ids": [b, c, e]}));
            run(s, "object.clippingMask.make", json!({}));
        }),
    ];
    for (what, setup) in cases {
        let mut s = session();
        let a = rect(&mut s, 0.0, 80.0, 200.0, 40.0, "#33aa55");
        let b = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#e04020");
        let c = rect(&mut s, 60.0, 60.0, 100.0, 100.0, "#2060e0");
        setup(&mut s, a, b, c);
        let before = picture(&s);
        run(&mut s, "select.all", json!({}));
        let (ids, vector, rasterized) = flatten(&mut s, json!({}));
        assert!(ids.len() == 1 && vector >= 3 && rasterized == 0, "{what}: {ids:?} {vector} {rasterized}");
        assert_regions_match(&s, &before, ids[0], 2, what);
        assert!(changed(&before, &picture(&s)) < 0.02, "{what}: the look changed");
    }
}

/// A square under an opaque card leaves no outline in it: the card becomes the regions it becomes
/// without the square, and the page looks as before. Moved until it sticks out, the square shows.
#[test]
fn covered_art_does_not_divide_what_covers_it() {
    let _settings = settings_lock();
    for (under, vector) in [(None, 4), (Some(40.0), 4), (Some(10.0), 6)] {
        let mut s = session();
        rect(&mut s, 0.0, 0.0, 200.0, 200.0, "#fff5e8");
        if let Some(x) = under {
            rect(&mut s, x, 40.0, 20.0, 20.0, "#202020");
        }
        rect(&mut s, 20.0, 20.0, 100.0, 100.0, "#0c6b78");
        let glass = rect(&mut s, 90.0, 90.0, 80.0, 80.0, "#ff8000");
        run(&mut s, "transparency.set", json!({"ids": [glass], "opacity": 50}));
        let before = picture(&s);
        run(&mut s, "select.all", json!({}));
        let got = flatten(&mut s, json!({}));
        assert_eq!((got.1, got.2), (vector, 0), "square at {under:?}");
        assert!(changed(&before, &picture(&s)) < 0.005, "square at {under:?}: the look changed");
    }
}

#[test]
fn balance_trades_vector_regions_for_an_image() {
    let _settings = settings_lock();
    let setup = || {
        let mut s = session();
        let a = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#ff8000");
        let b = rect(&mut s, 60.0, 60.0, 100.0, 100.0, "#0080ff");
        run(&mut s, "transparency.set", json!({"ids": [b], "opacity": 50, "blend": "Multiply"}));
        (s, a, b)
    };
    let (mut s, a, b) = setup();
    assert_eq!(flatten(&mut s, json!({"ids": [a, b], "balance": 100})).1, 3);
    let (mut s, a, b) = setup();
    let before = picture(&s);
    let (ids, vector, rasterized) = flatten(&mut s, json!({"ids": [a, b], "balance": 0, "clipComplexRegions": true, "lineArtPpi": 144}));
    assert_eq!((vector, rasterized), (0, 1));
    let g = node(&s, ids[0]);
    let clip = &g.children().unwrap()[0];
    assert!(clip.clips(), "clipped to the regions");
    let NodeKind::Image(im) = &clip.children().unwrap()[1].kind else { panic!("an image") };
    assert!(im.width >= 300, "at the line art resolution: {}", im.width);
    assert!(changed(&before, &picture(&s)) < 0.02);
    // Unclipped, the image is a plain rectangle.
    let (mut s, a, b) = setup();
    let (ids, ..) = flatten(&mut s, json!({"ids": [a, b], "balance": 0, "clipComplexRegions": false}));
    assert!(matches!(node(&s, ids[0]).children().unwrap()[0].kind, NodeKind::Image(_)));
    assert!(changed(&before, &picture(&s)) < 0.02);
    // In between, a group splitting into more regions than the balance allows is rasterized.
    let (mut s, a, b) = setup();
    assert_eq!(flatten(&mut s, json!({"ids": [a, b], "balance": 5})).2, 1);
}

/// The balance's region limit, `10^(balance/20)` rounded down, is the most regions a group keeps.
#[test]
fn the_region_limit_is_the_most_regions_the_balance_keeps() {
    use crate::cmd::FlattenOptions;
    for balance in [0.0, 1.0, 5.0, 16.0, 17.0, 20.0, 40.0, 60.0, 75.0, 99.0, 99.99, 100.0] {
        for clip in [false, true] {
            let o = FlattenOptions::from_params(&json!({"balance": balance, "clipComplexRegions": clip})).unwrap();
            match o.region_limit() {
                Some(n) => {
                    assert!(!o.rasterize_all(n) && o.rasterize_all(n + 1), "balance {balance}: limit {n}");
                    assert!(!clip, "balance {balance}: a limit with Clip Complex Regions");
                }
                None => assert!(clip || balance <= 0.0 || balance >= 100.0, "balance {balance}: no limit"),
            }
        }
    }
}

/// A row of four half-transparent rectangles splits into 7 regions. Under the balance's region
/// limit (10), at it (7), just over it (6) and far over it (1), Flatten Transparency, the flattened
/// document and the EPS file come out as they do when every region is built.
#[test]
fn groups_over_the_region_limit_flatten_as_with_every_region_built() {
    use crate::cmd::FlattenOptions;
    use crate::cmd::flatten::{flatten_document, with_every_region as every};
    let _settings = settings_lock();
    let setup = || {
        let mut s = session();
        let ids: Vec<u64> = (0..4).map(|k| rect(&mut s, 10.0 + 30.0 * f64::from(k), 10.0, 40.0, 60.0, "#ff8000")).collect();
        run(&mut s, "transparency.set", json!({"ids": ids, "opacity": 50}));
        (s, ids)
    };
    let eps = |s: &mut Session, balance: u32| {
        let r = run(s, "document.exportEps", json!({"flattener": {"balance": balance}, "previewFormat": "none", "thumbnails": false}));
        let bytes = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
        String::from_utf8_lossy(&bytes).lines().filter(|l| !l.contains("CreationDate")).collect::<Vec<_>>().join("\n")
    };
    for (balance, vector, rasterized) in [(20, 7, 0), (17, 7, 0), (16, 0, 1), (5, 0, 1)] {
        let (mut s, _) = setup();
        let o = FlattenOptions::from_params(&json!({"balance": balance})).unwrap();
        let src = s.doc().unwrap().doc.clone();
        let flat = flatten_document(&src, &o).unwrap();
        assert!(flat == every(|| flatten_document(&src, &o).unwrap()), "balance {balance}: flattened document");
        assert_eq!(eps(&mut s, balance), every(|| eps(&mut s, balance)), "balance {balance}: EPS");
        let (mut s, ids) = setup();
        let got = flatten(&mut s, json!({"ids": ids, "balance": balance}));
        assert_eq!((got.1, got.2), (vector, rasterized), "balance {balance}");
        let (mut t, ids) = setup();
        let want = every(|| flatten(&mut t, json!({"ids": ids, "balance": balance})));
        assert_eq!(got, want, "balance {balance}");
        // The two documents were made apart, so their creation times can differ.
        let (a, b) = (&s.doc().unwrap().doc, &t.doc().unwrap().doc);
        assert!(a.layers == b.layers && a.images == b.images, "balance {balance}: Flatten Transparency");
    }
}

/// A red-to-blue gradient fill of `kind` on `id`.
fn red_to_blue(s: &mut Session, id: u64, kind: &str) {
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
    run(s, "paint.setFill", json!({"ids": [id], "gradient": {"kind": kind, "stops": stops}}));
}

/// The gradient paints of the regions in a flattened group.
fn region_gradients(s: &Session, group: u64) -> Vec<vectorcraft_color::GradientPaint> {
    regions(s, group)
        .iter()
        .filter_map(|n| match &n.appearance.items[0] {
            AppearanceItem::Fill(f) => match &f.paint {
                Paint::Gradient(g) => Some((**g).clone()),
                _ => None,
            },
            AppearanceItem::Stroke(_) => None,
        })
        .collect()
}

/// A conic gradient under a half-transparent object is rasterized; the flat areas stay vector.
#[test]
fn gradients_rasterize_and_flat_areas_stay_vector() {
    let _settings = settings_lock();
    for clip in [true, false] {
        let mut s = session();
        let g = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#000000");
        red_to_blue(&mut s, g, "conic");
        let t = rect(&mut s, 80.0, 80.0, 100.0, 100.0, "#20c040");
        run(&mut s, "transparency.set", json!({"ids": [t], "opacity": 50}));
        let before = picture(&s);
        let (ids, vector, rasterized) = flatten(&mut s, json!({"ids": [g, t], "preset": "high", "clipComplexRegions": clip}));
        assert_eq!(rasterized, 1, "clip {clip}");
        assert!(vector >= 1, "the green alone stays vector (clip {clip})");
        assert_regions_match(&s, &before, ids[0], 1, "gradient");
        assert!(changed(&before, &picture(&s)) < 0.02, "clip {clip}");
    }
}

/// A linear or radial gradient under a half-transparent object becomes regions of gradients: the
/// gradient alone, and its colors under the object, with no image, and the look stays.
#[test]
fn linear_and_radial_gradients_under_transparency_stay_gradients() {
    let _settings = settings_lock();
    for kind in ["linear", "radial"] {
        for clip in [true, false] {
            let mut s = session();
            let g = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#000000");
            red_to_blue(&mut s, g, kind);
            let t = rect(&mut s, 80.0, 80.0, 100.0, 100.0, "#20c040");
            run(&mut s, "transparency.set", json!({"ids": [t], "opacity": 50}));
            let before = picture(&s);
            let ((ids, vector, rasterized), preparations) = crate::cmd::flatten::with_source_preparations(|| {
                flatten(&mut s, json!({"ids": [g, t], "preset": "high", "clipComplexRegions": clip}))
            });
            assert_eq!(preparations, 1, "one source preparation shared by both gradient regions");
            assert_eq!((rasterized, vector), (0, 3), "{kind}, clip {clip}");
            let grads = region_gradients(&s, ids[0]);
            assert_eq!(grads.len(), 2, "{kind}, clip {clip}: the gradient alone and under the green");
            let want = if kind == "linear" { vectorcraft_color::GradientKind::Linear } else { vectorcraft_color::GradientKind::Radial };
            assert!(grads.iter().all(|p| p.gradient.kind == want), "{kind}");
            assert!(changed(&before, &picture(&s)) < 0.005, "{kind}, clip {clip}");
        }
    }
}

/// A gradient whose stop opacity changes along it gets stops added until the colors over white
/// stay within a level of the art's; one whose colors change too often to follow with 256 stops
/// is rasterized.
#[test]
fn a_gradient_with_changing_opacity_gets_the_stops_it_needs() {
    let _settings = settings_lock();
    let mut s = session();
    let g = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#000000");
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff", "opacity": 0}]);
    run(&mut s, "paint.setFill", json!({"ids": [g], "gradient": {"kind": "linear", "stops": stops}}));
    let before = picture(&s);
    let (ids, _, rasterized) = flatten(&mut s, json!({"ids": [g], "preset": "high"}));
    assert_eq!(rasterized, 0);
    let [grad] = &region_gradients(&s, ids[0])[..] else { panic!("one gradient region") };
    let n = grad.gradient.stops.len();
    assert!(n > 2 && n <= 256, "{n} stops");
    assert!(grad.gradient.stops.iter().all(|st| st.opacity >= 1.0), "opaque over white");
    assert!(changed(&before, &picture(&s)) < 0.005);
    // 200 stops that swap color and opacity at each: past 256 stops, it stays an image.
    let mut s = session();
    let g = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#000000");
    let stops: Vec<Value> = (0..200)
        .map(|k| json!({"offset": f64::from(k) / 199.0, "color": if k % 2 == 0 { "#ff0000" } else { "#0000ff" }, "opacity": if k % 2 == 0 { 100 } else { 0 }}))
        .collect();
    run(&mut s, "paint.setFill", json!({"ids": [g], "gradient": {"kind": "linear", "stops": stops}}));
    let (_, _, rasterized) = flatten(&mut s, json!({"ids": [g], "preset": "high"}));
    assert_eq!(rasterized, 1);
}

/// Over a gradient, art in a blend mode whose result bends sharply with the colors under it
/// (Difference, then Darken) leaves the gradient's regions rasterized; art in Multiply or Screen
/// composites smoothly, so its region becomes a gradient. Both keep their look.
#[test]
fn gradients_under_sharp_blend_modes_are_rasterized_and_under_multiply_stay_gradients() {
    let _settings = settings_lock();
    let setup = |modes: &[(&str, &str)]| {
        let mut s = session();
        let g = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#000000");
        let stops = json!([{"offset": 0, "color": "#000000"}, {"offset": 1, "color": "#ffffff"}]);
        run(&mut s, "paint.setFill", json!({"ids": [g], "gradient": {"kind": "linear", "stops": stops}}));
        let mut ids = vec![g];
        for (color, mode) in modes {
            let t = rect(&mut s, 10.0, 10.0, 180.0, 100.0, color);
            run(&mut s, "transparency.set", json!({"ids": [t], "blend": mode}));
            ids.push(t);
        }
        (s, ids)
    };
    let (mut s, ids) = setup(&[("#202020", "Difference"), ("#191919", "Darken")]);
    let before = picture(&s);
    let (_, vector, rasterized) = flatten(&mut s, json!({"ids": ids, "preset": "high"}));
    assert_eq!((vector, rasterized), (0, 1));
    assert!(changed(&before, &picture(&s)) < 0.02);
    for mode in ["Multiply", "Screen"] {
        let (mut s, ids) = setup(&[("#80c0ff", mode)]);
        let before = picture(&s);
        let (ids, vector, rasterized) = flatten(&mut s, json!({"ids": ids, "preset": "high"}));
        assert_eq!((vector, rasterized), (1, 0), "{mode}");
        assert_eq!(region_gradients(&s, ids[0]).len(), 1, "{mode}");
        assert!(changed(&before, &picture(&s)) < 0.005, "{mode}");
    }
}

#[test]
fn flattened_nearly_constant_gradients_keep_their_interior_color() {
    let _settings = settings_lock();
    let mut s = session();
    let g = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#ffffff");
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#fbffff", "opacity": 20}]);
    run(&mut s, "paint.setFill", json!({"ids": [g], "gradient": {"kind": "linear", "stops": stops}}));
    let (ids, _, rasterized) = flatten(&mut s, json!({"ids": [g], "preset": "high"}));
    assert_eq!(rasterized, 0);
    let paints = region_gradients(&s, ids[0]);
    assert!(!paints.is_empty(), "the interior differs from the first stop by more than the flattening tolerance");
    let ramp = vectorcraft_color::gradient::Ramp::new(&paints[0].gradient, &Color::to_rgb);
    let got = ramp.at(0.5)[0];
    let want = 1.0 - (1.0 - (1.0 + 251.0 / 255.0) / 2.0) * 0.6;
    assert!((got - want).abs() <= 1.0 / 255.0, "red {got}, expected {want}");
}

#[test]
fn flattened_knockout_gradients_match_the_rendered_backdrop() {
    let _settings = settings_lock();
    let mut s = session();
    let blue = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#0000ff");
    let g = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#ff0000");
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#ff0000", "opacity": 0}]);
    run(&mut s, "paint.setFill", json!({"ids": [g], "gradient": {"kind": "linear", "stops": stops}}));
    run(&mut s, "transparency.set", json!({"ids": [g], "blend": "Multiply"}));
    let group = run(&mut s, "object.group", json!({"ids": [g]}))["id"].as_u64().unwrap();
    run(&mut s, "transparency.set", json!({"ids": [group], "knockout": "on"}));
    let before = picture(&s);
    let (_, _, rasterized) = flatten(&mut s, json!({"ids": [blue, group], "preset": "high"}));
    assert_eq!(rasterized, 0);
    let after = picture(&s);
    for x in [55.0, 100.0, 145.0] {
        let p = Point::new(x, 60.0);
        let (want, got) = (pixel(&before, p), pixel(&after, p));
        let error = want.into_iter().zip(got).map(|(a, b)| a.abs_diff(b)).max().unwrap();
        assert!(error <= 3, "{p:?}: {got:?}, expected {want:?}");
    }
}

#[test]
fn flattened_gradients_ignore_disjoint_and_covered_sharp_blends() {
    let _settings = settings_lock();
    for covered in [false, true] {
        let mut s = session();
        let sharp = rect(&mut s, if covered { 10.0 } else { 130.0 }, 10.0, 60.0, 100.0, "#202020");
        run(&mut s, "transparency.set", json!({"ids": [sharp], "blend": "Difference"}));
        let g = rect(&mut s, 10.0, 10.0, 60.0, 100.0, "#ff0000");
        red_to_blue(&mut s, g, "linear");
        let group = run(&mut s, "object.group", json!({"ids": [sharp, g]}))["id"].as_u64().unwrap();
        run(&mut s, "transparency.set", json!({"ids": [group], "opacity": 50}));
        let before = picture(&s);
        let (ids, _, rasterized) = flatten(&mut s, json!({"ids": [group], "preset": "high"}));
        assert_eq!(rasterized, 0, "covered {covered}");
        assert!(!region_gradients(&s, ids[0]).is_empty(), "covered {covered}");
        assert!(changed(&before, &picture(&s)) < 0.005, "covered {covered}");
    }
}

/// Two linear gradient fills on a half-transparent object stay rasterized.
#[test]
fn two_gradient_fills_on_a_transparent_object_stay_rasterized() {
    let _settings = settings_lock();
    let mut s = session();
    let g = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#000000");
    red_to_blue(&mut s, g, "linear");
    run(&mut s, "appearance.addFill", json!({"ids": [g]}));
    run(&mut s, "transparency.set", json!({"ids": [g], "opacity": 50}));
    let (_, _, rasterized) = flatten(&mut s, json!({"ids": [g], "preset": "high"}));
    assert_eq!(rasterized, 1);
}

/// A gradient placed inside its rectangle, with two stops at each end: past each end of its vector
/// the rectangle keeps showing what it showed there.
#[test]
fn a_flattened_gradient_keeps_the_outer_stops_of_its_hard_ends() {
    let _settings = settings_lock();
    let mut s = session();
    let g = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#000000");
    let stops = json!([
        {"offset": 0, "color": "#ffff00"},
        {"offset": 0, "color": "#ff0000"},
        {"offset": 1, "color": "#0000ff", "opacity": 50},
        {"offset": 1, "color": "#00ff00"}
    ]);
    run(&mut s, "paint.setFill", json!({"ids": [g], "gradient": {"kind": "linear", "stops": stops}}));
    run(&mut s, "paint.setGradientGeom", json!({"ids": [g], "start": [60, 50], "end": [140, 50]}));
    let before = picture(&s);
    let (_, _, rasterized) = flatten(&mut s, json!({"ids": [g], "preset": "high"}));
    assert_eq!(rasterized, 1, "hard endpoint padding stays in the image");
    let after = picture(&s);
    for x in [20, 180] {
        let (a, b) = (pixel(&before, Point::new(f64::from(x), 60.0)), pixel(&after, Point::new(f64::from(x), 60.0)));
        let off = a.iter().zip(b).map(|(a, b)| a.abs_diff(b)).fold(0, u8::max);
        assert!(off <= 2, "at x {x}: {a:?} before, {b:?} after");
    }
    assert!(changed(&before, &after) < 0.005);
}

/// In a CMYK document, a gradient under a half-transparent object becomes gradients of CMYK stops;
/// a black-only gradient stays black only.
#[test]
fn a_cmyk_document_s_flattened_gradient_has_cmyk_stops() {
    let _settings = settings_lock();
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"}));
    let g = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#000000");
    red_to_blue(&mut s, g, "linear");
    let t = rect(&mut s, 80.0, 80.0, 100.0, 100.0, "#20c040");
    run(&mut s, "transparency.set", json!({"ids": [t], "opacity": 50}));
    let before = picture(&s);
    let (ids, _, rasterized) = flatten(&mut s, json!({"ids": [g, t], "preset": "high"}));
    assert_eq!(rasterized, 0);
    let grads = region_gradients(&s, ids[0]);
    assert!(!grads.is_empty());
    assert!(grads.iter().flat_map(|g| &g.gradient.stops).all(|st| matches!(st.color, Color::Cmyk { .. })));
    assert!(changed(&before, &picture(&s)) < 0.01);
    // Black ink from 0% to 100% at half opacity: every stop is black ink alone, also around a
    // midpoint moved off center.
    for midpoint in [0.5, 0.25] {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"}));
        let g = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#000000");
        let (white, black) = (json!({"c": 0, "m": 0, "y": 0, "k": 0}), json!({"c": 0, "m": 0, "y": 0, "k": 100}));
        let stops = json!([{"offset": 0, "midpoint": midpoint, "color": white}, {"offset": 1, "color": black}]);
        run(&mut s, "paint.setFill", json!({"ids": [g], "gradient": {"kind": "linear", "stops": stops}}));
        run(&mut s, "transparency.set", json!({"ids": [g], "opacity": 50}));
        let (ids, _, rasterized) = flatten(&mut s, json!({"ids": [g], "preset": "high"}));
        assert_eq!(rasterized, 0);
        let [grad] = &region_gradients(&s, ids[0])[..] else { panic!("one gradient region") };
        assert!(!grad.gradient.stops.is_empty());
        let (mut smallest, mut largest) = (f32::INFINITY, f32::NEG_INFINITY);
        for st in &grad.gradient.stops {
            let Color::Cmyk { c, m, y, k } = st.color else { panic!("a CMYK stop: {:?}", st.color) };
            assert!(c.max(m).max(y) < 1e-3 && k <= 0.5 + 1e-3, "midpoint {midpoint}: {:?}", st.color);
            smallest = smallest.min(k);
            largest = largest.max(k);
        }
        assert!(largest >= 0.45, "largest K: {largest}");
        assert!(smallest <= 0.05, "smallest K: {smallest}");
    }
}

/// A rasterized area is stored as a PNG written with fast compression: its zlib header (RFC 1950)
/// gives compression level 0, the fastest.
#[test]
fn rasterized_areas_are_png_with_fast_compression() {
    let _settings = settings_lock();
    let mut s = session();
    let g = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#000000");
    red_to_blue(&mut s, g, "conic");
    run(&mut s, "transparency.set", json!({"ids": [g], "opacity": 40}));
    let (ids, _, rasterized) = flatten(&mut s, json!({"ids": [g], "preset": "high"}));
    assert_eq!(rasterized, 1);
    let mut keys = vec![];
    node(&s, ids[0]).walk(&mut |c| {
        if let NodeKind::Image(im) = &c.kind {
            keys.push(im.key.clone());
        }
    });
    let [key] = &keys[..] else { panic!("one image: {keys:?}") };
    let png = &s.doc().unwrap().doc.images[key].bytes;
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"), "a PNG");
    let mut at = 8;
    let level = loop {
        let (Some(len), Some(kind)) = (png.get(at..at + 4), png.get(at + 4..at + 8)) else { panic!("a PNG with image data") };
        if kind == b"IDAT" {
            break png[at + 9] >> 6;
        }
        at += 12 + u32::from_be_bytes(len.try_into().unwrap()) as usize;
    };
    assert_eq!(level, 0, "zlib FLEVEL of the stored PNG");
}

#[test]
fn a_long_rasterized_area_is_placed_whole() {
    let _settings = settings_lock();
    let mut s = session();
    // 5569 pt long: more than the renderer's 32,768 pixels a side at the 64 Mpx limit's scale.
    let g = rect(&mut s, 10.0, 10.0, 100.0, 5569.0, "#000000");
    red_to_blue(&mut s, g, "conic");
    run(&mut s, "transparency.set", json!({"ids": [g], "opacity": 40}));
    let (ids, _, rasterized) = flatten(&mut s, json!({"ids": [g], "lineArtPpi": 1200, "gradientPpi": 1200}));
    assert_eq!(rasterized, 1);
    let mut placed = vec![];
    node(&s, ids[0]).walk(&mut |c| {
        if let NodeKind::Image(im) = &c.kind {
            placed.push((im.height, im.xf.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(im.width), f64::from(im.height)))));
        }
    });
    let [(height, b)] = placed[..] else { panic!("one image: {placed:?}") };
    assert!(height <= vectorcraft_render::MAX_RASTER_SIDE, "{height} pixels");
    assert!(b.y0 <= 10.0 && b.y1 >= 5579.0, "the image covers the strip: {b:?}");
}

#[test]
fn flatten_says_when_an_image_could_not_be_decoded() {
    let _settings = settings_lock();
    let mut s = session();
    let cut = place_undecodable_png(&mut s).0;
    let t = rect(&mut s, 60.0, 60.0, 100.0, 100.0, "#20c040");
    run(&mut s, "transparency.set", json!({"ids": [t], "opacity": 50}));
    let r = run(&mut s, "object.flattenTransparency", json!({"ids": [cut, t]}));
    assert!(warns_undecoded(&r), "{r}");
    assert_eq!(r["rasterized"], 1, "the image area is still flattened: {r}");
}

#[test]
fn flatten_is_one_undo_step() {
    let _settings = settings_lock();
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#ff0000");
    let b = rect(&mut s, 60.0, 60.0, 100.0, 100.0, "#0000ff");
    run(&mut s, "transparency.set", json!({"ids": [b], "opacity": 50}));
    let steps = s.doc().unwrap().history.undo.len();
    let doc = s.doc().unwrap().doc.clone();
    flatten(&mut s, json!({"ids": [a, b]}));
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
    assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Flatten Transparency");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().doc.layers, doc.layers);
    run(&mut s, "edit.redo", json!({}));
    assert!(!exists(&s, a));
}

/// Flattening a document for export in which two objects have the same id (a damaged file)
/// removes both objects and puts one group in their place.
#[test]
fn flattening_objects_that_share_an_id_removes_both() {
    let _settings = settings_lock();
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#ff0000");
    let b = rect(&mut s, 60.0, 60.0, 100.0, 100.0, "#0000ff");
    run(&mut s, "transparency.set", json!({"ids": [a, b], "opacity": 50}));
    let mut doc = (*s.doc().unwrap().doc).clone();
    doc.node_mut(NodeId(b)).unwrap().id = NodeId(a);
    let flat = crate::cmd::flatten::flatten_document(&doc, &crate::cmd::FlattenOptions::default()).unwrap().unwrap();
    let art = flat.layers[0].children().unwrap();
    assert_eq!(art.len(), 1, "one group where the two objects were");
    assert!(matches!(art[0].kind, NodeKind::Group { .. }) && art[0].id != NodeId(a));
}

/// A blurred fill draws nothing while it is hidden: the see-through art over its object still
/// flattens to vector regions, and an object its blur would reach when shown is left alone.
#[test]
fn a_hidden_blurred_fill_is_not_rasterized_and_reaches_nothing() {
    let _settings = settings_lock();
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 60.0, 60.0, "#ff0000");
    let b = rect(&mut s, 40.0, 40.0, 60.0, 60.0, "#0000ff");
    run(&mut s, "transparency.set", json!({"ids": [b], "opacity": 50}));
    let near = rect(&mut s, 105.0, 10.0, 20.0, 20.0, "#00ff00");
    run(&mut s, "appearance.addFill", json!({"ids": [b]}));
    let row = node(&s, b).appearance.items.len() - 1;
    run(&mut s, "effect.apply", json!({"ids": [b], "item": row, "effect": "blur.gaussian", "params": {"radius": 10}}));
    run(&mut s, "appearance.setItem", json!({"ids": [b], "index": row, "visible": false}));
    let (_, vector, rasterized) = flatten(&mut s, json!({"ids": [a, b, near]}));
    assert_eq!((vector, rasterized), (3, 0));
    assert!(exists(&s, near), "the opaque object beside it stays");
}

/// In a file without transparency, art that only the fill of its group or layer paints is still
/// drawn when a see-through object elsewhere is flattened.
#[test]
fn a_file_without_transparency_keeps_the_fill_of_a_group_or_layer() {
    let _settings = settings_lock();
    for by_layer in [false, true] {
        let mut s = session();
        let id = rect(&mut s, 20.0, 20.0, 40.0, 40.0, "#00ff00");
        let half = rect(&mut s, 120.0, 120.0, 40.0, 40.0, "#ff0000");
        run(&mut s, "transparency.set", json!({"ids": [half], "opacity": 50}));
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let group = doc.alloc_id();
        let member = doc.node_mut(NodeId(id)).unwrap();
        member.appearance = Default::default();
        let member = std::sync::Arc::new(member.clone());
        *doc.node_mut(NodeId(id)).unwrap() = Node::group(group, vec![member]);
        let owner = if by_layer { doc.layers[0].id } else { group };
        let blue = Paint::solid(Color::rgb8(0, 0, 255));
        doc.node_mut(owner).unwrap().appearance = vectorcraft_doc::Appearance::basic(blue, Paint::None, 0.0).into();
        let o = crate::cmd::FlattenOptions { no_transparency: Some(Default::default()), ..Default::default() };
        let flat = crate::cmd::flatten::flatten_document(doc, &o).unwrap().unwrap();
        let flat = Renderer::new().render_region(&flat, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
        let shown = pixel(&flat, Point::new(40.5, 40.5));
        assert!(shown[0] <= 2 && shown[1] <= 2 && shown[2] >= 253, "layer {by_layer}: the fill draws {shown:?}");
    }
}

/// A see-through object in a layer with a fill of its own is flattened with the art that it reaches.
/// Type of that layer beside it stays type, painted by the fill of the layer.
#[test]
fn a_see_through_object_leaves_the_type_beside_it_in_a_painted_layer() {
    let _settings = settings_lock();
    for over_type in [false, true] {
        let mut s = session();
        run(&mut s, "text.create", json!({"x": 10, "y": 150, "text": "Hi", "size": 24}));
        let half = rect(&mut s, if over_type { 5.0 } else { 120.0 }, if over_type { 120.0 } else { 20.0 }, 50.0, 50.0, "#ff0000");
        run(&mut s, "transparency.set", json!({"ids": [half], "opacity": 50}));
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut fill = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb8(0, 0, 255)), Paint::None, 0.0);
        fill.set_contents_at(1);
        let layer = doc.layers[0].id;
        doc.node_mut(layer).unwrap().appearance = fill.into();
        let flat = crate::cmd::flatten::flatten_document(doc, &Default::default()).unwrap().unwrap();
        assert!(!flat.layers.iter().any(|l| l.shows_transparency()), "over type {over_type}: the object is flattened");
        assert_eq!(flat.any_node(|n| matches!(n.kind, NodeKind::Text(_))), !over_type, "over type {over_type}");
        let painted = flat.any_node(|n| {
            matches!(n.kind, NodeKind::Group { .. })
                && n.children().is_some_and(|c| c.iter().any(|c| matches!(c.kind, NodeKind::Text(_))))
                && n.appearance.fill().is_some()
        });
        assert_eq!(painted, !over_type, "over type {over_type}: the fill of the layer paints the type");
    }
}

/// Moves the objects `ids` into a new layer above the others. → that layer's id.
fn move_to_layer_above(s: &mut Session, ids: &[u64]) -> NodeId {
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let mut above = Node::layer(doc.alloc_id(), "Above", vectorcraft_doc::LayerColor::Preset(1));
    let art = ids.iter().map(|&id| doc.remove(NodeId(id)).unwrap()).collect();
    *above.children_mut().unwrap() = art;
    let id = above.id;
    doc.layers.push(std::sync::Arc::new(above));
    id
}

/// A flattened document shows a layer at the top of the document with the layer's own opacity, blend
/// mode, opacity mask, isolated blending, knockout group, effects, fill and clipping mask, over the
/// art of the layer below.
#[test]
fn a_flattened_document_shows_a_top_layer_with_its_own_transparency() {
    use vectorcraft_color::BlendMode;
    use vectorcraft_doc::{Appearance, Effect, Knockout, OpacityMask};
    let _settings = settings_lock();
    for kind in ["opacity", "blend", "mask", "isolate", "isolated symbol", "knockout", "effect", "fill", "clip", "sublayer"] {
        let mut s = session();
        rect(&mut s, 10.0, 10.0, 180.0, 180.0, "#0080ff");
        let red = rect(&mut s, 40.0, 40.0, 80.0, 80.0, "#ff0000");
        let green = rect(&mut s, 80.0, 80.0, 80.0, 80.0, "#20a040");
        let white = rect(&mut s, 60.0, 60.0, 90.0, 90.0, "#ffffff");
        let layer = move_to_layer_above(&mut s, &[red, green]);
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut window = std::sync::Arc::unwrap_or_clone(doc.remove(NodeId(white)).unwrap());
        match kind {
            "isolate" => doc.node_mut(NodeId(red)).unwrap().blend = BlendMode::Multiply,
            // The blend mode is in the symbol's art, not on the instance.
            "isolated symbol" => {
                let mut art = doc.node(NodeId(red)).unwrap().clone();
                art.id = doc.alloc_id();
                art.blend = BlendMode::Multiply;
                doc.symbols.push(vectorcraft_doc::Symbol { name: "Shade".into(), art: std::sync::Arc::new(art), dynamic: false });
                *doc.node_mut(NodeId(red)).unwrap() =
                    Node::new(NodeId(red), NodeKind::SymbolInstance { symbol: "Shade".into(), xf: Default::default() });
            }
            "knockout" => [red, green].into_iter().for_each(|id| doc.node_mut(NodeId(id)).unwrap().opacity = 0.5),
            _ => {}
        }
        let inner = doc.alloc_id();
        let above = doc.node_mut(layer).unwrap();
        match kind {
            "blend" => above.blend = BlendMode::Multiply,
            "mask" => above.extras_mut().mask = Some(Box::new(OpacityMask::new(window, true))),
            "isolate" | "isolated symbol" => above.isolate = true,
            "knockout" => above.knockout = Knockout::On,
            "effect" => {
                let params = json!({"x": 20, "y": 20, "blur": 0});
                above.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params, visible: true });
            }
            "fill" => {
                above.appearance = Appearance::basic(Paint::solid(Color::rgb8(255, 221, 0)), Paint::None, 0.0).into();
                above.opacity = 0.5;
            }
            "clip" => {
                window.set_clipping_path(true);
                above.children_mut().unwrap().insert(0, std::sync::Arc::new(window));
                above.set_clips(true);
                above.opacity = 0.5;
            }
            "sublayer" => {
                let mut sublayer = Node::layer(inner, "Inner", vectorcraft_doc::LayerColor::Preset(2));
                std::mem::swap(sublayer.children_mut().unwrap(), above.children_mut().unwrap());
                above.children_mut().unwrap().push(std::sync::Arc::new(sublayer));
                above.opacity = 0.5;
            }
            _ => above.opacity = 0.5,
        }
        let flat = crate::cmd::flatten::flatten_document(doc, &Default::default()).unwrap();
        let flat = flat.unwrap_or_else(|| panic!("{kind}: the layer is flattened"));
        assert!(!flat.layers.iter().any(|l| l.shows_transparency()), "{kind}: no transparency is left");
        let before = picture(&s);
        let after = Renderer::new().render_region(&flat, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
        // Points at least 10 pt from any edge: the backdrop, the red, the red in the window, both
        // squares, the green, and the shadow of each square alone.
        for (x, y) in [(25.0, 25.0), (50.0, 50.0), (70.0, 70.0), (100.0, 100.0), (135.0, 135.0), (70.0, 130.0), (170.0, 170.0)] {
            let (want, got) = (pixel(&before, Point::new(x, y)), pixel(&after, Point::new(x, y)));
            for (a, b) in want.into_iter().zip(got) {
                assert!(a.abs_diff(b) <= 3, "{kind}: at {x}, {y} the art shows {want:?}, flattened {got:?}");
            }
        }
    }
}

/// See-through art that stays in an isolated layer with a clipping mask shows the opaque art of the layer
/// below it, also when Knockout Group of that layer is on.
#[test]
fn see_through_art_in_a_clipping_layer_shows_the_art_of_a_knockout_layer_below() {
    use vectorcraft_doc::{Appearance, Knockout};
    let _settings = settings_lock();
    for knockout in [Knockout::Neutral, Knockout::On] {
        let mut s = session();
        rect(&mut s, 10.0, 10.0, 180.0, 180.0, "#0080ff");
        let window = rect(&mut s, 60.0, 60.0, 90.0, 90.0, "#ffffff");
        let black = rect(&mut s, 40.0, 40.0, 120.0, 120.0, "#000000");
        let layer = move_to_layer_above(&mut s, &[window, black]);
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        std::sync::Arc::make_mut(&mut doc.layers[0]).knockout = knockout;
        let clip = doc.node_mut(NodeId(window)).unwrap();
        clip.appearance = Appearance::default().into();
        clip.set_clipping_path(true);
        doc.node_mut(NodeId(black)).unwrap().opacity = 0.5;
        let above = doc.node_mut(layer).unwrap();
        above.set_clips(true);
        above.isolate = true;
        let flat = crate::cmd::flatten::flatten_document(doc, &Default::default()).unwrap().expect("the black square is flattened");
        let before = picture(&s);
        let after = Renderer::new().render_region(&flat, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
        // The blue alone, outside the window, and the black over the blue.
        for (x, y) in [(25.0, 25.0), (50.0, 50.0), (100.0, 100.0)] {
            let (want, got) = (pixel(&before, Point::new(x, y)), pixel(&after, Point::new(x, y)));
            for (a, b) in want.into_iter().zip(got) {
                assert!(a.abs_diff(b) <= 3, "{knockout:?}: at {x}, {y} the art shows {want:?}, flattened {got:?}");
            }
        }
    }
}

/// A layer at the top of the document with its own opacity is flattened as one object, its type too.
/// Type stays type beside a see-through object that does not reach it in a layer with a disabled opacity
/// mask, Isolate Blending or any Knockout Group setting.
#[test]
fn only_a_top_layer_that_shows_its_own_transparency_flattens_as_one_object() {
    use vectorcraft_color::BlendMode;
    use vectorcraft_doc::{Knockout, OpacityMask};
    let _settings = settings_lock();
    for (kind, kept) in [("opacity", false), ("disabled mask", true), ("isolated", true), ("knockout", true), ("knockout off", true)] {
        let mut s = session();
        let window = rect(&mut s, 0.0, 0.0, 200.0, 200.0, "#ffffff");
        let half = rect(&mut s, 120.0, 20.0, 50.0, 50.0, "#ff0000");
        run(&mut s, "transparency.set", json!({"ids": [half], "opacity": 50}));
        run(&mut s, "text.create", json!({"x": 10, "y": 150, "text": "Hi", "size": 24}));
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let window = std::sync::Arc::unwrap_or_clone(doc.remove(NodeId(window)).unwrap());
        // The object blends, so Isolate Blending acts on it. An empty sublayer and one that holds only a
        // ruler guide join no object to another.
        doc.node_mut(NodeId(half)).unwrap().blend = BlendMode::Multiply;
        let empty = Node::layer(doc.alloc_id(), "Empty", vectorcraft_doc::LayerColor::Preset(1));
        let guide = Node::new(doc.alloc_id(), NodeKind::RulerGuide { vertical: true, pos: 5.0, angle: 0.0, artboard: None });
        let mut guides = Node::layer(doc.alloc_id(), "Guides", vectorcraft_doc::LayerColor::Preset(2));
        guides.children_mut().unwrap().push(std::sync::Arc::new(guide));
        let layer = std::sync::Arc::make_mut(&mut doc.layers[0]);
        layer.children_mut().unwrap().extend([empty, guides].map(std::sync::Arc::new));
        match kind {
            "disabled mask" => {
                let mut mask = OpacityMask::new(window, true);
                mask.disabled = true;
                layer.extras_mut().mask = Some(Box::new(mask));
            }
            "knockout off" => layer.knockout = Knockout::Off,
            "knockout" => layer.knockout = Knockout::On,
            "isolated" => layer.isolate = true,
            _ => layer.opacity = 0.5,
        }
        let flat = crate::cmd::flatten::flatten_document(doc, &Default::default()).unwrap().unwrap();
        assert!(!flat.layers.iter().any(|l| l.shows_transparency()), "{kind}: the object is flattened");
        assert_eq!(flat.any_node(|n| matches!(n.kind, NodeKind::Text(_))), kept, "{kind}");
    }
}

/// A hidden layer, a template layer or a layer at 0% opacity over opaque art leaves nothing to flatten,
/// the last also when an object in it is see-through or the layer has a fill of its own.
#[test]
fn the_opacity_of_a_layer_that_does_not_draw_flattens_nothing() {
    let _settings = settings_lock();
    let cases = [
        ("shown", true),
        ("hidden", false),
        ("template", false),
        ("clear", false),
        ("clear with see-through art", false),
        ("clear with a fill", false),
    ];
    for (kind, flattens) in cases {
        let mut s = session();
        rect(&mut s, 10.0, 10.0, 180.0, 180.0, "#0080ff");
        let red = rect(&mut s, 40.0, 40.0, 80.0, 80.0, "#ff0000");
        let layer = move_to_layer_above(&mut s, &[red]);
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        if kind == "clear with see-through art" {
            doc.node_mut(NodeId(red)).unwrap().opacity = 0.5;
        }
        let above = doc.node_mut(layer).unwrap();
        if kind == "clear with a fill" {
            above.appearance = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb8(255, 221, 0)), Paint::None, 0.0).into();
        }
        above.opacity = if kind.starts_with("clear") { 0.0 } else { 0.5 };
        above.visible = kind != "hidden";
        let NodeKind::Layer { template, .. } = &mut above.kind else { panic!("a layer") };
        *template = kind == "template";
        let flat = crate::cmd::flatten::flatten_document(doc, &Default::default()).unwrap();
        assert_eq!(flat.is_some(), flattens, "{kind}");
    }
}

/// The gradient and the random Transform effect of a layer draw as before once its art is in a group
/// that they paint, also beside a hidden object, which neither the gradient nor the effect measures.
#[test]
fn a_flattened_document_draws_the_gradient_and_random_effect_of_a_layer_as_before() {
    let _settings = settings_lock();
    for random in [false, true] {
        let mut s = session();
        rect(&mut s, 20.0, 20.0, 40.0, 40.0, "#00ff00");
        let hidden = rect(&mut s, 140.0, 20.0, 40.0, 40.0, "#00ff00");
        let half = rect(&mut s, 20.0, 140.0, 40.0, 40.0, "#ff0000");
        run(&mut s, "transparency.set", json!({"ids": [half], "opacity": 50}));
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.node_mut(NodeId(hidden)).unwrap().visible = false;
        let mut above = Node::layer(doc.alloc_id(), "Above", vectorcraft_doc::LayerColor::Preset(1));
        let layer = std::sync::Arc::make_mut(&mut doc.layers[0]);
        *above.children_mut().unwrap() = vec![layer.children_mut().unwrap().pop().unwrap()];
        let gradient = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(Default::default())));
        let mut look = vectorcraft_doc::Appearance::basic(gradient, Paint::None, 0.0);
        if random {
            let params = json!({"moveH": 60, "rotate": 90, "random": true});
            look.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
        }
        layer.appearance = look.into();
        doc.layers.push(std::sync::Arc::new(above));
        let flat = crate::cmd::flatten::flatten_document(doc, &Default::default()).unwrap().unwrap();
        let after = Renderer::new().render_region(&flat, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
        let before = picture(&s);
        // The band that the painted square can reach. Only its antialiased edges can differ.
        let off = (0..200)
            .flat_map(|x| (22..58).map(move |y| (x, y)))
            .filter(|&(x, y)| before.pixel(x, y).iter().zip(&after.pixel(x, y)).any(|(a, b)| a.abs_diff(*b) > 8));
        let off = off.count();
        assert!(off <= 200, "random {random}: {off} pixels differ");
        let white = (0..200).filter(|&x| before.pixel(x, 40) == [255; 4]).count();
        assert!(white < 180, "random {random}: the square is on the page");
    }
}

#[test]
fn objects_without_transparency_stay_unless_outlined() {
    let _settings = settings_lock();
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 50.0, 50.0, "#ff0000");
    run(&mut s, "transparency.set", json!({"ids": [a], "opacity": 50}));
    let far = rect(&mut s, 120.0, 120.0, 50.0, 50.0, "#00ff00");
    run(&mut s, "paint.setStroke", json!({"color": "#000000", "ids": [far]}));
    let text = run(&mut s, "text.create", json!({"x": 10, "y": 150, "text": "Hi", "size": 24}))["id"].as_u64().unwrap();
    // Nothing transparent: nothing happens.
    let steps = s.doc().unwrap().history.undo.len();
    let (ids, vector, rasterized) = flatten(&mut s, json!({"ids": [far, text]}));
    assert_eq!((ids, vector, rasterized, s.doc().unwrap().history.undo.len()), (vec![far, text], 0, 0, steps));
    // The transparent rectangle is flattened; the others keep their ids.
    let (ids, vector, _) = flatten(&mut s, json!({"ids": [a, far, text]}));
    assert_eq!(vector, 1);
    assert!(exists(&s, far) && exists(&s, text) && !exists(&s, a) && ids.contains(&far) && ids.contains(&text));
    // On request, type and strokes are outlined too.
    let (ids, ..) = flatten(&mut s, json!({"ids": [far, text], "textToOutlines": true, "strokesToOutlines": true}));
    assert!(!exists(&s, far) && !exists(&s, text) && ids.len() == 2);
    for id in ids {
        node(&s, id).walk(&mut |c| {
            assert!(!matches!(c.kind, NodeKind::Text(_)), "type is outlined");
            assert!(c.appearance.stroke().is_none_or(|st| st.paint.is_none()), "strokes are outlined");
        });
    }
}

/// A row of opaque rectangles 1.5 pt apart (closer than twice the antialiasing margin), with a
/// see-through one touching each end: only the two next to a see-through one are flattened, and
/// the document looks the same.
#[test]
fn opaque_art_that_touches_only_opaque_art_stays() {
    let _settings = settings_lock();
    let mut s = session();
    let under = rect(&mut s, 0.0, 50.0, 10.0, 10.0, "#2060c0");
    run(&mut s, "transparency.set", json!({"ids": [under], "opacity": 50}));
    let row: Vec<u64> = (1..15).map(|i| rect(&mut s, 11.5 * f64::from(i), 50.0, 10.0, 10.0, "#e04010")).collect();
    let over = rect(&mut s, 11.5 * 15.0, 50.0, 10.0, 10.0, "#20a040");
    run(&mut s, "transparency.set", json!({"ids": [over], "opacity": 50, "blend": "Multiply"}));
    let before = picture(&s);
    run(&mut s, "select.all", json!({}));
    let (ids, vector, rasterized) = flatten(&mut s, json!({}));
    assert_eq!((vector, rasterized), (4, 0), "two groups of two regions each");
    let (ends, kept) = (row[0], row.last().copied().unwrap());
    assert!(!exists(&s, under) && !exists(&s, over) && !exists(&s, ends) && !exists(&s, kept));
    assert!(row[1..row.len() - 1].iter().all(|id| exists(&s, *id) && ids.contains(id)), "the rest of the row stays");
    assert_eq!(ids.len(), row.len() - 2 + 2);
    let diff = changed(&before, &picture(&s));
    assert!(diff == 0.0, "{:.2}% of the pixels changed", diff * 100.0);
}

/// Opaque art between a see-through object's group and the top of that group, painting over a
/// member, joins the group (along a chain too), so it still paints over it; opaque art under the
/// group stays.
#[test]
fn opaque_art_the_group_would_move_under_joins_it() {
    let _settings = settings_lock();
    let mut s = session();
    let d = rect(&mut s, 40.0, 80.0, 25.0, 40.0, "#f0d000");
    let a = rect(&mut s, 60.0, 50.0, 45.0, 40.0, "#e01010");
    let b = rect(&mut s, 20.0, 20.0, 45.0, 35.0, "#10a010");
    let c = rect(&mut s, 0.0, 0.0, 25.0, 25.0, "#1010e0");
    let t = rect(&mut s, 100.0, 50.0, 40.0, 40.0, "#000000");
    run(&mut s, "transparency.set", json!({"ids": [t], "opacity": 50}));
    let before = picture(&s);
    let (ids, ..) = flatten(&mut s, json!({"ids": [d, a, b, c, t]}));
    assert!(exists(&s, d) && ids.contains(&d), "the art under the group stays");
    assert!([a, b, c, t].iter().all(|id| !exists(&s, *id)), "the others are flattened together");
    // Where B paints over A, and C over B, they still do.
    for p in [Point::new(62.5, 52.5), Point::new(22.5, 22.5), Point::new(62.5, 85.5), Point::new(102.5, 70.5)] {
        assert_eq!(pixel(&picture(&s), p), pixel(&before, p), "at {p:?}");
    }
    assert!(changed(&before, &picture(&s)) == 0.0);
}

#[test]
fn outlined_type_keeps_its_underline() {
    let _settings = settings_lock();
    let mut s = session();
    let text = run(&mut s, "text.create", json!({"x": 10, "y": 150, "text": "Hi", "size": 24}))["id"].as_u64().unwrap();
    run(&mut s, "text.setFormat", json!({"ids": [text], "underline": true}));
    let (ids, ..) = flatten(&mut s, json!({"ids": [text], "textToOutlines": true}));
    // "Hi" has no ink below its baseline (y 150): the outlines reach the bar under it.
    let b = node(&s, ids[0]).geometric_bounds().unwrap();
    assert!(b.y1 > 151.0, "{b:?}");
}

/// Where two flattened areas meet inside a pixel, no paper shows through: an area painted first, a
/// flat color or the image of a conic gradient, reaches under the one painted over it. The art's
/// outer edges stay where they are.
#[test]
fn flattened_areas_that_meet_inside_a_pixel_show_no_paper() {
    let _settings = settings_lock();
    for (kind, clip) in [("solid", true), ("conic", true), ("conic", false)] {
        let what = format!("{kind}, clip {clip}");
        let mut s = session();
        let left = rect(&mut s, 20.0, 20.0, 80.5, 160.0, "#0000ff");
        if kind == "conic" {
            red_to_blue(&mut s, left, "conic");
        }
        let right = rect(&mut s, 100.5, 20.0, 79.5, 160.0, "#ff0000");
        run(&mut s, "transparency.set", json!({"ids": [left, right], "opacity": 50}));
        let (ids, vector, rasterized) = flatten(&mut s, json!({"ids": [left, right], "preset": "high", "clipComplexRegions": clip}));
        assert_eq!((ids.len() as u64, vector + rasterized, rasterized), (1, 2, u64::from(kind == "conic")), "{what}");
        let after = picture(&s);
        // Red, blue and every mix of them have half of the paper's green at half opacity. Paper
        // showing in the shared pixels would add to it.
        for y in 30..170 {
            let [_, green, _] = pixel(&after, Point::new(100.5, f64::from(y) + 0.5));
            assert!(green.abs_diff(128) <= 4, "{what}: green {green} on the shared edge at row {y}");
        }
        for (x, y) in [(18.5, 100.5), (181.5, 100.5), (100.5, 18.5), (100.5, 181.5)] {
            assert_eq!(pixel(&after, Point::new(x, y)), [255, 255, 255], "{what}: outside at {x}, {y}");
        }
    }
}

/// A see-through picture flattened at its own resolution keeps its pixels, also where its image
/// reaches under opaque art to its left or above it.
#[test]
fn a_flattened_picture_beside_opaque_art_keeps_its_pixels() {
    let _settings = settings_lock();
    // A checkerboard at 150 ppi, partly under the opaque art, which ends at 40 pt.
    let board = image::RgbImage::from_fn(40, 40, |x, y| image::Rgb([if (x + y) % 2 == 0 { 255 } else { 0 }; 3]));
    let mut png = std::io::Cursor::new(vec![]);
    board.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let (at, px, end) = (35.2, 0.48, 40.0);
    let size = 40.0 * px;
    for ((w, h), clip) in [(end, 100.0), (100.0, end)].into_iter().flat_map(|cover| [(cover, false), (cover, true)]) {
        let what = format!("beside {w} by {h}, clip {clip}");
        let mut s = session();
        let data = vectorcraft_format::base64_encode(png.get_ref());
        let placed = run(&mut s, "file.place", json!({"name": "board.png", "dataBase64": data, "rect": [at, at, size, size]}));
        let picture = placed["ids"][0].as_u64().unwrap();
        run(&mut s, "transparency.set", json!({"ids": [picture], "opacity": 50}));
        let cover = rect(&mut s, 0.0, 0.0, w, h, "#2060c0");
        let options = json!({"ids": [picture, cover], "lineArtPpi": 150, "gradientPpi": 150, "clipComplexRegions": clip});
        let (ids, vector, rasterized) = flatten(&mut s, options);
        assert_eq!((ids.len(), vector, rasterized), (1, 1, 1), "{what}");
        let mut images = vec![];
        node(&s, ids[0]).walk(&mut |c| {
            if let NodeKind::Image(im) = &c.kind {
                images.push((im.key.clone(), im.xf));
            }
        });
        let [(key, xf)] = &images[..] else { panic!("{what}: one image: {images:?}") };
        let img = image::load_from_memory(&s.doc().unwrap().doc.images[key].bytes).unwrap().to_rgb8();
        // At half opacity over white, black and white squares are 127 or 128 apart. The pixels on
        // the edges of the picture and of the opaque art are left out.
        let inside = Rect::new(end + px, end + px, at + size - px, at + size - px);
        let shown = |x: u32, y: u32| inside.contains(*xf * Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5)).then(|| img.get_pixel(x, y).0[0]);
        let pairs = (0..img.height()).flat_map(|y| (1..img.width()).map(move |x| (x, y)));
        let steps: Vec<u8> = pairs.filter_map(|(x, y)| Some(shown(x - 1, y)?.abs_diff(shown(x, y)?))).collect();
        assert!(steps.len() > 500, "{what}: {} pairs", steps.len());
        assert!(steps.iter().all(|step| *step >= 120), "{what}: {:?}", steps.iter().min());
    }
}

/// Flattening transparent type that runs over several lines gives a group per line, each holding
/// that line's regions (#5252).
#[test]
fn flattening_multiline_transparent_text_gives_one_group_per_line() {
    let _settings = settings_lock();
    let mut s = session();
    let text =
        run(&mut s, "text.create", json!({"x": 10, "y": 40, "text": "First line\nSecond line\nThird line", "size": 24}))["id"].as_u64().unwrap();
    run(&mut s, "transparency.set", json!({"ids": [text], "opacity": 50}));
    let NodeKind::Text(t) = &node(&s, text).kind else { panic!("type") };
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    let baselines: Vec<f64> = layout.baselines().iter().map(|(a, _)| (t.xf * *a).y).collect();
    assert_eq!(baselines.len(), 3, "{baselines:?}");
    let before = picture(&s);
    let (ids, vector, _) = flatten(&mut s, json!({"ids": [text]}));
    assert_eq!(ids.len(), 1);
    assert!(vector > 0);
    let g = node(&s, ids[0]);
    let lines: Vec<&std::sync::Arc<Node>> = g.children().unwrap().iter().filter(|c| matches!(c.kind, NodeKind::Group { .. })).collect();
    assert_eq!(lines.len(), 3, "expected one group per line, got {} children", g.children().unwrap().len());
    for (line, y) in lines.iter().zip(&baselines) {
        let b = line.geometric_bounds().unwrap();
        assert!(b.y0 > y - 24.0 && b.y1 < y + 10.0, "line at baseline {y} has bounds {b:?}");
        assert_regions_match(&s, &before, line.id.0, 2, "line");
    }
}

#[test]
fn outlined_type_keeps_its_gradient_on_the_outlines_its_transform_effect_moves() {
    let _settings = settings_lock();
    // "IIII" at 80 pt with its baseline at (x, y), its characters filled with a red-to-blue gradient
    // that runs left to right, with a Transform effect of `params` if any.
    let typed = |x: f64, y: f64, params: Option<Value>| {
        let mut s = session();
        let t = run(&mut s, "text.create", json!({"x": x, "y": y, "text": "IIII", "size": 80}))["id"].as_u64().unwrap();
        let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
        run(&mut s, "paint.setFill", json!({"ids": [t], "gradient": {"kind": "linear", "stops": stops}}));
        if let Some(params) = params {
            run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": params, "ids": [t], "item": null}));
        }
        (s, t)
    };
    let mut diffs = vec![];
    // The effect moves the type 30 pt right (along the gradient) or 20 pt down (across it). Type
    // laid out at the moved baseline is the reference.
    for (dx, dy) in [(30.0, 0.0), (0.0, 20.0)] {
        let reference = picture(&typed(10.0 + dx, 150.0 + dy, None).0);
        let (mut s, t) = typed(10.0, 150.0, Some(json!({"moveH": dx, "moveV": dy})));
        flatten(&mut s, json!({"ids": [t], "textToOutlines": true}));
        diffs.push(changed(&picture(&s), &reference));
        // The outlines draw the same after the document is saved and opened again.
        let back = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
        diffs.push(changed(&Renderer::new().render_region(&back, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true), &reference));
    }
    assert!(diffs.iter().all(|&d| d < 0.0002), "shares of the pixels that changed: {diffs:?}");
}

/// Random in a Transform effect takes its seed from the object's id. Each of [`random_transforms`]'
/// objects at 50% opacity draws as the canvas drew it with its geometry effects baked, as Flatten
/// Transparency bakes them first, and after Flatten Transparency, within the seams between its
/// regions (the same objects without Random change 1.4% to 2.3% of the pixels).
#[test]
fn flattened_art_keeps_the_random_transforms_the_canvas_drew() {
    let _settings = settings_lock();
    let mut diffs = vec![];
    for case in RANDOM_CASES {
        let mut s = session();
        let id = random_transforms(&mut s, case);
        run(&mut s, "transparency.set", json!({"ids": [id.0], "opacity": 50}));
        let before = picture(&s);
        let baked = vectorcraft_render::effects::bake_document(&s.doc().unwrap().doc).unwrap();
        let baked = Renderer::new().render_region(&baked, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
        flatten(&mut s, json!({"ids": [id.0]}));
        diffs.push((case, changed(&before, &baked), changed(&before, &picture(&s))));
    }
    assert_eq!(diffs.len(), 5);
    assert!(diffs.iter().all(|&(_, baked, flat)| baked == 0.0 && flat < 0.03), "shares of the pixels that changed: {diffs:?}");
}

#[test]
fn preserve_alpha_composites_over_nothing() {
    let _settings = settings_lock();
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#ff0000");
    run(&mut s, "transparency.set", json!({"ids": [a], "opacity": 50}));
    let before = picture(&s);
    let (ids, ..) = flatten(&mut s, json!({"ids": [a], "preserveAlpha": true}));
    let r = &regions(&s, ids[0])[0];
    assert_eq!((r.opacity, r.appearance.fill_paint()), (0.5, Paint::solid(Color::rgb(1.0, 0.0, 0.0))));
    assert_regions_match(&s, &before, ids[0], 1, "preserve alpha");
    // Over white by default: opaque pink.
    run(&mut s, "edit.undo", json!({}));
    let (ids, ..) = flatten(&mut s, json!({"ids": [a]}));
    let r = &regions(&s, ids[0])[0];
    assert_eq!((r.opacity, shown(r)), (1.0, [255, 128, 128]));
}

/// With Preserve Alpha a half-transparent gradient keeps its colors and gets stops at half
/// opacity; over white its stops are opaque and lighter.
#[test]
fn preserve_alpha_keeps_a_gradient_s_alpha_in_its_stops() {
    let _settings = settings_lock();
    let mut s = session();
    let g = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#000000");
    red_to_blue(&mut s, g, "linear");
    run(&mut s, "transparency.set", json!({"ids": [g], "opacity": 50}));
    let (ids, _, rasterized) = flatten(&mut s, json!({"ids": [g], "preserveAlpha": true}));
    assert_eq!(rasterized, 0);
    let stops_near = |s: &Session, id: u64, want: [([f32; 3], f32); 2]| {
        let [grad] = &region_gradients(s, id)[..] else { panic!("one gradient region") };
        let got: Vec<([f32; 3], f32)> = grad.gradient.stops.iter().map(|st| (st.color.to_rgb(), st.opacity)).collect();
        let near = |(c, a): &([f32; 3], f32), (d, b): &([f32; 3], f32)| (a - b).abs() < 1e-3 && c.iter().zip(d).all(|(x, y)| (x - y).abs() < 1e-3);
        assert!(got.len() == 2 && got.iter().zip(&want).all(|(g, w)| near(g, w)), "{got:?}");
    };
    stops_near(&s, ids[0], [([1.0, 0.0, 0.0], 0.5), ([0.0, 0.0, 1.0], 0.5)]);
    run(&mut s, "edit.undo", json!({}));
    let (ids, ..) = flatten(&mut s, json!({"ids": [g]}));
    stops_near(&s, ids[0], [([1.0, 0.5, 0.5], 1.0), ([0.5, 0.5, 1.0], 1.0)]);
}

#[test]
fn single_paints_keep_their_colour_and_overprint() {
    let _settings = settings_lock();
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#000000");
    run(&mut s, "paint.setFill", json!({"ids": [a], "color": {"c": 0, "m": 100, "y": 50, "k": 0}}));
    run(&mut s, "object.setOverprint", json!({"ids": [a], "fill": true}));
    let b = rect(&mut s, 60.0, 60.0, 100.0, 100.0, "#0000ff");
    run(&mut s, "transparency.set", json!({"ids": [b], "opacity": 50}));
    let cmyk_region = |s: &Session, ids: &[u64]| regions(s, ids[0]).into_iter().find(|r| outline(r).winding(Point::new(30.0, 30.0)) != 0).unwrap();
    let (ids, ..) = flatten(&mut s, json!({"ids": [a, b]}));
    let r = cmyk_region(&s, &ids);
    let AppearanceItem::Fill(f) = &r.appearance.items[0] else { panic!() };
    assert!(matches!(f.paint.color(), Some(Color::Cmyk { .. })) && f.overprint, "{:?}", f);
    run(&mut s, "edit.undo", json!({}));
    let (ids, ..) = flatten(&mut s, json!({"ids": [a, b], "preserveOverprints": false}));
    let r = cmyk_region(&s, &ids);
    let AppearanceItem::Fill(f) = &r.appearance.items[0] else { panic!() };
    assert!(matches!(f.paint.color(), Some(Color::Rgb { .. })) && !f.overprint);
}

#[test]
fn options_come_from_presets_and_params() {
    let _settings = settings_lock();
    use crate::cmd::FlattenOptions;
    let high = FlattenOptions::preset("High Resolution").unwrap();
    assert_eq!((high.balance, high.line_art_ppi, high.clip_complex_regions), (100.0, 1200.0, true));
    assert_eq!(FlattenOptions::default(), FlattenOptions::preset("medium").unwrap());
    assert_ne!(FlattenOptions::preset("low"), FlattenOptions::preset("medium"));
    let o = FlattenOptions::from_params(&json!({"preset": "low", "balance": 40, "options": {"antiAlias": false}})).unwrap();
    assert_eq!((o.balance, o.gradient_ppi, o.anti_alias), (40.0, 150.0, false));
    for bad in [json!({"preset": "ultra"}), json!({"balance": 120}), json!({"lineArtPpi": 0}), json!({"balance": "lots"})] {
        assert!(FlattenOptions::from_params(&bad).is_err(), "{bad}");
    }
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 50.0, 50.0, "#ff0000");
    run(&mut s, "transparency.set", json!({"ids": [a], "opacity": 50}));
    assert!(s.execute("object.flattenTransparency", &json!({"ids": [a], "balance": -1})).is_err());
    run(&mut s, "select.none", json!({}));
    assert!(s.execute("object.flattenTransparency", &json!({})).is_err(), "nothing to flatten");
    let r = run(&mut s, "object.flattenTransparency", json!({"ids": [a], "preset": "high"}));
    assert_eq!(r["options"]["lineArtPpi"], 1200.0);
}

#[test]
fn a_mixed_scene_looks_the_same_flattened() {
    let _settings = settings_lock();
    for preset in FlattenPresets::ALL {
        let mut s = session();
        rect(&mut s, 0.0, 0.0, 200.0, 200.0, "#ffcc00");
        let r = rect(&mut s, 30.0, 30.0, 80.0, 80.0, "#3355cc");
        run(&mut s, "paint.setStroke", json!({"color": "#000000", "ids": [r]}));
        run(&mut s, "stroke.set", json!({"weight": 8, "ids": [r]}));
        run(&mut s, "transparency.set", json!({"ids": [r], "opacity": 60}));
        let t = run(&mut s, "text.create", json!({"x": 40, "y": 170, "text": "Hi", "size": 48, "color": "#e01010"}))["id"].clone();
        run(&mut s, "transparency.set", json!({"ids": [t], "opacity": 70, "blend": "Multiply"}));
        let e = run(&mut s, "shape.ellipse", json!({"x": 120, "y": 40, "width": 60, "height": 60}))["id"].clone();
        run(&mut s, "paint.setFill", json!({"color": "#20a040", "ids": [e]}));
        run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "ids": [e]}));
        let m = rect(&mut s, 130.0, 130.0, 40.0, 40.0, "#8040c0");
        run(&mut s, "transparency.set", json!({"ids": [m], "opacity": 50}));
        run(&mut s, "select.set", json!({"ids": [m]}));
        let sym = run(&mut s, "symbol.new", json!({"name": "Half"}))["id"].as_u64().unwrap();
        assert!(matches!(node(&s, sym).kind, NodeKind::SymbolInstance { .. }));
        let before = picture(&s);
        run(&mut s, "select.all", json!({}));
        let (ids, vector, rasterized) = flatten(&mut s, json!({"preset": preset, "lineArtPpi": 216, "gradientPpi": 144}));
        assert!(ids.len() == 1 && rasterized == 1, "{preset}: the shadow is rasterized ({ids:?}, {rasterized})");
        assert!(preset == "low" || vector > 4, "{preset}: {vector} regions");
        let mut kinds = vec![];
        node(&s, ids[0]).walk(&mut |c| kinds.push(c.kind_label()));
        assert!(!kinds.iter().any(|k| ["Type", "Symbol"].contains(k)), "{preset}: {kinds:?}");
        let diff = changed(&before, &picture(&s));
        assert!(diff < 0.03, "{preset}: {:.1}% of the pixels changed", diff * 100.0);
    }
}

struct FlattenPresets;
impl FlattenPresets {
    const ALL: [&'static str; 3] = crate::cmd::FlattenOptions::PRESETS;
}

#[test]
fn opacity_masks_are_rasterized_with_their_look() {
    let _settings = settings_lock();
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 200.0, 200.0, "#ffffff");
    let a = rect(&mut s, 20.0, 20.0, 160.0, 160.0, "#d02060");
    let m = rect(&mut s, 40.0, 40.0, 120.0, 120.0, "#000000");
    run(
        &mut s,
        "paint.setFill",
        json!({"ids": [m], "gradient": {"kind": "linear", "stops": [{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]}}),
    );
    run(&mut s, "transparency.makeOpacityMask", json!({"ids": [a, m]}));
    assert!(node(&s, a).extras().mask.is_some());
    let before = picture(&s);
    run(&mut s, "select.all", json!({}));
    let (ids, _, rasterized) = flatten(&mut s, json!({"lineArtPpi": 144}));
    assert_eq!((ids.len(), rasterized), (1, 1));
    let mut masks = 0;
    node(&s, ids[0]).walk(&mut |c| masks += c.extras().mask.is_some() as usize);
    assert_eq!(masks, 0, "no transparency is left");
    assert!(changed(&before, &picture(&s)) < 0.02);
}

/// The ids of what layer `id` holds, bottom first.
fn held(s: &Session, id: u64) -> Vec<u64> {
    node(s, id).children().unwrap().iter().map(|c| c.id.0).collect()
}

/// A layer with its own opacity, blend mode, opacity mask or clipping mask becomes flat art that
/// looks the same in the layer, which is left without them. One undo brings all of it back.
#[test]
fn a_layer_flattens_with_its_own_transparency() {
    let _settings = settings_lock();
    for kind in ["opacity", "blend", "mask", "clip", "sublayer"] {
        let mut s = session();
        let mut layer = s.doc().unwrap().doc.layers[0].id.0;
        if kind == "sublayer" {
            layer = run(&mut s, "layer.newSublayer", json!({"parent": layer}))["id"].as_u64().unwrap();
        }
        let red = rect(&mut s, 20.0, 20.0, 80.0, 80.0, "#ff0000");
        let green = rect(&mut s, 60.0, 60.0, 80.0, 80.0, "#20a040");
        match kind {
            "blend" => drop(run(&mut s, "transparency.set", json!({"ids": [layer], "blend": "Multiply"}))),
            "mask" => {
                let white = rect(&mut s, 40.0, 40.0, 80.0, 80.0, "#ffffff");
                run(&mut s, "transparency.makeOpacityMask", json!({"ids": [green, white]}));
                s.edit("Mask the layer", |d, _| {
                    let mask = d.node_mut(NodeId(green)).unwrap().extras_mut().mask.take();
                    assert!(mask.is_some());
                    d.node_mut(NodeId(layer)).unwrap().extras_mut().mask = mask;
                    Ok(())
                })
                .unwrap();
            }
            _ => drop(run(&mut s, "transparency.set", json!({"ids": [layer], "opacity": 50}))),
        }
        if kind == "clip" {
            rect(&mut s, 40.0, 40.0, 80.0, 80.0, "#000000");
            run(&mut s, "layer.clippingMask.toggle", json!({"id": layer}));
        }
        assert!(node(&s, layer).shows_own_transparency(), "{kind}");
        let (before, doc) = (picture(&s), s.doc().unwrap().doc.clone());
        let steps = s.doc().unwrap().history.undo.len();

        let (ids, vector, rasterized) = flatten(&mut s, json!({"ids": [layer], "preset": "high"}));
        assert_eq!((ids.len(), rasterized), (1, u64::from(kind == "mask")), "{kind}");
        assert!(vector > 0 || kind == "mask", "{kind}");
        assert_eq!(held(&s, layer), ids, "{kind}: the flat art is in the layer");
        assert!(!exists(&s, red) && !exists(&s, green), "{kind}");
        let left = node(&s, layer);
        assert!(!left.shows_own_transparency() && !left.clips(), "{kind}: the layer has no transparency or clipping mask");
        // Points inside the red, the green and the page, 10 pt from any edge.
        let after = picture(&s);
        for (x, y) in [(50.0, 50.0), (80.0, 80.0), (110.0, 110.0), (30.0, 30.0), (130.0, 130.0), (160.0, 160.0)] {
            let (want, got) = (pixel(&before, Point::new(x, y)), pixel(&after, Point::new(x, y)));
            for (a, b) in want.into_iter().zip(got) {
                assert!(a.abs_diff(b) <= 2, "{kind}: at {x}, {y} the art showed {want:?}, now {got:?}");
            }
        }
        // The edges in the image of a masked layer are resampled.
        assert!(kind == "mask" || changed(&before, &after) < 0.01, "{kind}: the picture changed");

        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{kind}");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.doc().unwrap().doc.layers, doc.layers, "{kind}");
    }
}

/// Without `ids`, a layer targeted in the Layers panel flattens with its own opacity, also with a
/// path made into a guide in it that Lock Guides keeps out of the selection. The same
/// objects selected on their own leave the layer's opacity as it is.
#[test]
fn a_targeted_layer_flattens_with_its_own_opacity() {
    let _settings = settings_lock();
    for targeted in [true, false] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id.0;
        let guide = rect(&mut s, 120.0, 120.0, 40.0, 40.0, "#0000ff");
        run(&mut s, "select.set", json!({"ids": [guide]}));
        run(&mut s, "view.guides.make", json!({}));
        run(&mut s, "view.guides.lock", json!({"locked": true}));
        let red = rect(&mut s, 20.0, 20.0, 80.0, 80.0, "#ff0000");
        run(&mut s, "transparency.set", json!({"ids": [layer], "opacity": 50}));
        if targeted {
            run(&mut s, "layer.target", json!({"id": layer}));
        } else {
            run(&mut s, "select.set", json!({"ids": [red]}));
        }
        flatten(&mut s, json!({}));
        assert_eq!(node(&s, layer).opacity, if targeted { 1.0 } else { 0.5 }, "targeted: {targeted}");
        assert_eq!(exists(&s, red), !targeted, "targeted: {targeted}");
    }
}

/// Hidden objects of a flattened layer and its sublayers stay, in a hidden sublayer that shows them
/// with the layer's opacity and clipping mask, and guides stay in the layer.
#[test]
fn a_flattened_layer_keeps_its_hidden_objects_and_guides() {
    let _settings = settings_lock();
    for clip in [false, true] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id.0;
        let red = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
        let near = rect(&mut s, 120.0, 20.0, 60.0, 60.0, "#0000ff");
        let sublayer = run(&mut s, "layer.newSublayer", json!({"parent": layer}))["id"].as_u64().unwrap();
        run(&mut s, "layer.setCurrent", json!({"id": sublayer}));
        let green = rect(&mut s, 20.0, 120.0, 60.0, 60.0, "#20a040");
        let deep = rect(&mut s, 120.0, 120.0, 60.0, 60.0, "#ffcc00");
        if clip {
            run(&mut s, "layer.setCurrent", json!({"id": layer}));
            let path = rect(&mut s, 40.0, 40.0, 120.0, 120.0, "#000000");
            s.edit("Rule", |d, _| {
                if let NodeKind::Path { rule, .. } = &mut d.node_mut(NodeId(path)).unwrap().kind {
                    *rule = craft_geom::FillRule::EvenOdd;
                }
                Ok(())
            })
            .unwrap();
            run(&mut s, "layer.clippingMask.toggle", json!({"id": layer}));
        }
        run(&mut s, "layer.setCurrent", json!({"id": layer}));
        let path_guide = rect(&mut s, 250.0, 20.0, 20.0, 20.0, "#000000");
        run(&mut s, "select.set", json!({"ids": [path_guide]}));
        run(&mut s, "view.guides.make", json!({}));
        assert!(node(&s, path_guide).is_guide());
        let guide = s
            .edit("Guide", |d, _| {
                Ok(d.add_ruler_guide(&vectorcraft_doc::Guide { layer: Some(NodeId(sublayer)), ..vectorcraft_doc::Guide::new(true, 100.0) }).0)
            })
            .unwrap();
        run(&mut s, "transparency.set", json!({"ids": [layer], "opacity": 50}));
        let all_shown = picture(&s);
        run(&mut s, "layer.setProps", json!({"ids": [near, deep], "visible": false}));
        run(&mut s, "layer.setCurrent", json!({"id": sublayer}));
        let before = picture(&s);

        let (ids, _, _) = flatten(&mut s, json!({"ids": [layer], "preset": "high"}));
        assert_eq!(s.doc().unwrap().current_layer(), Some(NodeId(layer)), "clip {clip}");
        assert!(!exists(&s, red) && !exists(&s, green) && !exists(&s, sublayer), "clip {clip}");
        assert_eq!(node(&s, layer).opacity, 1.0, "clip {clip}");
        let inside = held(&s, layer);
        assert_eq!(inside.len(), 4, "clip {clip}: the flat art, the hidden sublayer and the guides, the ruler guide last");
        assert_eq!((inside[0], inside[2], inside[3]), (ids[0], path_guide, guide), "clip {clip}");
        let kept = node(&s, inside[1]);
        assert_eq!((kept.is_layer(), kept.visible, kept.opacity, kept.clips()), (true, false, 0.5, clip), "clip {clip}");
        if clip {
            let path = &kept.children().unwrap()[0];
            assert!(path.is_clipping_path());
            assert!(matches!(path.kind, NodeKind::Path { rule: craft_geom::FillRule::EvenOdd, .. }), "the fill rule of the clipping path");
        }
        for id in [near, deep] {
            assert!(!node(&s, id).visible, "clip {clip}");
            let around = s.doc().unwrap().doc.ancestry(NodeId(id)).unwrap();
            assert!(around.contains(&kept.id), "clip {clip}");
        }
        assert!(changed(&before, &picture(&s)) < 0.01, "clip {clip}: the picture changed");

        run(&mut s, "layer.setProps", json!({"ids": [kept.id.0, near, deep], "visible": true}));
        assert!(changed(&all_shown, &picture(&s)) < 0.01, "clip {clip}: the hidden objects lost the layer's look");
    }
}

/// Hidden objects and guides in the visible groups of a flattened layer stay too: a hidden object in
/// a copy of its group in the hidden sublayer, clipped as its group clips, and a guide in the layer.
#[test]
fn a_flattened_layer_keeps_the_hidden_objects_in_its_groups() {
    let _settings = settings_lock();
    for clip in [false, true] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id.0;
        let red = rect(&mut s, 20.0, 20.0, 100.0, 160.0, "#ff0000");
        let blue = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#0000ff");
        let green = rect(&mut s, 20.0, 120.0, 160.0, 60.0, "#20a040");
        let guide = rect(&mut s, 150.0, 20.0, 20.0, 20.0, "#000000");
        run(&mut s, "select.set", json!({"ids": [red, blue, green, guide]}));
        run(&mut s, "object.group", json!({}));
        let group = s.doc().unwrap().doc.parent_of(NodeId(red)).unwrap();
        s.edit("Group", |d, _| {
            if let NodeKind::Path { guide, .. } = &mut d.node_mut(NodeId(guide)).unwrap().kind {
                *guide = true;
            }
            d.node_mut(group).unwrap().set_clips(clip);
            d.node_mut(NodeId(red)).unwrap().set_clipping_path(clip);
            Ok(())
        })
        .unwrap();
        run(&mut s, "transparency.set", json!({"ids": [layer], "opacity": 50}));
        run(&mut s, "layer.setProps", json!({"ids": [green], "visible": false}));
        let before = picture(&s);

        let (ids, _, _) = flatten(&mut s, json!({"ids": [layer], "preset": "high"}));
        assert!(exists(&s, green), "clip {clip}: the hidden object is kept");
        assert!(!node(&s, green).visible && !exists(&s, blue) && !exists(&s, group.0), "clip {clip}");
        let inside = held(&s, layer);
        assert_eq!((inside.len(), inside[0], inside[2]), (3, ids[0], guide), "clip {clip}: the flat art, the hidden sublayer and the guide");
        let copy = s.doc().unwrap().doc.parent_of(NodeId(green)).unwrap();
        assert_eq!(s.doc().unwrap().doc.parent_of(copy), Some(NodeId(inside[1])), "clip {clip}: a copy of the group in the hidden sublayer");
        assert_eq!((node(&s, inside[1]).visible, node(&s, inside[1]).opacity, node(&s, copy.0).clips()), (false, 0.5, clip), "clip {clip}");
        assert!(changed(&before, &picture(&s)) < 0.01, "clip {clip}: the picture changed");

        // The object shows at 50% opacity again, over the flat art and the page, inside the clip.
        run(&mut s, "layer.setProps", json!({"ids": [inside[1], green], "visible": true}));
        let after = picture(&s);
        let page = pixel(&after, Point::new(150.0, 150.0));
        assert_eq!(page == [255, 255, 255], clip, "clip {clip}: {page:?} right of the clipping path");
        assert_ne!(pixel(&before, Point::new(50.0, 150.0)), pixel(&after, Point::new(50.0, 150.0)), "clip {clip}");
        assert!(pixel(&after, Point::new(50.0, 150.0))[0] > 100, "clip {clip}: the red flat art shows through the green object");
    }
}

/// The hidden sublayer of a flattened layer keeps the layer's own fill for its hidden objects. The
/// copy of a clip group is in a sublayer without that fill, which would paint the clipping path
/// again over the flat art, also when both are in a group in the layer.
#[test]
fn hidden_objects_of_a_flattened_layer_keep_its_fill() {
    let _settings = settings_lock();
    for grouped in [false, true] {
        check_kept_fill(grouped);
    }
}

fn check_kept_fill(grouped: bool) {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    let alone = rect(&mut s, 120.0, 20.0, 60.0, 60.0, "#0000ff");
    let clip = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
    let shown = rect(&mut s, 40.0, 40.0, 20.0, 20.0, "#20a040");
    let hidden = rect(&mut s, 30.0, 30.0, 20.0, 20.0, "#0000ff");
    run(&mut s, "select.set", json!({"ids": [clip, shown, hidden]}));
    run(&mut s, "object.group", json!({}));
    s.edit("Clip and fill", |d, _| {
        let group = d.parent_of(NodeId(clip)).unwrap();
        d.node_mut(group).unwrap().set_clips(true);
        d.node_mut(NodeId(clip)).unwrap().set_clipping_path(true);
        let fill = vectorcraft_doc::FillLayer { opacity: 0.5, ..vectorcraft_doc::FillLayer::new(Paint::solid(Color::rgb(1.0, 1.0, 0.0))) };
        d.node_mut(NodeId(layer)).unwrap().appearance.items.push(AppearanceItem::Fill(fill));
        Ok(())
    })
    .unwrap();
    if grouped {
        let clip_group = s.doc().unwrap().doc.parent_of(NodeId(clip)).unwrap().0;
        run(&mut s, "select.set", json!({"ids": [alone, clip_group]}));
        run(&mut s, "object.group", json!({}));
    }
    run(&mut s, "layer.setProps", json!({"ids": [alone, hidden], "visible": false}));
    flatten(&mut s, json!({"ids": [layer]}));
    let inside = held(&s, layer);
    assert_eq!(inside.len(), 3, "the flat art and two hidden sublayers (grouped {grouped})");
    for (sublayer, fills, object) in [(inside[1], 1, alone), (inside[2], 0, hidden)] {
        let kept = node(&s, sublayer);
        assert_eq!((kept.is_layer(), kept.visible, kept.appearance.items.len()), (true, false, fills));
        let around = s.doc().unwrap().doc.ancestry(NodeId(object)).unwrap();
        assert!(around.contains(&NodeId(sublayer)), "the hidden object is kept in it");
    }
    let flat = picture(&s);
    run(&mut s, "layer.setProps", json!({"ids": [inside[2]], "visible": true}));
    assert!(changed(&flat, &picture(&s)) < 0.001, "showing the sublayer alone paints nothing");
}

/// Hidden art in a clip group with nothing to clip by stays clipped away when it is shown after
/// the layer is flattened: a clip group with an empty group for a clipping path, and one that clips
/// to where a rectangle and a guide overlap.
#[test]
fn hidden_objects_of_an_empty_clip_stay_clipped() {
    let _settings = settings_lock();
    for guide in [false, true] {
        check_empty_clip(guide);
    }
}

fn check_empty_clip(guide: bool) {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    rect(&mut s, 120.0, 20.0, 60.0, 60.0, "#0000ff");
    let clip = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
    let hidden = rect(&mut s, 30.0, 30.0, 20.0, 20.0, "#0000ff");
    run(&mut s, "select.set", json!({"ids": [clip, hidden]}));
    run(&mut s, "object.group", json!({}));
    s.edit("Clip by nothing", |d, _| {
        let group = d.parent_of(NodeId(clip)).unwrap();
        d.node_mut(group).unwrap().set_clips(true);
        let mut members = vec![];
        if guide {
            for guide in [false, true] {
                let mut member = d.node(NodeId(clip)).unwrap().clone();
                member.id = d.alloc_id();
                if let NodeKind::Path { guide: is_guide, .. } = &mut member.kind {
                    *is_guide = guide;
                }
                members.push(std::sync::Arc::new(member));
            }
        }
        let mut nothing = Node::group(NodeId(clip), members);
        nothing.extras_mut().clip_intersect = guide;
        nothing.set_clipping_path(true);
        *d.node_mut(NodeId(clip)).unwrap() = nothing;
        Ok(())
    })
    .unwrap();
    run(&mut s, "transparency.set", json!({"ids": [layer], "opacity": 50}));
    run(&mut s, "layer.setProps", json!({"ids": [hidden], "visible": false}));
    flatten(&mut s, json!({"ids": [layer]}));
    let copy = node(&s, s.doc().unwrap().doc.parent_of(NodeId(hidden)).unwrap().0);
    assert!(copy.clips(), "the copy of the clip group still clips");
    let flat = picture(&s);
    let sublayer = held(&s, layer)[1];
    run(&mut s, "layer.setProps", json!({"ids": [sublayer, hidden], "visible": true}));
    assert!(changed(&flat, &picture(&s)) < 0.001, "nothing shows inside an empty clipping path");
}

/// A hidden object in the group that clips a flattened layer stays, in a copy of that group in the
/// hidden sublayer, inside the region of the group's visible object.
#[test]
fn hidden_objects_of_a_clipping_group_stay() {
    let _settings = settings_lock();
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    let region = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#000000");
    let hidden = rect(&mut s, 60.0, 20.0, 60.0, 60.0, "#0000ff");
    run(&mut s, "select.set", json!({"ids": [region, hidden]}));
    run(&mut s, "object.group", json!({}));
    let group = s.doc().unwrap().doc.parent_of(NodeId(region)).unwrap();
    let art = rect(&mut s, 0.0, 0.0, 160.0, 160.0, "#ff0000");
    s.edit("Clip by the group", |d, _| {
        d.node_mut(NodeId(layer)).unwrap().set_clips(true);
        d.node_mut(group).unwrap().set_clipping_path(true);
        Ok(())
    })
    .unwrap();
    assert_eq!(held(&s, layer), [group.0, art], "the group is the clipping path");
    run(&mut s, "transparency.set", json!({"ids": [layer], "opacity": 50}));
    run(&mut s, "layer.setProps", json!({"ids": [hidden], "visible": false}));
    let before = picture(&s);

    let (ids, _, _) = flatten(&mut s, json!({"ids": [layer], "preset": "high"}));
    assert!(exists(&s, hidden) && !exists(&s, art) && !exists(&s, region), "only the hidden object is kept");
    let inside = held(&s, layer);
    assert_eq!((inside.len(), inside[0]), (2, ids[0]), "the flat art and the hidden sublayer");
    assert!(node(&s, inside[1]).clips());
    let copy = s.doc().unwrap().doc.parent_of(NodeId(hidden)).unwrap();
    assert_eq!(s.doc().unwrap().doc.parent_of(copy), Some(NodeId(inside[1])), "a copy of the group in the hidden sublayer");
    assert!(!node(&s, copy.0).is_clipping_path() && !node(&s, hidden).visible);
    let after = picture(&s);
    assert!(changed(&before, &after) < 0.01, "the picture changed");

    run(&mut s, "layer.setProps", json!({"ids": [inside[1], hidden], "visible": true}));
    let shown = picture(&s);
    assert_ne!(pixel(&shown, Point::new(70.0, 50.0)), pixel(&after, Point::new(70.0, 50.0)), "the object shows inside the region");
    assert_eq!(pixel(&shown, Point::new(100.0, 50.0)), [255, 255, 255], "and not outside it");
}

/// The overprint options change the art of a layer with its own opacity that paints nothing, as
/// they change art in other layers, and the layer keeps its opacity. A layer that holds nothing but
/// a stroke flattens with its opacity.
#[test]
fn the_options_change_the_art_of_a_layer_that_paints_nothing() {
    let _settings = settings_lock();
    for paints in [false, true] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id.0;
        let art = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
        if paints {
            run(&mut s, "paint.setFill", json!({"none": true, "ids": [art]}));
            run(&mut s, "paint.setStroke", json!({"color": "#0000ff", "ids": [art]}));
            run(&mut s, "stroke.set", json!({"ids": [art], "weight": 8}));
        } else {
            s.edit("Hide the fill", |d, _| {
                let fill = vectorcraft_doc::FillLayer {
                    visible: false,
                    overprint: true,
                    ..vectorcraft_doc::FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)))
                };
                d.node_mut(NodeId(art)).unwrap().appearance.items = vec![AppearanceItem::Fill(fill)];
                Ok(())
            })
            .unwrap();
        }
        run(&mut s, "transparency.set", json!({"ids": [layer], "opacity": 50}));
        for preserve in [true, false] {
            let steps = s.doc().unwrap().history.undo.len();
            let params = json!({"ids": [layer], "preserveOverprints": preserve, "highlight": "allAffected"});
            let regions = run(&mut s, "flattener.preview", params)["regions"].clone();
            let shown: Vec<u64> = regions.as_array().unwrap().iter().filter_map(|r| r["id"].as_u64()).collect();
            let affected = if paints { vec![layer] } else { [art].into_iter().filter(|_| !preserve).collect() };
            assert_eq!(shown, affected, "preserve {preserve}: the preview reports what the command changes");
            let (ids, vector, _) = flatten(&mut s, json!({"ids": [layer], "preserveOverprints": preserve, "strokesToOutlines": true}));
            if paints {
                assert!(vector > 0 && !exists(&s, art), "the stroke is flat art");
                assert_eq!(node(&s, layer).opacity, 1.0);
                break;
            }
            assert_eq!(ids, [art], "preserve {preserve}");
            assert_eq!(node(&s, art).appearance.items[0].overprint(), preserve, "preserve {preserve}");
            assert_eq!(s.doc().unwrap().history.undo.len(), steps + usize::from(!preserve), "preserve {preserve}");
            assert_eq!(node(&s, layer).opacity, 0.5, "preserve {preserve}");
        }
    }
}

/// Two overlapping layers in Multiply look the same flattened, also when a selected Repeat source
/// is placed and outlined with them.
#[test]
fn layers_that_blend_with_each_other_flatten_together() {
    let _settings = settings_lock();
    for repeat in [false, true] {
        let mut s = session();
        let lower = s.doc().unwrap().doc.layers[0].id.0;
        rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#0000ff");
        let upper = run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap();
        rect(&mut s, 50.0, 20.0, 60.0, 60.0, "#ff0000");
        run(&mut s, "transparency.set", json!({"ids": [lower, upper], "blend": "Multiply"}));
        let mut targets = vec![lower, upper];
        if repeat {
            run(&mut s, "layer.new", json!({}));
            targets.push(run(&mut s, "text.create", json!({"x": 20, "y": 170, "text": "Hi", "size": 24}))["id"].as_u64().unwrap());
            run(&mut s, "object.group", json!({}));
            run(&mut s, "object.repeat.grid", json!({"rows": 1, "cols": 2, "hSpacing": 10}));
        }
        let before = picture(&s);
        assert_eq!(pixel(&before, Point::new(65.0, 50.0)), [0, 0, 0], "blue and red multiply to black");

        flatten(&mut s, json!({"ids": targets, "preset": "high", "textToOutlines": repeat}));
        let after = picture(&s);
        for x in [35.0, 65.0, 95.0] {
            assert_eq!(pixel(&after, Point::new(x, 50.0)), pixel(&before, Point::new(x, 50.0)), "repeat {repeat}: at {x}");
        }
        for layer in [lower, upper] {
            assert!(!node(&s, layer).shows_own_transparency(), "repeat {repeat}");
        }
        assert_eq!((held(&s, lower).len(), held(&s, upper).len()), (0, 1), "repeat {repeat}: the flat art is in the upper layer");
    }
}

/// A layer that holds visible locked art, in a group too, keeps its own opacity, and the locked art
/// stays, also in a group with no transparency of its own.
#[test]
fn a_layer_with_locked_art_keeps_its_own_opacity() {
    let _settings = settings_lock();
    for grouped in [false, true] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id.0;
        let shown = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
        let locked = rect(&mut s, 120.0, 120.0, 60.0, 60.0, "#0000ff");
        if grouped {
            // The locked object is two groups deep, with an unlocked one in each.
            for y in [20.0, 60.0] {
                let beside = rect(&mut s, 120.0, y, 20.0, 20.0, "#20a040");
                let doc = &s.doc().unwrap().doc;
                let held = doc.parent_of(NodeId(locked)).filter(|p| p.0 != layer).map_or(locked, |p| p.0);
                run(&mut s, "select.set", json!({"ids": [held, beside]}));
                run(&mut s, "object.group", json!({}));
            }
        }
        for id in [shown, layer] {
            run(&mut s, "transparency.set", json!({"ids": [id], "opacity": 50}));
        }
        run(&mut s, "object.lock", json!({"ids": [locked]}));
        assert!(node(&s, locked).locked);
        flatten(&mut s, json!({"ids": [layer]}));
        assert_eq!(node(&s, layer).opacity, 0.5, "grouped: {grouped}");
        assert!(exists(&s, locked) && !exists(&s, shown), "grouped: {grouped}: the unlocked art is flattened in the layer");
    }
}

/// A layer at 0% opacity and a template layer keep their art and their own opacity.
#[test]
fn a_hidden_look_or_template_layer_keeps_its_art() {
    let _settings = settings_lock();
    for (opacity, template) in [(0, false), (50, true)] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id.0;
        let art = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
        run(&mut s, "transparency.set", json!({"ids": [layer], "opacity": opacity}));
        if template {
            run(&mut s, "layer.setProps", json!({"id": layer, "template": true}));
            run(&mut s, "layer.setProps", json!({"id": layer, "locked": false}));
        }
        let before = s.doc().unwrap().doc.layers.clone();
        let (ids, _, _) = flatten(&mut s, json!({"ids": [layer], "balance": 0}));
        assert_eq!(ids, [art], "opacity {opacity}");
        assert_eq!(s.doc().unwrap().doc.layers, before, "opacity {opacity}");
    }
}

/// A layer that holds a sublayer at 0% opacity, inside another sublayer too, keeps its own opacity,
/// and the sublayer stays with its art and its opacity.
#[test]
fn a_layer_with_a_sublayer_at_zero_opacity_keeps_its_own_opacity() {
    let _settings = settings_lock();
    for nested in [false, true] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id.0;
        let red = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
        let mut parent = layer;
        for _ in 0..=usize::from(nested) {
            parent = run(&mut s, "layer.newSublayer", json!({"parent": parent}))["id"].as_u64().unwrap();
        }
        run(&mut s, "layer.setCurrent", json!({"id": parent}));
        let faint = rect(&mut s, 40.0, 40.0, 60.0, 60.0, "#0000ff");
        for (id, opacity) in [(parent, 0), (layer, 50)] {
            run(&mut s, "transparency.set", json!({"ids": [id], "opacity": opacity}));
        }
        let before = s.doc().unwrap().doc.layers.clone();
        let (mut ids, _, _) = flatten(&mut s, json!({"ids": [layer]}));
        ids.sort_unstable();
        assert_eq!(ids, [red, faint], "nested {nested}: the layer stands for the art in it");
        assert_eq!(s.doc().unwrap().doc.layers, before, "nested {nested}");
    }
}

/// A layer that flattens with its own opacity and does not print stays apart from an object over it
/// in a layer that prints, which stays as it is. In a layer that prints, they flatten together.
#[test]
fn a_flattened_layer_stays_out_of_a_layer_that_prints() {
    let _settings = settings_lock();
    for prints in [false, true] {
        let mut s = session();
        let lower = s.doc().unwrap().doc.layers[0].id.0;
        let red = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
        let upper = run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap();
        run(&mut s, "layer.setCurrent", json!({"id": upper}));
        let blue = rect(&mut s, 40.0, 40.0, 60.0, 60.0, "#0000ff");
        run(&mut s, "transparency.set", json!({"ids": [lower], "opacity": 50}));
        run(&mut s, "layer.setProps", json!({"id": lower, "printable": prints}));
        // The whole document flattens as an export flattens it, which puts no art back in layers.
        for (mut params, together) in [(json!({"ids": [lower, blue]}), prints), (json!({}), true)] {
            params["highlight"] = json!("allAffected");
            let regions = run(&mut s, "flattener.preview", params)["regions"].clone();
            let shown: Vec<u64> = regions.as_array().unwrap().iter().filter_map(|r| r["id"].as_u64()).collect();
            assert!(shown.contains(&lower), "prints {prints}: {shown:?}");
            assert_eq!(shown.contains(&blue), together, "prints {prints}: the preview of the object over it");
        }
        let before = picture(&s);
        flatten(&mut s, json!({"ids": [lower, blue], "preset": "high"}));
        assert!(!exists(&s, red), "prints {prints}: the layer is flat");
        assert_eq!(exists(&s, blue), !prints, "prints {prints}: the object over it");
        assert_eq!(held(&s, lower).len(), usize::from(!prints), "prints {prints}: the flat art of the layer that doesn't print stays in it");
        assert_eq!(held(&s, upper).len(), 1, "prints {prints}");
        assert!(changed(&before, &picture(&s)) < 0.01, "prints {prints}: the picture changed");
    }
}

/// Opaque art over a layer that flattens with its own opacity stays as it is where its layer does not
/// print, or has opacity, and the object over that art does too. In a layer that prints as the others
/// do, all of them flatten together.
#[test]
fn opaque_art_over_a_flattened_layer_stays_in_a_layer_that_differs() {
    let _settings = settings_lock();
    for middle_layer in ["alike", "print off", "faded"] {
        let mut s = session();
        let lower = s.doc().unwrap().doc.layers[0].id.0;
        let red = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
        let middle = run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap();
        run(&mut s, "layer.setCurrent", json!({"id": middle}));
        let green = rect(&mut s, 40.0, 40.0, 60.0, 60.0, "#00ff00");
        let upper = run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap();
        run(&mut s, "layer.setCurrent", json!({"id": upper}));
        let blue = rect(&mut s, 60.0, 60.0, 60.0, 60.0, "#0000ff");
        run(&mut s, "transparency.set", json!({"ids": [lower], "opacity": 50}));
        match middle_layer {
            "print off" => _ = run(&mut s, "layer.setProps", json!({"id": middle, "printable": false})),
            "faded" => _ = run(&mut s, "transparency.set", json!({"ids": [middle], "opacity": 50})),
            _ => {}
        }
        let before = picture(&s);
        flatten(&mut s, json!({"ids": [lower, green, blue], "preset": "high"}));
        assert!(!exists(&s, red), "{middle_layer}: the lower layer is flat");
        assert_eq!(node(&s, lower).opacity, 1.0, "{middle_layer}");
        let apart = middle_layer != "alike";
        assert_eq!(held(&s, middle) == [green], apart, "{middle_layer}: the opaque art in the middle layer");
        assert_eq!(held(&s, upper) == [blue], apart, "{middle_layer}: the object over it");
        assert!(changed(&before, &picture(&s)) < 0.01, "{middle_layer}: the picture changed");
    }
}

/// Opaque art over a flattened layer and over see-through art of another layer stays as it is where
/// its layer does not print, or has opacity: the see-through art is flattened in its own layer.
#[test]
fn see_through_art_stays_out_of_a_layer_that_differs_over_it() {
    let _settings = settings_lock();
    for faded in [false, true] {
        let mut s = session();
        let lower = s.doc().unwrap().doc.layers[0].id.0;
        rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
        let mut layers = vec![];
        for (at, color) in [(40.0, "#ff8000"), (50.0, "#00ff00"), (60.0, "#0000ff")] {
            let layer = run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap();
            run(&mut s, "layer.setCurrent", json!({"id": layer}));
            layers.push((layer, rect(&mut s, at, at, 60.0, 60.0, color)));
        }
        let [(between, orange), (middle, green), (upper, blue)] = layers[..] else { panic!("three layers") };
        run(&mut s, "transparency.set", json!({"ids": [lower, orange], "opacity": 50}));
        if faded {
            run(&mut s, "transparency.set", json!({"ids": [middle], "opacity": 50}));
        } else {
            run(&mut s, "layer.setProps", json!({"id": middle, "printable": false}));
        }
        let before = picture(&s);
        flatten(&mut s, json!({"ids": [lower, orange, green, blue], "preset": "high"}));
        assert!(!exists(&s, orange) && !held(&s, between).is_empty(), "faded {faded}: the see-through art is flat in its own layer");
        assert_eq!((held(&s, middle), held(&s, upper)), (vec![green], vec![blue]), "faded {faded}: the opaque art over it");
        assert!(changed(&before, &picture(&s)) < 0.01, "faded {faded}: the picture changed");
    }
}

/// Opaque art over a flattened layer keeps its place over the art of another group that is moved up
/// to a place between it and the topmost object, also with more such art over that place.
#[test]
fn opaque_art_over_a_flattened_layer_stays_over_another_group() {
    let _settings = settings_lock();
    for more in [false, true] {
        let mut s = session();
        let lower = s.doc().unwrap().doc.layers[0].id.0;
        rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
        // The green art covers the red and the gray; the see-through orange touches the gray alone,
        // and the art over the orange touches the red alone.
        let mut over = vec![(100.0, 20.0, "#808080"), (60.0, 20.0, "#00ff00"), (140.0, 20.0, "#ff8000"), (0.0, 50.0, "#0000ff")];
        if more {
            over.insert(3, (0.0, 0.0, "#00ff00"));
        }
        let mut art = vec![];
        for (x, y, color) in over {
            let layer = run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap();
            run(&mut s, "layer.setCurrent", json!({"id": layer}));
            art.push(rect(&mut s, x, y, 50.0, 50.0, color));
            run(&mut s, "layer.setProps", json!({"id": layer, "printable": color != "#00ff00"}));
        }
        run(&mut s, "transparency.set", json!({"ids": [lower, art[2]], "opacity": 50}));
        let before = picture(&s);
        let shared = Point::new(105.0, 40.0);
        assert_eq!(pixel(&before, shared), [0, 255, 0], "more {more}: the green art is over the gray");
        let orange = art[2];
        art.push(lower);
        flatten(&mut s, json!({"ids": art, "preset": "high"}));
        assert!(!exists(&s, orange), "more {more}: the orange art is flat");
        assert_eq!(pixel(&picture(&s), shared), [0, 255, 0], "more {more}");
        assert!(changed(&before, &picture(&s)) < 0.01, "more {more}: the picture changed");
    }
}

/// Opaque art over a clipping layer whose clipping path paints with opacity stays out of the preview
/// by `ids` where its layer does not print. The whole document flattens as an export flattens it.
#[test]
fn a_preview_leaves_out_opaque_art_over_a_clipping_layer_by_id_only() {
    let _settings = settings_lock();
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
    let path = rect(&mut s, 30.0, 30.0, 120.0, 120.0, "#20a040");
    run(&mut s, "layer.clippingMask.toggle", json!({"id": layer}));
    run(&mut s, "paint.setFill", json!({"color": "#20a040", "ids": [path]}));
    run(&mut s, "transparency.set", json!({"ids": [path], "opacity": 50}));
    let mut over = vec![];
    for (at, prints) in [(40.0, false), (60.0, true)] {
        let upper = run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap();
        run(&mut s, "layer.setCurrent", json!({"id": upper}));
        over.push(rect(&mut s, at, at, 60.0, 60.0, "#0000ff"));
        run(&mut s, "layer.setProps", json!({"id": upper, "printable": prints}));
    }
    for (mut params, whole) in [(json!({"ids": [layer, over[0], over[1]]}), false), (json!({}), true)] {
        params["highlight"] = json!("allAffected");
        let regions = run(&mut s, "flattener.preview", params)["regions"].clone();
        let shown: Vec<u64> = regions.as_array().unwrap().iter().filter_map(|r| r["id"].as_u64()).collect();
        assert!(shown.contains(&layer), "whole document {whole}: {shown:?}");
        for id in &over {
            assert_eq!(shown.contains(id), whole, "whole document {whole}: {shown:?}");
        }
    }
}

/// The see-through paint of a clipping layer's clipping path flattens with all of the layer's art, a
/// sublayer with its own opacity included. A clipping layer with its own opacity flattens whole.
#[test]
fn a_clipping_layer_flattens_with_sublayers_that_flatten_whole() {
    let _settings = settings_lock();
    for faded in [false, true] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id.0;
        let red = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
        let path = rect(&mut s, 30.0, 30.0, 120.0, 120.0, "#20a040");
        run(&mut s, "layer.clippingMask.toggle", json!({"id": layer}));
        run(&mut s, "paint.setFill", json!({"color": "#20a040", "ids": [path]}));
        run(&mut s, "transparency.set", json!({"ids": [path], "opacity": 50}));
        let sublayer = run(&mut s, "layer.newSublayer", json!({"parent": layer}))["id"].as_u64().unwrap();
        run(&mut s, "layer.setCurrent", json!({"id": sublayer}));
        let blue = rect(&mut s, 60.0, 60.0, 60.0, 60.0, "#0000ff");
        run(&mut s, "transparency.set", json!({"ids": [sublayer], "opacity": 50}));
        if faded {
            run(&mut s, "transparency.set", json!({"ids": [layer], "opacity": 50}));
        }
        assert!(node(&s, layer).clips(), "faded {faded}");
        let before = picture(&s);
        flatten(&mut s, json!({"ids": [layer], "preset": "high"}));
        for id in [red, path, sublayer, blue] {
            assert!(!exists(&s, id), "faded {faded}: all of the layer is flat");
        }
        let layer = node(&s, layer);
        assert_eq!((layer.clips(), layer.opacity), (false, 1.0), "faded {faded}");
        // Points in each area, away from the edges, which an image resamples.
        let after = picture(&s);
        for (x, y) in [(25.0, 25.0), (50.0, 50.0), (70.0, 70.0), (100.0, 100.0), (135.0, 135.0), (170.0, 170.0)] {
            let (was, is) = (pixel(&before, Point::new(x, y)), pixel(&after, Point::new(x, y)));
            let off = was.iter().zip(is).map(|(a, b)| a.abs_diff(b)).max();
            assert!(off.is_some_and(|off| off <= 2), "faded {faded}, at {x}, {y}: {was:?} became {is:?}");
        }
    }
}

/// Without `ids`, a targeted layer adds no art that isn't selected: a template sublayer stays.
#[test]
fn a_targeted_layer_leaves_its_template_sublayer() {
    let _settings = settings_lock();
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    let red = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
    let sublayer = run(&mut s, "layer.newSublayer", json!({"parent": layer}))["id"].as_u64().unwrap();
    let sketch = rect(&mut s, 120.0, 120.0, 60.0, 60.0, "#0000ff");
    for id in [red, sketch, layer] {
        run(&mut s, "transparency.set", json!({"ids": [id], "opacity": 50}));
    }
    run(&mut s, "layer.setProps", json!({"id": sublayer, "template": true}));
    run(&mut s, "layer.setProps", json!({"id": sublayer, "locked": false}));
    run(&mut s, "layer.target", json!({"id": layer}));
    flatten(&mut s, json!({}));
    assert!(exists(&s, sketch) && !exists(&s, red));
    assert_eq!(node(&s, layer).opacity, 0.5);
}

#[test]
fn flattened_constant_gradients_ignore_redundant_source_stops() {
    let _settings = settings_lock();
    for varying in [false, true] {
        let mut s = session();
        let g = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#000000");
        let stops: Vec<_> = (0..300)
            .map(|i| {
                json!({"offset": f64::from(i) / 299.0,
            "color": if varying && i % 2 == 0 { "#0000ff" } else { "#ff0000" }})
            })
            .collect();
        run(&mut s, "paint.setFill", json!({"ids": [g], "gradient": {"kind": "linear", "stops": stops}}));
        run(&mut s, "transparency.set", json!({"ids": [g], "opacity": 50}));
        let before = picture(&s);
        let (ids, _, rasterized) = flatten(&mut s, json!({"ids": [g], "preset": "high", "clipComplexRegions": true}));
        if varying {
            assert!(rasterized > 0, "a genuinely large output still uses an image");
        } else {
            assert_eq!(rasterized, 0);
            assert!(region_gradients(&s, ids[0]).is_empty(), "one solid color");
            assert!(changed(&before, &picture(&s)) < 0.005);
        }
    }
}

#[test]
fn flattened_knockout_coverage_does_not_hide_a_sharp_blend() {
    let _settings = settings_lock();
    for knockout in ["on", "off"] {
        let mut s = session();
        let g = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#000000");
        red_to_blue(&mut s, g, "linear");
        let difference = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#202020");
        run(&mut s, "transparency.set", json!({"ids": [difference], "blend": "Difference"}));
        let blue = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#0000ff");
        let white = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#ffffff");
        run(&mut s, "transparency.set", json!({"ids": [white], "opacity": 50}));
        let group = run(&mut s, "object.group", json!({"ids": [blue, white]}))["id"].as_u64().unwrap();
        run(&mut s, "transparency.set", json!({"ids": [group], "isolate": true, "knockout": knockout}));
        let before = picture(&s);
        let (_, _, rasterized) = flatten(&mut s, json!({"ids": [g, difference, group], "preset": "high"}));
        assert_eq!(rasterized > 0, knockout == "on", "{knockout}");
        assert!(changed(&before, &picture(&s)) < 0.005, "{knockout}");
    }
}

#[test]
fn flattened_solid_cover_keeps_its_spot_and_overprint() {
    let _settings = settings_lock();
    for (opacity, preserve) in [(100, true), (50, true), (100, false)] {
        let mut s = session();
        let g = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#000000");
        red_to_blue(&mut s, g, "linear");
        if opacity == 50 {
            let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#ff0000"}]);
            run(&mut s, "paint.setFill", json!({"ids": [g], "gradient": {"kind": "linear", "stops": stops}}));
        }
        run(&mut s, "transparency.set", json!({"ids": [g], "opacity": 50}));
        let cover = rect(&mut s, 80.0, 10.0, 110.0, 100.0, "#000000");
        run(&mut s, "swatch.new", json!({"name": "Test Ink", "color": {"c": 0, "m": 100, "y": 50, "k": 0}, "spot": true}));
        run(&mut s, "paint.setFill", json!({"ids": [cover], "swatch": "Test Ink"}));
        run(&mut s, "object.setOverprint", json!({"ids": [cover], "fill": true}));
        run(&mut s, "transparency.set", json!({"ids": [cover], "opacity": opacity}));
        let original = node(&s, cover).appearance.items[0].paint().clone();
        let (ids, _, rasterized) = flatten(&mut s, json!({"ids": [g, cover], "preset": "high", "preserveOverprints": preserve}));
        assert_eq!(rasterized, 0);
        let r = regions(&s, ids[0]).into_iter().find(|r| outline(r).winding(Point::new(100.0, 60.0)) != 0).unwrap();
        let AppearanceItem::Fill(f) = &r.appearance.items[0] else { panic!("fill") };
        assert!(matches!(f.paint, Paint::Solid { .. }), "constant composites stay solid");
        let keep_original = opacity == 100 && preserve;
        assert_eq!(f.paint == original, keep_original);
        assert_eq!(f.overprint, keep_original);
    }
}

#[test]
fn flattened_near_duplicate_endpoint_uses_the_emitted_span_color() {
    let _settings = settings_lock();
    let mut s = session();
    let g = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#000000");
    red_to_blue(&mut s, g, "linear");
    {
        let n = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(NodeId(g)).unwrap();
        let AppearanceItem::Fill(f) = &mut n.appearance.items[0] else { panic!("fill") };
        let Paint::Gradient(p) = &mut f.paint else { panic!("gradient") };
        p.gradient.stops = vec![
            vectorcraft_color::GradientStop::new(0.0, Color::rgb(1.0, 1.0, 1.0)),
            vectorcraft_color::GradientStop::new(0.0, Color::rgb(0.9964, 1.0, 1.0)),
            vectorcraft_color::GradientStop { opacity: 0.2, ..vectorcraft_color::GradientStop::new(1.0, Color::rgb(0.982, 1.0, 1.0)) },
        ];
    }
    let (ids, _, rasterized) = flatten(&mut s, json!({"ids": [g], "preset": "high"}));
    assert_eq!(rasterized, 0);
    let [grad] = &region_gradients(&s, ids[0])[..] else { panic!("one gradient") };
    let ramp = vectorcraft_color::gradient::Ramp::new(&grad.gradient, &Color::to_rgb);
    for i in 1..100 {
        let t = i as f32 / 100.0;
        let red = 0.9964 + (0.982 - 0.9964) * t;
        let alpha = 1.0 - 0.8 * t;
        let want = red * alpha + 1.0 - alpha;
        assert!((ramp.at(t)[0] - want).abs() <= 1.0 / 255.0, "at {t}: {:?}, expected {want}", ramp.at(t));
    }
}

#[test]
fn flattened_spread_gradients_rasterize_when_writer_runs_are_capped() {
    let _settings = settings_lock();
    for kind in ["linear", "radial"] {
        for spread in ["repeat", "reflect", "pad"] {
            for repeats in [1, 100] {
                let mut s = session();
                let g = rect(&mut s, 10.0, 10.0, 300.0, 30.0, "#000000");
                run(
                    &mut s,
                    "paint.setFill",
                    json!({"ids": [g], "gradient": {
                        "kind": kind, "spread": spread, "repeats": repeats, "start": [10, 25], "end": [110, 25],
                        "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]
                    }}),
                );
                run(&mut s, "transparency.set", json!({"ids": [g], "opacity": 50}));
                let (ids, _, rasterized) = flatten(&mut s, json!({"ids": [g], "preset": "high"}));
                let capped = spread != "pad" && repeats == 100;
                assert_eq!(rasterized > 0, capped, "{kind} {spread} {repeats}");
                assert_eq!(region_gradients(&s, ids[0]).is_empty(), capped);
            }
        }
    }
    // Runs can fit while their combined stops exceed the writer's separate stop budget.
    for count in [2, 100] {
        let mut s = session();
        let g = rect(&mut s, 0.0, 10.0, 200.0, 30.0, "#000000");
        let stops: Vec<_> = (0..count)
            .map(|i| {
                json!({"offset": i as f64 / (count - 1) as f64,
            "color": if i % 2 == 0 { "#ff0000" } else { "#0000ff" }})
            })
            .collect();
        run(
            &mut s,
            "paint.setFill",
            json!({"ids": [g], "gradient": {"kind": "linear", "spread": "repeat", "repeats": 100,
            "start": [0, 25], "end": [100, 25], "stops": stops}}),
        );
        run(&mut s, "transparency.set", json!({"ids": [g], "opacity": 50}));
        let (_, _, rasterized) = flatten(&mut s, json!({"ids": [g], "preset": "high"}));
        assert_eq!(rasterized > 0, count > 2, "{count} stops in each of 200 runs");
    }
}

#[test]
fn flattened_gradients_keep_overprint_only_for_unchanged_source_samples() {
    let _settings = settings_lock();
    for mode in ["rgb", "cmyk"] {
        for constant in [false, true] {
            for (preserve, alpha, opacity, backdrop) in
                [(true, false, 100, false), (false, false, 100, false), (true, false, 50, false), (true, true, 50, false), (true, true, 50, true)]
            {
                let mut s = session();
                run(&mut s, "file.new", json!({"width": 200, "height": 200, "colorMode": mode}));
                let mut inputs = vec![];
                if backdrop {
                    inputs.push(rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#00ff00"));
                }
                let g = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#000000");
                run(
                    &mut s,
                    "paint.setFill",
                    json!({"ids": [g], "gradient": {"kind": "linear", "stops": [
            {"offset": 0, "color": "#ff0000", "opacity": opacity}, {"offset": 1, "color": if constant {"#ff0000"} else {"#0000ff"}, "opacity": opacity}]}}),
                );
                run(&mut s, "object.setOverprint", json!({"ids": [g], "fill": true}));
                // This disjoint child makes the group require flattening without altering the gradient.
                let trigger = rect(&mut s, 10.0, 150.0, 20.0, 20.0, "#000000");
                run(&mut s, "transparency.set", json!({"ids": [trigger], "opacity": 50}));
                inputs.extend([g, trigger]);
                let group = run(&mut s, "object.group", json!({"ids": inputs}))["id"].as_u64().unwrap();
                let (ids, _, rasterized) =
                    flatten(&mut s, json!({"ids": [group], "preset": "high", "preserveOverprints": preserve, "preserveAlpha": alpha}));
                assert_eq!(rasterized, 0);
                let kept: Vec<_> = regions(&s, ids[0])
                    .into_iter()
                    .filter_map(|r| match &r.appearance.items[0] {
                        AppearanceItem::Fill(f) if outline(&r).winding(Point::new(100.0, 60.0)) != 0 => Some(f.overprint),
                        _ => None,
                    })
                    .collect();
                assert!(!kept.is_empty());
                assert!(
                    kept.iter().all(|v| *v == (preserve && (opacity == 100 || alpha) && !backdrop)),
                    "{preserve} {alpha} {opacity} {backdrop}: {kept:?}"
                );
            }
        }
    }
}

#[test]
fn flattened_clipping_paint_keeps_the_rendered_gradient_colors() {
    let _settings = settings_lock();
    for layer in [false, true] {
        for paint in ["none", "fill", "stroke", "both"] {
            for hidden in [false, true] {
                let mut s = session();
                let g = rect(&mut s, 20.0, 20.0, 160.0, 160.0, "#000000");
                red_to_blue(&mut s, g, "linear");
                run(&mut s, "transparency.set", json!({"ids": [g], "opacity": 50}));
                let clip = rect(&mut s, 40.0, 40.0, 120.0, 120.0, "#000000");
                let group = run(&mut s, "object.clippingMask.make", json!({"ids": [g, clip]}))["id"].as_u64().unwrap();
                if paint == "fill" || paint == "both" {
                    run(&mut s, "paint.setFill", json!({"ids": [clip], "color": "#00ff00"}));
                }
                if paint == "stroke" || paint == "both" {
                    run(&mut s, "paint.setStroke", json!({"ids": [clip], "color": "#00ff00"}));
                    run(&mut s, "stroke.set", json!({"ids": [clip], "weight": 16}));
                }
                let inner = group;
                let group = if hidden {
                    let outer = rect(&mut s, 0.0, 0.0, 10.0, 10.0, "#000000");
                    run(&mut s, "object.clippingMask.make", json!({"ids": [group, outer]}))["id"].as_u64().unwrap()
                } else {
                    group
                };
                if layer {
                    let mut kind = s.doc().unwrap().doc.layers[0].kind.clone();
                    let NodeKind::Layer { children, clip: clips, .. } = &mut kind else { panic!("layer") };
                    let mut child = node(&s, inner);
                    *children = child.children().unwrap().to_vec();
                    *clips = true;
                    child.kind = kind;
                    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
                    child.id = d.alloc_id();
                    d.node_mut(NodeId(inner)).unwrap().kind = NodeKind::Group { children: vec![std::sync::Arc::new(child)], clip: false };
                }
                let before = picture(&s);
                let (ids, _, rasterized) = flatten(&mut s, json!({"ids": [group], "preset": "high"}));
                assert!(changed(&before, &picture(&s)) < 0.005, "layer {layer}, {paint}, hidden {hidden}: clipping paint changed");
                if hidden {
                    assert_eq!(rasterized, 0, "an outer clip hides all the art");
                } else if paint == "none" {
                    assert_eq!(rasterized, 0, "an unpainted clip keeps vector fitting");
                    assert!(!region_gradients(&s, ids[0]).is_empty());
                } else {
                    assert!(rasterized > 0, "painted clips retain the raster fallback");
                }
            }
        }
    }
}

#[test]
fn a_distorted_repeater_with_effects_of_its_own_keeps_its_boundary_effects() {
    let _settings = settings_lock();
    for own in [("distort.transform", json!({"moveV": 90})), ("stylize.dropShadow", json!({}))] {
        for clipped in [false, true] {
            let what = format!("{}, clipped {clipped}", own.0);
            let mut s = session();
            let boundary = rect(&mut s, 0.0, 0.0, 100.0, 100.0, "#ffffff");
            let art = rect(&mut s, 0.0, 0.0, 10.0, 10.0, "#ff0000");
            run(&mut s, "effect.apply", json!({"ids": [boundary], "effect": "distort.transform", "params": {"moveH": 90}}));
            let id = run(&mut s, "object.repeater.make", json!({"ids": [boundary, art], "boundary": boundary}))["id"].as_u64().unwrap();
            run(&mut s, "object.repeater.options", json!({"ids": [id], "distorted": true, "clipped": clipped}));
            // The same effect on the group Expand makes of the Repeater, which carries the boundary's.
            run(&mut s, "object.repeat.expand", json!({"ids": [id]}));
            run(&mut s, "effect.apply", json!({"ids": [id], "effect": own.0, "params": own.1}));
            let expanded = picture(&s);
            run(&mut s, "edit.undo", json!({}));
            run(&mut s, "edit.undo", json!({}));
            run(&mut s, "effect.apply", json!({"ids": [id], "effect": own.0, "params": own.1}));
            assert!(matches!(node(&s, id).kind, NodeKind::Repeat(_)), "{what}: the Repeater is live again");
            let live = picture(&s);
            assert!(changed(&live, &expanded) < 0.005, "{what}: the canvas leaves out the boundary's effect ({})", changed(&live, &expanded));
            let past_boundary =
                (0..200u32).flat_map(|y| (120..200u32).map(move |x| (x, y))).filter(|&(x, y)| live.pixel(x, y)[..3] != [255, 255, 255]).count();
            assert!(past_boundary > 0, "{what}: the boundary's effect moves the copies on the canvas");
            let doc = s.doc().unwrap().doc.clone();
            let baked = vectorcraft_render::effects::bake_document(&doc).unwrap();
            let baked = Renderer::new().render_region(&baked, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
            assert!(changed(&live, &baked) < 0.005, "{what}: the baked copies moved ({})", changed(&live, &baked));
        }
    }
}

/// Flattening for EPS draws a distorted Repeater that did not fit in the export's allowance with
/// its distortion, so the file needs no warning about it.
#[test]
fn flattening_for_eps_keeps_the_distortion_of_a_repeater_that_stays_live() {
    let _settings = settings_lock();
    let mut s = session();
    let boundary = rect(&mut s, 0.0, 0.0, 100.0, 100.0, "#ffffff");
    let art = rect(&mut s, 0.0, 0.0, 10.0, 10.0, "#ff0000");
    run(&mut s, "effect.apply", json!({"ids": [boundary], "effect": "distort.transform", "params": {"moveH": 90}}));
    run(&mut s, "object.repeater.make", json!({"ids": [boundary, art], "boundary": boundary, "distorted": true}));
    let doc = s.doc().unwrap().doc.clone();
    let page = Rect::new(0.0, 0.0, 200.0, 200.0);
    let o = crate::cmd::flatten::FlattenOptions { preserve_alpha: false, ..Default::default() };
    let flat = || crate::cmd::flatten::flatten_expanded_noting_in(&doc, &o, &[page]).unwrap().0;
    let flat = vectorcraft_render::effects::with_repeater_allowance(0, flat).unwrap_or_else(|| panic!("the Repeater is flattened"));
    let live = |l| vectorcraft_render::effects::holds_distorted_repeater(&flat, l, Default::default());
    assert!(!flat.layers.iter().any(|l| live(l)), "no Repeater stays live");
    let drawn = Renderer::new().render_region(&flat, page, 1.0, true);
    let live = picture(&s);
    let past_boundary = (0..200u32).flat_map(|y| (110..200u32).map(move |x| (x, y))).any(|(x, y)| live.pixel(x, y)[..3] != [255, 255, 255]);
    assert!(past_boundary, "the distortion moves the copies past the boundary");
    // The copies become an image, whose edges are sampled again here.
    assert!(changed(&live, &drawn) < 0.05, "the flattened copies moved ({})", changed(&live, &drawn));
}

#[test]
fn a_distorted_repeater_flattens_and_exports_where_its_boundary_effects_draw_the_copies() {
    let _settings = settings_lock();
    let render = |d: &vectorcraft_doc::Document| Renderer::new().render_region(d, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
    for transform in [json!({"moveH": 80}), json!({"moveH": 80, "scaleH": 50, "scaleV": 50})] {
        for clipped in [false, true] {
            let what = format!("{transform}, clipped {clipped}");
            let mut s = session();
            let boundary = rect(&mut s, 0.0, 0.0, 100.0, 100.0, "#ffffff");
            let art = rect(&mut s, 0.0, 0.0, 10.0, 10.0, "#ff0000");
            s.edit("Move Boundary Appearance", |doc, _| {
                doc.node_mut(NodeId(boundary)).unwrap().appearance.effects.push(vectorcraft_doc::Effect {
                    id: "distort.transform".into(),
                    params: transform.clone(),
                    visible: true,
                });
                Ok(())
            })
            .unwrap();
            let id = run(&mut s, "object.repeater.make", json!({"ids": [boundary, art], "boundary": boundary}))["id"].as_u64().unwrap();
            run(&mut s, "object.repeater.options", json!({"ids": [id], "distorted": true, "clipped": clipped}));
            run(&mut s, "transparency.set", json!({"ids": [id], "opacity": 50}));
            run(&mut s, "attributes.set", json!({"ids": [id], "url": "https://example.com/r"}));
            s.edit("Knockout Group", |doc, _| {
                doc.node_mut(NodeId(id)).unwrap().knockout = vectorcraft_doc::Knockout::On;
                Ok(())
            })
            .unwrap();
            let before = picture(&s);
            let past_boundary =
                (0..200u32).flat_map(|y| (110..200u32).map(move |x| (x, y))).filter(|&(x, y)| before.pixel(x, y)[..3] != [255, 255, 255]).count();
            assert!(past_boundary > 0, "{what}: the moved copies draw past the boundary");
            let doc = s.doc().unwrap().doc.clone();
            let baked = vectorcraft_render::effects::bake_document(&doc).unwrap();
            let copies = baked.node(NodeId(id)).unwrap();
            assert!(!matches!(copies.kind, NodeKind::Repeat(_)), "{what}: baking expands the Repeater");
            assert_eq!(copies.knockout, vectorcraft_doc::Knockout::Off, "{what}: the copies do not knock each other out");
            // The Repeater draws the distortion it stored, also once the boundary has no effects.
            let mut stored = vectorcraft_doc::Document::clone(&doc);
            stored.node_mut(NodeId(boundary)).unwrap().appearance.effects.clear();
            let baked = vectorcraft_render::effects::bake_document(&stored).unwrap();
            assert!(changed(&before, &render(&baked)) < 0.005, "{what}: the stored distortion is baked");
            let svg = vectorcraft_svg::export(&doc, &Default::default());
            assert!(svg.contains("xlink:href=\"https://example.com/r\""), "{what}: the SVG keeps the Repeater's link");
            let pdf = vectorcraft_pdf::export(&doc, &Default::default()).unwrap();
            for (format, out) in [("SVG", vectorcraft_svg::import(&svg).unwrap()), ("PDF", vectorcraft_pdf::import(&pdf).unwrap())] {
                let exported = render(&out);
                assert!(changed(&before, &exported) < 0.01, "{what}, {format}: the exported copies moved ({})", changed(&before, &exported));
            }
            let (_, _, rasterized) = flatten(&mut s, json!({"ids": [id]}));
            assert_eq!(rasterized, 0, "{what}: the moved copies flatten to vector regions");
            let after = picture(&s);
            assert!(changed(&before, &after) < 0.005, "{what}: the flattened copies moved ({})", changed(&before, &after));
        }
    }
}
