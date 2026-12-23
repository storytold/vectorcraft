//! Opacity-mask options survive SVG (M3.87): exported masks list the options that differ from the
//! defaults in `data-vectorcraft-mask`, and import restores them and the original mask art (without
//! the backdrop rectangle and inverting filter that draw the options in SVG).

use craft_geom::{Point, Rect, shapes};
use craft_svg::tree::draw::resvg;
use craft_svg::tree::usvg::roxmltree;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, CharStyle, Document, Node, NodeId, NodeKind, OpacityMask, TextKind, TextObject};
use vectorcraft_svg::{ExportOptions, export, import_with_report};
use vectorcraft_testkit::raster::{Image, render_artboard};

/// A red square masked by white art over its left half.
fn masked(clip: bool, invert: bool) -> Document {
    let mut d = Document::new(200.0, 200.0);
    let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let white = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
    let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)), red);
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 50.0, 90.0)), white);
    let mut m = OpacityMask::new(art, clip);
    m.invert = invert;
    n.extras_mut().mask = Some(Box::new(m));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d
}

fn masks(d: &Document) -> Vec<OpacityMask> {
    let mut v = vec![];
    d.walk(|n| v.extend(n.extras().mask.as_deref().cloned()));
    v
}

#[test]
fn an_inverted_unclipped_mask_round_trips() {
    for (clip, invert, attr) in
        [(false, true, Some("noclip invert")), (true, true, Some("invert")), (false, false, Some("noclip")), (true, false, None)]
    {
        let s = export(&masked(clip, invert), &ExportOptions::default());
        match attr {
            Some(a) => assert!(s.contains(&format!("data-vectorcraft-mask=\"{a}\"")), "{s}"),
            None => assert!(!s.contains("data-vectorcraft-mask"), "{s}"),
        }
        let (back, warnings) = import_with_report(&s).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let [m] = &masks(&back)[..] else { panic!("one masked object: {s}") };
        assert_eq!((m.clip, m.invert), (clip, invert), "{s}");
        // The original art: one white rectangle, no backdrop and no filter group around it.
        assert!(m.art.path_data().is_some(), "{:?}", m.art.kind);
        let b = m.art.geometric_bounds().unwrap();
        assert!((b.x0 - 10.0).abs() < 1e-6 && (b.x1 - 50.0).abs() < 1e-6 && (b.y0 - 10.0).abs() < 1e-6 && (b.y1 - 90.0).abs() < 1e-6, "{b:?}");
        assert_eq!(m.art.appearance.fill_paint(), Paint::solid(Color::WHITE));
        // Exporting the import again writes the same mask.
        let again = export(&back, &ExportOptions::default());
        let mask_def = |s: &str| s.lines().skip_while(|l| !l.contains("<mask id=")).take_while(|l| !l.contains("</mask>")).count();
        assert_eq!(mask_def(&again), mask_def(&s), "{again}\n{s}");
    }
}

/// A clip group whose clipping path `clip` has a mask, whose art is a clip group like it, and so
/// on for `levels` clipping paths. The art of the innermost mask is a white rectangle.
fn nested_clip_masks(d: &mut Document, clip: &Node, levels: usize) -> Node {
    let white = |d: &mut Document| {
        let fill = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
        Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 50.0, 80.0)), fill)
    };
    let mut art = white(d);
    for _ in 0..levels {
        let mut masked = clip.clone().with_mask(Some(Box::new(OpacityMask::new(art, true))));
        masked.id = d.alloc_id();
        let content = white(d);
        art = Node::group(d.alloc_id(), vec![masked.into(), content.into()]);
        art.set_clips(true);
    }
    art
}

/// The painted parts of a clipping path (its fill and its stroke, and the frame of area type) use
/// one `<mask>`, so masks nested through painted clipping paths are written once each.
#[test]
fn masks_nested_through_painted_clipping_paths_are_written_once_each() {
    let square = shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0));
    let fill_and_stroke = Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 10.0);
    let path = Node::path(NodeId(0), square.clone(), fill_and_stroke.clone());
    let mut type_ = TextObject::point(Point::ZERO, "HI", CharStyle::default());
    type_.kind = TextKind::Area { frame: square };
    type_.type_path_paint = Some(Box::new(fill_and_stroke));
    for run in &mut type_.runs {
        run.style.fill = Paint::solid(Color::WHITE);
        run.style.stroke = Paint::solid(Color::BLACK);
        run.style.stroke_width = 1.0;
    }
    let type_ = Node::new(NodeId(0), NodeKind::Text(Box::new(type_)));
    for (what, clip, parts) in [("path", path, 2), ("type", type_, 3)] {
        for levels in 1..=4 {
            let mut d = Document::new(100.0, 100.0);
            let art = nested_clip_masks(&mut d, &clip, levels);
            let l = d.layers[0].id;
            d.insert(Some(l), 0, art).unwrap();
            let s = export(&d, &ExportOptions::default());
            assert_eq!(s.matches("<mask ").count(), levels, "{what}, {levels} levels: {s}");
            assert_eq!(s.matches("mask=\"url(").count(), parts * levels, "{what}, {levels} levels: {s}");
        }
    }
}

/// The region of the mask that the parts of a clipping path use covers every part: the stroke
/// paints 5 past the path, and the region is at least 2 larger than that on each side.
#[test]
fn the_mask_of_a_clipping_path_covers_its_fill_and_its_stroke() {
    let mut d = Document::new(100.0, 100.0);
    let fill_and_stroke = Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 10.0);
    let clip = Node::path(NodeId(0), shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), fill_and_stroke);
    let art = nested_clip_masks(&mut d, &clip, 1);
    let l = d.layers[0].id;
    d.insert(Some(l), 0, art).unwrap();
    let s = export(&d, &ExportOptions::default());
    let [x, y, w, h] = mask_region(&s);
    assert!(x <= 13.0 && y <= 13.0 && x + w >= 87.0 && y + h >= 87.0, "{:?}: {s}", [x, y, w, h]);
}

/// The `x`, `y`, `width` and `height` of the one `<mask>` in `svg`.
fn mask_region(svg: &str) -> [f64; 4] {
    let xml = roxmltree::Document::parse_with_options(svg, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).unwrap();
    let regions: Vec<[f64; 4]> = xml
        .descendants()
        .filter(|n| n.has_tag_name("mask"))
        .map(|n| ["x", "y", "width", "height"].map(|a| n.attribute(a).and_then(|v| v.parse().ok()).unwrap_or(f64::NAN)))
        .collect();
    let [region] = regions[..] else { panic!("one mask: {svg}") };
    region
}

/// The region of the mask that area type and its painted frame use is a large one, since a reader
/// can set the type wider than it measures. It also covers the frame and the type past the edge of
/// that region: the frame's stroke paints 10 past the type's box.
#[test]
fn the_mask_of_area_type_covers_a_frame_far_from_the_origin() {
    let fill = |color| Appearance::basic(Paint::solid(color), Paint::None, 0.0);
    let bounds = Rect::new(150_000.0, 20.0, 150_060.0, 80.0);
    for (painted_frame, right) in [(true, bounds.x1 + 10.0), (false, bounds.x1)] {
        let mut d = Document::new(200_000.0, 100.0);
        let mut type_ = TextObject::point(Point::ZERO, "HI", CharStyle::default());
        type_.kind = TextKind::Area { frame: shapes::rectangle(bounds) };
        type_.type_path_paint = painted_frame.then(|| Box::new(Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 20.0)));
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 50.0, 80.0)), fill(Color::WHITE));
        let clip = Node::new(d.alloc_id(), NodeKind::Text(Box::new(type_))).with_mask(Some(Box::new(OpacityMask::new(art, true))));
        let content = Node::path(d.alloc_id(), shapes::rectangle(bounds), fill(Color::WHITE));
        let mut group = Node::group(d.alloc_id(), vec![clip.into(), content.into()]);
        group.set_clips(true);
        let l = d.layers[0].id;
        d.insert(Some(l), 0, group).unwrap();
        let s = export(&d, &ExportOptions::default());
        let [x, y, w, h] = mask_region(&s);
        let what = format!("painted frame {painted_frame}: {:?}: {s}", [x, y, w, h]);
        assert!(x <= -100_000.0 && y <= -100_000.0 && y + h >= 100_000.0, "{what}");
        assert!(x + w >= right, "{what}");
    }
}

/// Mask art that reaches past the masked object comes back whole: the mask's region covers the art
/// as well as the object, so import does not clip the art to the region.
#[test]
fn mask_art_larger_than_its_object_round_trips_unclipped() {
    let mut d = Document::new(200.0, 200.0);
    let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let white = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
    let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(50.0, 50.0, 100.0, 100.0)), red);
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 20.0, 180.0, 170.0)), white);
    n.extras_mut().mask = Some(Box::new(OpacityMask::new(art, false)));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let s = export(&d, &ExportOptions::default());
    let (back, warnings) = import_with_report(&s).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let [m] = &masks(&back)[..] else { panic!("one masked object: {s}") };
    assert!(m.art.path_data().is_some(), "the art alone, not clipped by the region: {:?}\n{s}", m.art.kind);
    let b = m.art.geometric_bounds().unwrap();
    assert!((b.x0 - 10.0).abs() < 1e-6 && (b.y0 - 20.0).abs() < 1e-6 && (b.x1 - 180.0).abs() < 1e-6 && (b.y1 - 170.0).abs() < 1e-6, "{b:?}");
}

#[test]
fn foreign_masks_keep_their_art() {
    // Without the attribute a white backdrop is part of the mask art (another app's file).
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
      <mask id="m" maskUnits="userSpaceOnUse" x="0" y="0" width="100" height="100"><rect width="100" height="100" fill="white"/><rect width="50" height="100" fill="black"/></mask>
      <g mask="url(#m)"><rect width="100" height="100" fill="red"/></g></svg>"#;
    let (d, _) = import_with_report(svg).unwrap();
    let [m] = &masks(&d)[..] else { panic!("one mask") };
    assert!(m.clip && !m.invert);
    assert_eq!(m.art.children().map(|c| c.len()), Some(2));
}

/// `svg` drawn by resvg, `w`×`h` on white.
fn resvg_render(svg: &str, w: u32, h: u32) -> Image {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).expect("parse");
    let mut pm = resvg::tiny_skia::Pixmap::new(w, h).unwrap();
    pm.fill(resvg::tiny_skia::Color::WHITE);
    resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pm.as_mut());
    Image { width: w, height: h, rgba: pm.data().to_vec() }
}

/// A symbol with 9-slice guides is written as its placed art, so squeezing an instance one way makes
/// a corner in it sharper and an Art brush runs to a longer point there than in the symbol. The
/// region of an opacity mask on the instance holds that point, past the mask's own art.
#[test]
fn a_mask_on_a_squeezed_9_slice_symbol_covers_its_brushs_point() {
    use vectorcraft_brush::{ArtBrush, ArtScale, Brush, BrushKind, Colorization};

    let mut d = Document::new(200.0, 100.0);
    let bar =
        Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 20.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let kind = BrushKind::Art(ArtBrush { art: bar, scale: ArtScale::Stretch, colorization: Colorization::None, ..Default::default() });
    vectorcraft_brush::store(&mut d, &[Brush { name: "Bar".into(), kind }]);
    // A right angle that points right. The guides sit 6 pt in from the top and bottom and keep those
    // strips as they are, so the rest is 0.15 times as tall and the corner turns by 163°: the 20 pt
    // bar's edges, which meet 14 pt from the corner in the symbol, then meet 67 pt from it.
    let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    appearance.stroke_mut().unwrap().brush = Some("Bar".into());
    let angle = craft_geom::SubPath::polyline(&[(-60.0, -60.0), (0.0, 0.0), (-60.0, 60.0)].map(Point::from), false);
    let art = Node::path(d.alloc_id(), craft_geom::PathData::single(angle), appearance.clone());
    // A thin stroke in the symbol that already turns as sharply as any leaves the wide one its room.
    let mut thin = appearance;
    thin.stroke_mut().unwrap().width = 0.1;
    let hairpin = craft_geom::SubPath::polyline(&[(-60.0, -1.0), (-30.0, 0.0), (-60.0, 1.0)].map(Point::from), false);
    let thin = Node::path(d.alloc_id(), craft_geom::PathData::single(hairpin), thin);
    let arts = [art.clone(), Node::group(d.alloc_id(), vec![std::sync::Arc::new(art), std::sync::Arc::new(thin)])];
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Angle".into(), art: std::sync::Arc::new(arts[0].clone()) });
    d.set_symbol_nine_slice("Angle", vectorcraft_doc::SymbolNineSlice::new(0.05, 0.05, 0.05, 0.05));
    let xf = craft_geom::Affine::translate((80.0, 50.0)) * craft_geom::Affine::scale_non_uniform(1.0, 0.235);
    let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Angle".into(), xf });
    let white = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
    // The mask does not clip, so the object shows whole outside this small rectangle.
    let mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(30.0, 45.0, 50.0, 55.0)), white);
    n.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, false)));
    d.insert(d.default_layer(), 0, n).unwrap();
    let near_the_tip = (141, 50);
    for art in arts {
        d.symbols[0].art = std::sync::Arc::new(art);
        let svg = export(&d, &ExportOptions::default());
        for (name, image) in [("canvas", render_artboard(&d)), ("svg", resvg_render(&svg, 200, 100))] {
            assert!(image.over_white(near_the_tip.0, near_the_tip.1)[0] < 100, "{name}: the point is drawn: {svg}");
        }
    }
}

#[test]
fn a_mask_whose_art_is_all_hidden_hides_its_object() {
    // Hidden mask art draws nothing: the mask is black all over and the red square doesn't show,
    // as resvg draws the file. The square keeps its (empty) mask, so it can still be edited.
    for art in [
        r#"<rect width="100" height="100" fill="white" visibility="hidden"/>"#,
        r#"<g visibility="hidden"><rect width="100" height="100" fill="white"/></g>"#,
    ] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
              <mask id="m" maskUnits="userSpaceOnUse" x="0" y="0" width="100" height="100">{art}</mask>
              <g mask="url(#m)"><rect width="100" height="100" fill="red"/></g></svg>"#
        );
        let (d, _) = import_with_report(&svg).unwrap();
        let [m] = &masks(&d)[..] else { panic!("the square keeps its mask: {svg}") };
        assert!(m.clip && !m.invert);
        assert!(m.art.geometric_bounds().is_none(), "no visible art: {:?}", m.art.kind);
        let (canvas, reference) = (render_artboard(&d), resvg_render(&svg, 100, 100));
        for (x, y) in [(10, 10), (50, 50), (90, 90)] {
            assert_eq!(reference.over_white(x, y), [255, 255, 255], "resvg ({x},{y}): {svg}");
            assert_eq!(canvas.over_white(x, y), [255, 255, 255], "canvas ({x},{y}): {svg}");
        }
    }
}

#[test]
fn an_alpha_mask_uses_its_art_alpha_not_its_luminance() {
    // `mask-type: alpha` (CSS Masking §7.2): an opaque dark red shows the square fully, black at
    // half opacity shows it half, whatever their luminance. As a property and as an attribute.
    for mask_type in [r#"style="mask-type:alpha""#, r#"mask-type="alpha""#] {
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
              <mask id="m" maskUnits="userSpaceOnUse" x="0" y="0" width="100" height="100" {mask_type}>
                <rect width="50" height="100" fill="#b43333"/><rect x="50" width="50" height="100" fill="black" fill-opacity="0.5"/></mask>
              <rect width="100" height="100" fill="#1a73e8" mask="url(#m)"/></svg>"##
        );
        let (d, warnings) = import_with_report(&svg).unwrap();
        let [m] = &masks(&d)[..] else { panic!("one mask: {svg}") };
        assert!(m.clip && !m.invert);
        let (canvas, reference) = (render_artboard(&d), resvg_render(&svg, 100, 100));
        for (x, y, want) in [(25, 50, [26, 115, 232]), (75, 50, [141, 185, 244])] {
            let (got, r) = (canvas.over_white(x, y), reference.over_white(x, y));
            let near = |a: [u8; 3]| a.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 3);
            assert!(near(r), "resvg ({x},{y}) {r:?}: {svg}");
            assert!(near(got), "canvas ({x},{y}) {got:?}, want {want:?}: {svg}");
        }
        assert!(warnings.is_empty(), "{warnings:?}");
    }
}
