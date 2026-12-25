//! Opacity-mask options survive SVG (M3.87): exported masks list the options that differ from the
//! defaults in `data-vectorcraft-mask`, and import restores them and the original mask art (without
//! the backdrop rectangle, inverting filter and isolated group that draw the options in SVG).

use craft_geom::{Affine, Point, Rect, shapes};
use craft_svg::tree::draw::resvg;
use craft_svg::tree::usvg::roxmltree;
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, CharStyle, Document, Knockout, Node, NodeId, NodeKind, OpacityMask, Symbol, TextKind, TextObject};
use vectorcraft_svg::{ExportOptions, Profile, Styling, export, export_with_report, import_with_report};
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

/// A red page of 40 × 40 under a mask of the art `art` makes.
fn red_page(clip: bool, invert: bool, art: impl FnOnce(&mut Document) -> Node) -> Document {
    let mut d = Document::new(40.0, 40.0);
    let art = art(&mut d);
    let mut m = OpacityMask::new(art, clip);
    m.invert = invert;
    let red = Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), Paint::None, 0.0);
    let page = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), red).with_mask(Some(Box::new(m)));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, page).unwrap();
    d
}

/// A gray band from `x0` to `x1`, the height of the page.
fn band(d: &mut Document, [x0, x1]: [f64; 2], level: u8, blend: BlendMode) -> Node {
    let gray = Appearance::basic(Paint::solid(Color::rgb8(level, level, level)), Paint::None, 0.0);
    let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x0, 0.0, x1, 40.0)), gray);
    n.blend = blend;
    n
}

/// A Normal band from 0 to 20 with a band of `blend` from 10 to 30 over it.
fn bands(d: &mut Document, blend: BlendMode) -> Node {
    let (below, above) = (band(d, [0.0, 20.0], 100, BlendMode::Normal), band(d, [10.0, 30.0], 128, blend));
    Node::group(d.alloc_id(), vec![below.into(), above.into()])
}

/// What `n` is made of: blend modes, isolation, boxes and fills.
fn outline(n: &Node) -> String {
    let inside = match n.children() {
        Some(ch) => format!("[{}]", ch.iter().map(|c| outline(c)).collect::<Vec<_>>().join(", ")),
        None => {
            let sides = n.geometric_bounds().map(|b| [b.x0, b.y0, b.x1, b.y1].map(|v| v.round() as i64));
            format!("{sides:?} {:?}", n.appearance.fill_paint())
        }
    };
    format!("{:?} {} {inside}", n.blend, n.isolate)
}

/// How many groups of `svg` have `isolation: isolate`, those in masks included.
fn isolated_groups(svg: &str) -> usize {
    fn count(g: &resvg::usvg::Group) -> usize {
        let inside = g.children().iter().map(|c| if let resvg::usvg::Node::Group(c) = c { count(c) } else { 0 });
        usize::from(g.isolate()) + g.mask().map_or(0, |m| count(m.root())) + inside.sum::<usize>()
    }
    count(resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).expect("parse").root())
}

/// resvg draws `svg` as the canvas draws `d`, in the bands and beside them.
fn assert_drawn_alike(d: &Document, svg: &str, what: &str) {
    let (canvas, written) = (render_artboard(d), resvg_render(svg, 40, 40));
    for x in [5, 15, 25, 35] {
        let (c, w) = (canvas.over_white(x, 20), written.over_white(x, 20));
        for (canvas, written) in c.into_iter().zip(w) {
            assert!(canvas.abs_diff(written) <= 2, "{what}, x {x}: canvas {c:?}, svg {w:?}\n{svg}");
        }
    }
}

/// Art that blends is kept apart from the rectangle that stands for Clip off or Invert, in every way
/// of writing styles, and comes back without the group that does it.
#[test]
fn blended_mask_art_does_not_blend_with_the_backdrop_of_its_options() {
    for styling in [Styling::PresentationAttributes, Styling::InlineStyle, Styling::StyleEntities, Styling::InternalCss] {
        let options = ExportOptions { styling, ..Default::default() };
        for (clip, invert) in [(false, false), (true, true), (false, true)] {
            for blend in [BlendMode::Multiply, BlendMode::Screen] {
                for group in [false, true] {
                    let page = |blend: BlendMode| red_page(clip, invert, |d| if group { bands(d, blend) } else { band(d, [10.0, 30.0], 128, blend) });
                    let what = format!("{styling:?}, clip {clip}, invert {invert}, {blend:?}, group {group}");
                    let mut d = page(blend);
                    let art = outline(&masks(&d)[0].art);
                    assert_eq!(isolated_groups(&export(&page(BlendMode::Normal), &options)), 0, "{what}");
                    for round in 1..=2 {
                        let svg = export(&d, &options);
                        let what = format!("{what}, round {round}");
                        assert_eq!(isolated_groups(&svg), 1, "{what}: {svg}");
                        assert_drawn_alike(&d, &svg, &what);
                        let (back, warnings) = import_with_report(&svg).unwrap();
                        assert!(warnings.is_empty(), "{what}: {warnings:?}");
                        let [m] = &masks(&back)[..] else { panic!("one mask, {what}: {svg}") };
                        assert_eq!((m.clip, m.invert, outline(&m.art)), (clip, invert, art.clone()), "{what}: {svg}");
                        assert_drawn_alike(&back, &svg, &what);
                        d = back;
                    }
                }
            }
        }
    }
}

/// The group is written only for blending that reaches the rectangle: from a fill or the art of a
/// symbol too, but not from inside something isolated. A mask with its default options has no
/// rectangle, and SVG Tiny 1.2 has no masks.
#[test]
fn mask_art_gets_an_isolated_group_only_when_it_blends_with_the_backdrop() {
    fn screened(d: &mut Document) -> Node {
        band(d, [10.0, 30.0], 128, BlendMode::Screen)
    }
    fn fill(d: &mut Document) -> Node {
        let mut n = band(d, [10.0, 30.0], 128, BlendMode::Normal);
        if let AppearanceItem::Fill(f) = &mut n.appearance.items[0] {
            f.blend = BlendMode::Screen;
        }
        n
    }
    fn instance(d: &mut Document) -> Node {
        let art = screened(d);
        d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: art.into() });
        Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY })
    }
    fn isolated(mut n: Node) -> Node {
        n.isolate = true;
        n
    }
    fn instances(d: &mut Document) -> Node {
        let (inside, below) = (instance(d), band(d, [0.0, 20.0], 100, BlendMode::Normal));
        let mut beside = inside.clone();
        beside.id = d.alloc_id();
        let group = isolated(Node::group(d.alloc_id(), vec![below.into(), inside.into()]));
        Node::group(d.alloc_id(), vec![beside.into(), group.into()])
    }
    fn screened_group(d: &mut Document) -> Node {
        let mut n = isolated(bands(d, BlendMode::Screen));
        n.blend = BlendMode::Screen;
        n
    }
    fn knockout(d: &mut Document) -> Node {
        let mut n = bands(d, BlendMode::Screen);
        n.knockout = Knockout::On;
        n
    }
    fn hidden(d: &mut Document) -> Node {
        let (shown, mut hidden) = (bands(d, BlendMode::Normal), screened(d));
        hidden.visible = false;
        Node::group(d.alloc_id(), vec![shown.into(), hidden.into()])
    }
    type Make = fn(&mut Document) -> Node;
    let cases: [(&str, bool, Make); 11] = [
        ("a blended object", true, screened),
        ("a blended fill", true, fill),
        ("symbol art", true, instance),
        ("symbol art in an isolated group and beside it", true, instances),
        ("an isolated group with a blend mode", true, screened_group),
        ("Normal art", false, |d| bands(d, BlendMode::Normal)),
        ("an isolated group", false, |d| isolated(bands(d, BlendMode::Screen))),
        ("an isolated object with a blended fill", false, |d| isolated(fill(d))),
        ("an isolated instance", false, |d| isolated(instance(d))),
        ("a knockout group", false, knockout),
        ("hidden art", false, hidden),
    ];
    let options = ExportOptions::default();
    for (what, blends, make) in cases {
        for (clip, invert, flags) in [(false, false, "noclip"), (true, true, "invert"), (false, true, "noclip invert")] {
            let d = red_page(clip, invert, make);
            let svg = export(&d, &options);
            let flags = if blends { format!("{flags} isolated") } else { flags.to_string() };
            assert!(svg.contains(&format!("data-vectorcraft-mask=\"{flags}\"")), "{what}: {flags}: {svg}");
            if blends {
                assert_drawn_alike(&d, &svg, what);
            }
        }
        let svg = export(&red_page(true, false, make), &options);
        assert!(svg.contains("<mask ") && !svg.contains("data-vectorcraft-mask"), "{what}: {svg}");
        let tiny = ExportOptions { profile: Profile::Tiny12, ..Default::default() };
        let (svg, warnings) = export_with_report(&red_page(false, true, make), &tiny);
        assert!(!svg.contains("<mask") && !svg.contains("isolat"), "{what}: {svg}");
        assert!(warnings.iter().any(|w| w.contains("SVG Tiny 1.2 has no masks")), "{what}: {warnings:?}");
    }
}

/// A group with Isolate Blending that is the art of a mask stays, alone and in the group export adds.
#[test]
fn an_isolated_group_in_mask_art_comes_back() {
    for (blend, isolated) in [(BlendMode::Normal, 1), (BlendMode::Screen, 2)] {
        let mut d = red_page(false, false, |d| {
            let mut n = bands(d, BlendMode::Multiply);
            (n.isolate, n.blend) = (true, blend);
            n
        });
        let art = outline(&masks(&d)[0].art);
        for round in 1..=2 {
            let svg = export(&d, &ExportOptions::default());
            assert_eq!(isolated_groups(&svg), isolated, "{blend:?}, round {round}: {svg}");
            d = import_with_report(&svg).unwrap().0;
            let [m] = &masks(&d)[..] else { panic!("one mask: {svg}") };
            assert_eq!((m.clip, outline(&m.art)), (false, art.clone()), "{blend:?}, round {round}: {svg}");
        }
    }
}

/// Only a group the mask's flags name is left out: not one in a file without the flag, nor one that
/// another app gave a name or an opacity.
#[test]
fn import_leaves_out_only_the_isolated_group_the_mask_names() {
    let art = r#"<rect x="10" width="20" height="40" fill="gray" style="mix-blend-mode:screen"/>"#;
    let group = |attributes: &str| format!(r#"<g {attributes} style="isolation:isolate">{art}</g>"#);
    for (flags, content, isolate, name) in [
        ("noclip", art.to_string(), false, None),
        ("noclip isolated", group(""), false, None),
        ("noclip isolated", group(r#"transform="translate(2 0)""#), false, None),
        ("noclip isolated", art.to_string(), false, None),
        ("noclip", group(""), true, None),
        ("noclip isolated", group(r#"opacity="0.5""#), true, None),
        ("noclip isolated", group(r#"id="Mine""#), true, Some("Mine")),
    ] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40">
              <mask id="m" maskUnits="userSpaceOnUse" x="0" y="0" width="40" height="40" data-vectorcraft-mask="{flags}">
              <rect width="40" height="40" fill="white"/>{content}</mask>
              <g mask="url(#m)"><rect width="40" height="40" fill="red"/></g></svg>"#
        );
        let (d, _) = import_with_report(&svg).unwrap();
        let [m] = &masks(&d)[..] else { panic!("one mask: {svg}") };
        assert_eq!((m.clip, m.art.isolate, m.art.name.as_deref()), (false, isolate, name), "{svg}");
        let left = if content.contains("translate") { 12.0 } else { 10.0 };
        assert_eq!(m.art.geometric_bounds().map(|b| b.x0.round()), Some(left), "{svg}");
    }
}

/// The fill and the stroke of a clipping path share one mask, which holds the group once.
#[test]
fn a_shared_mask_holds_its_isolated_group_once() {
    let mut d = Document::new(40.0, 40.0);
    let fill_and_stroke = Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 4.0);
    let art = band(&mut d, [10.0, 30.0], 128, BlendMode::Screen);
    let clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(5.0, 5.0, 35.0, 35.0)), fill_and_stroke);
    let clip = clip.with_mask(Some(Box::new(OpacityMask::new(art, false))));
    let content = band(&mut d, [0.0, 20.0], 100, BlendMode::Normal);
    let mut group = Node::group(d.alloc_id(), vec![clip.into(), content.into()]);
    group.set_clips(true);
    let l = d.layers[0].id;
    d.insert(Some(l), 0, group).unwrap();
    let svg = export(&d, &ExportOptions::default());
    assert_eq!((svg.matches("<mask ").count(), svg.matches("isolation:").count()), (1, 1), "{svg}");
    assert_eq!(svg.matches("data-vectorcraft-mask=\"noclip isolated\"").count(), 1, "{svg}");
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
