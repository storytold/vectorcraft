//! Groups whose transparency reaches only parts of them. Opaque art that it does not touch stays whole,
//! and each area of it becomes regions or an image on its own.

use craft_geom::{Affine, FillRule, PathData, SubPath, shapes};
use vectorcraft_doc::{Appearance, Document, Knockout, OpacityMask, RepeatSpec, Symbol};

use super::*;

/// `side` by `side` opaque rectangles over the page. Each one is half as wide and high again as its share
/// of the page, so it overlaps those next to it.
fn field(d: &mut Document, side: u32) -> Vec<Arc<Node>> {
    let colors = ["#1d6f8a", "#e9b44c", "#9b2915", "#50a2a7", "#e4d6a7"];
    let pitch = 200.0 / f64::from(side);
    let mut art = vec![];
    for (row, column) in (0..side).flat_map(|row| (0..side).map(move |column| (row, column))) {
        let (x, y) = (f64::from(column) * pitch, f64::from(row) * pitch);
        let color = colors[(column + 2 * row) as usize % colors.len()];
        art.push(Arc::new(solid_art(d, Rect::new(x, y, x + 1.5 * pitch, y + 1.5 * pitch), color, 1.0)));
    }
    art
}

/// A rectangle whose opacity mask lets half of it show.
fn faded(d: &mut Document, bounds: Rect) -> Arc<Node> {
    let mut art = solid_art(d, bounds, "#f02010", 1.0);
    let mask = solid_art(d, bounds, "#808080", 1.0);
    art.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
    Arc::new(art)
}

/// The bounds of the paths in the flattened group `id`.
fn outlines(s: &Session, id: u64) -> Vec<Rect> {
    regions(s, id).iter().filter_map(|n| n.geometric_bounds()).collect()
}

/// The bounds of the images in the flattened group `id`.
fn images(s: &Session, id: u64) -> Vec<Rect> {
    let mut found = vec![];
    node(s, id).walk(&mut |n| {
        if matches!(n.kind, NodeKind::Image(_)) {
            found.extend(n.geometric_bounds());
        }
    });
    found
}

/// Whether one of `images` lies in `area` and at most 2.5 points around it. Masked art can paint a point past its
/// bounds, and an image goes under the paths beside it by a point and has one pixel more, half a point at 144 ppi.
fn lies_in(images: &[Rect], area: Rect) -> bool {
    images.iter().filter(|image| area.inflate(2.5, 2.5).contains_rect(**image)).count() == 1
}

/// The middles of the pixels that [`changed`] counts, each with the most that one of its channels changed.
fn changed_pixels(a: &Rendered, b: &Rendered) -> Vec<(Point, u8)> {
    let places = (0..a.height).flat_map(|y| (0..a.width).map(move |x| (x, y)));
    let most = |x: u32, y: u32| a.pixel(x, y).iter().zip(b.pixel(x, y)).map(|(p, q)| p.abs_diff(q)).max().unwrap_or(0);
    let middle = |x: u32, y: u32| Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5);
    places.map(|(x, y)| (middle(x, y), most(x, y))).filter(|(_, most)| *most > 8).collect()
}

/// The mean color of the nine pixels up to the middle of `square`.
fn middle_color(shown: &Rendered, square: Rect) -> [i32; 3] {
    let middle = square.center();
    let (x, y) = (middle.x as u32, middle.y as u32);
    let pixels = (0..9).map(|i| shown.pixel(x - i % 3, y - i / 3));
    pixels.fold([0; 3], |sum, px| [0, 1, 2].map(|c| sum[c] + i32::from(px[c]))).map(|sum| sum / 9)
}

/// Each of `squares` has the color in `after` that it has in `before`, where the two differ from each
/// other.
fn assert_squares_look_alike(before: &Rendered, after: &Rendered, squares: [Rect; 2], case: &str) {
    let apart = |a: [i32; 3], b: [i32; 3]| (0..3).map(|c| (a[c] - b[c]).abs()).max().unwrap_or(0);
    let [first, second] = squares.map(|square| middle_color(before, square));
    assert!(apart(first, second) > 24, "{case}: the squares show {first:?} and {second:?}");
    for (square, was) in squares.into_iter().zip([first, second]) {
        let is = middle_color(after, square);
        assert!(apart(was, is) <= 8, "{case}: {square:?} showed {was:?} and now {is:?}");
    }
}

/// 2,500 overlapping rectangles split into 9,801 regions, more than the default balance allows. Each of
/// two small faded squares over them becomes an image, and every rectangle that neither touches stays as
/// it was, with the balance at 100 too. With the balance at 0 the whole group is one image.
#[test]
fn opaque_art_stays_whole_beside_small_areas_of_transparency() {
    let _settings = settings_lock();
    // The point that masked art can paint past its bounds ends before the next rectangles.
    let squares = [Rect::new(21.5, 21.5, 30.5, 30.5), Rect::new(151.5, 151.5, 160.5, 160.5)];
    for (balance, rasterized, complex) in [(None, 2, 0), (Some(100), 2, 0), (Some(0), 1, 1)] {
        let mut apart: Vec<Rect> = vec![];
        let mut s = session_with(|d| {
            let mut art = field(d, 50);
            let touched = |r: Rect| squares.iter().any(|square| square.intersect(r).area() > 0.0);
            apart.extend(art.iter().filter_map(|n| n.geometric_bounds()).filter(|r| !touched(*r)));
            art.extend(squares.map(|r| faded(d, r)));
            vec![Arc::new(Node::group(d.alloc_id(), art))]
        });
        assert_eq!(apart.len(), 2_500 - 2 * 16, "each square touches 4 by 4 rectangles");
        let mut options = json!({"lineArtPpi": 144});
        if let Some(balance) = balance {
            options["balance"] = json!(balance);
        }

        let mut preview = options.clone();
        preview["highlight"] = json!("allRasterized");
        let counts = run(&mut s, "flattener.preview", preview)["counts"].clone();
        let counted = (counts["allRasterized"].as_u64(), counts["rasterizedRegions"].as_u64());
        assert_eq!(counted, (Some(rasterized), Some(complex)), "balance {balance:?}: {counts}");

        let before = picture(&s);
        run(&mut s, "select.all", json!({}));
        let (ids, vector, made) = flatten(&mut s, options);
        assert_eq!((ids.len(), made), (1, rasterized), "balance {balance:?}");
        let after = picture(&s);
        let diff = changed(&before, &after);
        assert!(diff < 0.005, "balance {balance:?}: {:.2}% of the pixels changed", diff * 100.0);
        assert_squares_look_alike(&before, &after, squares, &format!("balance {balance:?}"));
        if balance == Some(0) {
            assert_eq!(vector, 0);
            continue;
        }
        let paths = outlines(&s, ids[0]);
        let missing = apart.iter().filter(|r| !paths.contains(r)).count();
        assert_eq!(missing, 0, "balance {balance:?}: rectangles that did not stay whole");
        assert!(vector < 2_600, "balance {balance:?}: {vector} paths");
        let images = images(&s, ids[0]);
        assert!(squares.iter().all(|square| lies_in(&images, *square)), "balance {balance:?}: {images:?}");
    }
}

/// Two stacks of see-through squares lie apart from each other on an opaque page and split it into 121
/// and 3 regions. The balance looks at each stack by itself, with Clip Complex Regions too, and the
/// preview highlights the one that becomes an image. A group whose regions all fit keeps them.
#[test]
fn the_balance_counts_the_regions_of_each_area() {
    let _settings = settings_lock();
    let stack = Rect::new(10.0, 10.0, 75.0, 75.0);
    for (balance, clip, rasterized, vector) in [(40, false, 1, 4), (40, true, 1, 4), (42, false, 0, 125)] {
        let what = format!("balance {balance}, clip {clip}");
        let mut s = session_with(|d| {
            let mut art = vec![Arc::new(solid_art(d, Rect::new(0.0, 0.0, 200.0, 200.0), "#fff5e8", 1.0))];
            for (x, y) in (0..36_u32).map(|i| (10.0 * f64::from(i % 6 + 1), 10.0 * f64::from(i / 6 + 1))) {
                art.push(Arc::new(solid_art(d, Rect::new(x, y, x + 15.0, y + 15.0), "#2060e0", 0.5)));
            }
            for x in [120.0, 140.0] {
                art.push(Arc::new(solid_art(d, Rect::new(x, 140.0, x + 30.0, 180.0), "#e02060", 0.5)));
            }
            art
        });
        let options = json!({"balance": balance, "clipComplexRegions": clip, "lineArtPpi": 144});
        let mut preview = options.clone();
        preview["highlight"] = json!("rasterizedRegions");
        let shown = run(&mut s, "flattener.preview", preview)["regions"].clone();
        let shown = shown.as_array().unwrap();
        assert_eq!(shown.len() as u64, rasterized, "{what}: {shown:?}");
        for area in shown {
            for (side, want) in [("x", 10.0), ("y", 10.0), ("width", 65.0), ("height", 65.0)] {
                let got = area["bounds"][side].as_f64().unwrap();
                assert!((got - want).abs() < 0.01, "{what}: {side} is {got}");
            }
        }

        let before = picture(&s);
        run(&mut s, "select.all", json!({}));
        let (ids, regions, images_made) = flatten(&mut s, options);
        assert_eq!((ids.len(), regions, images_made), (1, vector, rasterized), "{what}");
        assert_eq!(lies_in(&images(&s, ids[0]), stack), rasterized == 1, "{what}");
        let diff = changed(&before, &picture(&s));
        assert!(diff < 0.005, "{what}: {:.2}% of the pixels changed", diff * 100.0);
    }
}

/// The soft edge of an opaque path over a faded child paints only once when the path stays whole, also in
/// the art of a symbol, of a symbol in a symbol and of a repeat.
#[test]
fn a_whole_child_over_an_image_paints_its_edge_once() {
    let _settings = settings_lock();
    let card = Rect::new(60.5, 60.0, 130.0, 130.0);
    for (what, symbols, copies) in [("a group", 0, 1), ("a symbol", 1, 1), ("a symbol in a symbol", 2, 1), ("a mirror repeat", 0, 2)] {
        let mut s = session_with(|d| {
            let veil = faded(d, Rect::new(20.0, 50.0, 100.0, 150.0));
            let art = vec![veil, Arc::new(solid_art(d, card, "#202060", 1.0))];
            let mut root = match copies {
                1 => Node::group(d.alloc_id(), art),
                _ => Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec::mirror(art, 90.0, 10.0))),
            };
            for level in 0..symbols {
                let symbol = format!("Level {level}");
                d.symbols.push(Symbol { name: symbol.clone(), art: Arc::new(root), dynamic: false });
                root = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol, xf: Affine::IDENTITY });
            }
            vec![Arc::new(root)]
        });
        let edge = |s: &Session| Renderer::new().render_region(&s.doc().unwrap().doc, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, false).pixel(60, 80);
        let before = edge(&s);
        assert!((140..240).contains(&before[3]), "{what}: the edge is inside the pixel: {before:?}");
        run(&mut s, "select.all", json!({}));
        let (ids, vector, rasterized) = flatten(&mut s, json!({"preserveAlpha": true, "lineArtPpi": 72}));
        assert_eq!((ids.len(), vector, rasterized), (1, copies, copies), "{what}");
        assert!(outlines(&s, ids[0]).contains(&card), "{what}: the path did not stay whole");
        let after = edge(&s);
        assert!(before.iter().zip(after).all(|(a, b)| a.abs_diff(b) <= 8), "{what}: {before:?} became {after:?}");
    }
}

/// See-through art that an image touches on either side keeps its look up to both of them: with Preserve
/// Alpha no pixel of an image shows through it.
#[test]
fn see_through_art_between_two_images_keeps_its_alpha() {
    let _settings = settings_lock();
    for clip in [false, true] {
        let mut s = session_with(|d| {
            let strip = Arc::new(solid_art(d, Rect::new(60.0, 50.0, 140.0, 150.0), "#2060e0", 0.5));
            let [left, right] = [20.0, 140.0].map(|x| faded(d, Rect::new(x, 50.0, x + 40.0, 150.0)));
            vec![Arc::new(Node::group(d.alloc_id(), vec![left, strip, right]))]
        });
        // The strip starts at 60 and ends at 140.
        let alphas = |s: &Session| {
            let shown = Renderer::new().render_region(&s.doc().unwrap().doc, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, false);
            [40, 59, 60, 61, 100, 138, 139, 140, 160].map(|x| shown.pixel(x, 100)[3])
        };
        let before = alphas(&s);
        assert!(before[4].abs_diff(128) <= 1, "clip {clip}: the strip is half see-through: {before:?}");
        run(&mut s, "select.all", json!({}));
        let (_, vector, rasterized) = flatten(&mut s, json!({"preserveAlpha": true, "clipComplexRegions": clip, "lineArtPpi": 72}));
        assert_eq!((vector, rasterized), (1, 2), "clip {clip}");
        let after = alphas(&s);
        let most = before.iter().zip(&after).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(most <= 3, "clip {clip}: {before:?} became {after:?}");
    }
}

/// An unstroked `path` filled with `color`.
fn filled(d: &mut Document, path: PathData, color: &str) -> Node {
    Node::path(d.alloc_id(), path, Appearance::basic(Paint::solid(Color::from_hex(color).unwrap()), Paint::None, 0.0))
}

/// Overlapping rectangles with a see-through corner piece and a faded square on them, and opaque art over
/// both, `over` among it. A ring with the even-odd rule and a white square, which comes last, touch no
/// transparency.
fn mixed_art(d: &mut Document, over: Rect) -> Vec<Arc<Node>> {
    let mut art = field(d, 5);
    let corner = [(30.0, 30.0), (60.0, 30.0), (60.0, 60.0), (90.0, 60.0), (90.0, 90.0), (30.0, 90.0)].map(Point::from);
    let mut piece = filled(d, PathData::single(SubPath::polyline(&corner, true)), "#20c040");
    (piece.opacity, piece.blend) = (0.5, BlendMode::Multiply);
    art.extend([Arc::new(piece), faded(d, Rect::new(110.0, 110.0, 150.0, 150.0))]);
    let hole = shapes::rectangle(Rect::new(160.0, 20.0, 180.0, 50.0)).subpaths;
    let around = shapes::rectangle(Rect::new(150.0, 10.0, 190.0, 60.0)).subpaths;
    let mut ring = filled(d, PathData::new(around.into_iter().chain(hole).collect()), "#3040a0");
    if let NodeKind::Path { rule, .. } = &mut ring.kind {
        *rule = FillRule::EvenOdd;
    }
    let card = solid_art(d, Rect::new(130.0, 120.0, 170.0, 150.0), "#f0f0f0", 1.0);
    let square = solid_art(d, Rect::new(5.0, 150.0, 45.0, 190.0), "#ffffff", 1.0);
    art.extend([solid_art(d, over, "#202020", 1.0), card, ring, square].map(Arc::new));
    art
}

/// Groups with opaque art apart from their transparency look the same when they are flattened. In plain,
/// clipping and isolated groups an opaque rectangle over the transparency stays one path, though others
/// lie under it, and with a low balance the two areas are two images. In knockout and see-through groups
/// all of the art takes part.
#[test]
fn flattened_groups_of_mixed_art_keep_their_look() {
    let _settings = settings_lock();
    let over = Rect::new(50.0, 50.0, 80.0, 100.0);
    let mut moved: Vec<(String, Point, u8)> = vec![];
    for kind in ["plain", "clipping", "isolated", "knockout", "see-through"] {
        let divided = matches!(kind, "plain" | "clipping" | "isolated");
        for (mut options, low) in [
            (json!({}), false),
            (json!({"balance": 20}), true),
            (json!({"balance": 100, "clipComplexRegions": true}), false),
            (json!({"preserveAlpha": true}), false),
        ] {
            let what = format!("{kind} group, {options}");
            options["lineArtPpi"] = json!(144);
            let mut ramp = 0;
            let mut s = session_with(|d| {
                let mut art = mixed_art(d, over);
                ramp = art.last().unwrap().id.0;
                if kind == "clipping" {
                    let round = shapes::ellipse(Rect::new(2.0, 2.0, 198.0, 198.0));
                    art.insert(0, Arc::new(Node::path(d.alloc_id(), round, Appearance::basic(Paint::None, Paint::None, 0.0))));
                }
                let mut group = Node::group(d.alloc_id(), art);
                group.set_clips(kind == "clipping");
                group.isolate = kind == "isolated";
                group.knockout = if kind == "knockout" { Knockout::On } else { Knockout::Off };
                group.opacity = if kind == "see-through" { 0.5 } else { 1.0 };
                vec![Arc::new(group)]
            });
            red_to_blue(&mut s, ramp, "linear");
            let before = picture(&s);
            run(&mut s, "select.all", json!({}));
            let (ids, _, rasterized) = flatten(&mut s, options);
            assert_eq!((ids.len(), rasterized), (1, if divided && low { 2 } else { 1 }), "{what}");
            // The canvas clips each object on its own, so along the clipping path the ones under the top object show
            // through its soft edge. A region there has one color, which differs by up to 71.
            let on_path = |p: Point| kind == "clipping" && (p.distance(Point::new(100.0, 100.0)) - 98.0).abs() < 1.0;
            let over_limit = changed_pixels(&before, &picture(&s)).into_iter().filter(|(p, by)| *by > if on_path(*p) { 80 } else { 8 });
            moved.extend(over_limit.map(|(p, by)| (what.clone(), p, by)));
            assert!(!divided || outlines(&s, ids[0]).contains(&over), "{what}: the rectangle did not stay whole");
            if kind == "plain" {
                assert_eq!(region_gradients(&s, ids[0]).len(), 1, "{what}: the gradient did not stay whole");
            }
        }
    }
    assert!(moved.is_empty(), "these pixels changed by so much: {moved:?}");
}

/// PDF 1.3 and EPS files of a group with two small faded squares, and its print with a flattener preset,
/// hold an image of each square, and the rectangles that neither touches as paths.
#[test]
fn files_without_transparency_keep_untouched_art_as_paths() {
    let _settings = settings_lock();
    let squares = [Rect::new(23.0, 23.0, 33.0, 33.0), Rect::new(153.0, 153.0, 163.0, 163.0)];
    let mut s = session_with(|d| {
        let mut art = field(d, 20);
        art.extend(squares.map(|r| faded(d, r)));
        vec![Arc::new(Node::group(d.alloc_id(), art))]
    });
    let before = picture(&s);
    let flattener = json!({"balance": 40, "lineArtPpi": 144});
    let bytes = |v: Value| vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap();
    let page = |v: Value| crate::cmd::fileio::page_document(&bytes(v), 0, &Default::default()).unwrap().0;
    let pdf = json!({"compatibility": "1.3", "preserveEditing": false, "flattener": flattener});
    let pdf = page(run(&mut s, "document.exportPdf", pdf));
    let eps = json!({"artboards": [0], "previewFormat": "none", "thumbnails": false, "cmykPostScript": false, "flattener": flattener});
    let eps = vectorcraft_eps::import_with(&bytes(run(&mut s, "document.exportEps", eps)), false).unwrap().document;
    run(&mut s, "flattener.presets.save", json!({"name": "Small", "options": flattener}));
    // The paper has the size of the artboard, so the art lies on it as in the document.
    let paper = json!({"media": "custom", "width": 200, "height": 200, "autoRotate": false, "advanced": {"flattenerPreset": "Small"}});
    let print = page(run(&mut s, "file.print", json!({"format": "pdf", "settings": paper})));
    for (what, file) in [("PDF 1.3", pdf), ("EPS", eps), ("a print", print)] {
        let (mut images, mut paths) = (vec![], 0);
        file.walk(|n| match &n.kind {
            NodeKind::Image(_) => images.extend(n.geometric_bounds()),
            NodeKind::Path { .. } => paths += 1,
            _ => {}
        });
        assert_eq!(images.len(), 2, "{what}: {images:?}");
        assert!(squares.iter().all(|square| lies_in(&images, *square)), "{what}: {images:?}");
        // Each square touches 3 by 3 of the 400 rectangles.
        assert!(paths >= 400 - 2 * 9, "{what}: {paths} paths");
        let after = Renderer::new().render_region(&file, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
        let diff = changed(&before, &after);
        assert!(diff < 0.01, "{what}: {:.2}% of the pixels changed", diff * 100.0);
        assert_squares_look_alike(&before, &after, squares, what);
    }
}
