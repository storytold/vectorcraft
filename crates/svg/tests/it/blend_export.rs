//! Blend modes and opacity masks in SVG export look as on the canvas: every mode follows the
//! reference formulas when resvg draws the file, and masks take luminance the canvas's way.

use craft_geom::{Point, Rect, shapes};
use craft_svg::tree::draw::resvg;
use craft_svg::tree::usvg::roxmltree;
use vectorcraft_color::blend::blend_rgb;
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{Appearance, CharStyle, Document, Effect, Node, NodeId, NodeKind, OpacityMask, TextObject};
use vectorcraft_svg::{ExportOptions, export};
use vectorcraft_testkit::raster::{Image, render_artboard};
use vectorcraft_text::test_fonts::{COLOUR_CHAR, colour_bitmap_family, colour_bitmap_font};

fn rect(d: &mut Document, r: Rect, rgb: [u8; 3]) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(Color::rgb8(rgb[0], rgb[1], rgb[2])), Paint::None, 0.0))
}

fn add(d: &mut Document, n: Node) {
    let l = d.layers[0].id;
    d.insert(Some(l), usize::MAX, n).unwrap();
}

/// The exported SVG rendered by resvg on white at 1 px/pt.
fn resvg_render(svg: &str, w: u32, h: u32) -> Image {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).expect("parse");
    let mut pm = resvg::tiny_skia::Pixmap::new(w, h).unwrap();
    pm.fill(resvg::tiny_skia::Color::WHITE);
    resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pm.as_mut());
    Image { width: w, height: h, rgba: pm.data().to_vec() }
}

fn within(a: [u8; 3], b: [u8; 3], tol: i32) -> bool {
    a.iter().zip(b).all(|(x, y)| (*x as i32 - y as i32).abs() <= tol)
}

/// Three steps between a clipping group with a red member and a blue path. The first is the clipping
/// group with the path's fill as its own, which covers its red member in the file as on the canvas.
#[test]
fn a_step_that_is_a_group_with_a_fill_of_its_own_is_painted() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec};

    let mut d = Document::new(200.0, 40.0);
    let left = Rect::new(10.0, 10.0, 30.0, 30.0);
    let mut clip = rect(&mut d, left, [0, 0, 0]);
    clip.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
    let member = rect(&mut d, left, [200, 0, 0]);
    let mut window = Node::group(d.alloc_id(), vec![clip.into(), member.into()]);
    window.set_clips(true);
    let last = rect(&mut d, Rect::new(150.0, 10.0, 170.0, 30.0), [0, 0, 200]);
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() });
    let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: vec![window.into(), last.into()], spec });
    add(&mut d, blend);
    let svg = export(&d, &ExportOptions::default());
    let (file, canvas) = (resvg_render(&svg, 200, 40), render_artboard(&d));
    let (red, blue) = ([200, 0, 0], [0, 0, 200]);
    for (x, want) in [(20, red), (38, [255; 3]), (55, blue), (90, blue), (125, blue), (160, blue)] {
        for (what, image) in [("file", &file), ("canvas", &canvas)] {
            let got = image.over_white(x, 20);
            assert!(within(got, want, 1), "{what} at {x}: {got:?}, want {want:?}\n{svg}");
        }
    }
}

#[test]
fn every_blend_mode_follows_the_reference_formulas() {
    // (backdrop, source, whether a non-separable result leaves the gamut). resvg's rasteriser
    // departs from the reference formulas when Hue, Saturation, Color or Luminosity have to clip
    // their result back into the gamut, so those cases are checked on the canvas only
    // (vectorcraft-render's blend tests).
    let pairs: [([u8; 3], [u8; 3], bool); 4] = [
        ([51, 128, 230], [153, 64, 128], false),
        ([230, 26, 102], [77, 204, 179], true),
        ([200, 180, 40], [20, 60, 250], true),
        ([10, 90, 160], [128, 128, 128], false),
    ];
    for mode in BlendMode::ALL {
        for (b, s, clips) in pairs {
            if clips && !mode.is_separable() {
                continue;
            }
            let mut d = Document::new(20.0, 20.0);
            let below = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), b);
            let mut top = rect(&mut d, Rect::new(5.0, 5.0, 15.0, 15.0), s);
            top.blend = mode;
            add(&mut d, below);
            add(&mut d, top);
            let svg = export(&d, &ExportOptions::default());
            let px = resvg_render(&svg, 20, 20).over_white(10, 10);
            let f = |c: [u8; 3]| c.map(|v| v as f32 / 255.0);
            let want = blend_rgb(mode, f(b), f(s)).map(|v| (v * 255.0).round() as u8);
            assert!(within(px, want, 1), "{mode:?}, {b:?} under {s:?}: {px:?}, want {want:?}");
        }
    }
}

/// A red square under a mask of green art (luminance 0.7152 with Rec. 709 weights, 0.59 with the
/// blend-mode weights) that covers its left half.
fn masked(clip: bool, invert: bool) -> Document {
    let mut d = Document::new(40.0, 20.0);
    let art = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), [0, 255, 0]);
    let mut red = rect(&mut d, Rect::new(0.0, 0.0, 40.0, 20.0), [255, 0, 0]);
    let mut m = OpacityMask::new(art, clip);
    m.invert = invert;
    red.extras_mut().mask = Some(Box::new(m));
    add(&mut d, red);
    d
}

#[test]
fn clip_and_invert_masks_match_the_canvas() {
    for (clip, invert) in [(true, false), (false, false), (true, true), (false, true)] {
        let d = masked(clip, invert);
        let svg = export(&d, &ExportOptions::default());
        assert!(svg.contains("color-interpolation=\"sRGB\""), "{svg}");
        let canvas = render_artboard(&d);
        let written = resvg_render(&svg, 40, 20);
        for x in [10, 30] {
            let (c, w) = (canvas.over_white(x, 10), written.over_white(x, 10));
            assert!(within(c, w, 2), "clip {clip}, invert {invert}, x {x}: canvas {c:?}, svg {w:?}");
        }
        // Over the green art the red shows at the art's luminance (inverted: its complement).
        let lum: f32 = if invert { 1.0 - 0.7152 } else { 0.7152 };
        let g = (255.0 * (1.0 - lum)).round() as u8;
        assert!(within(canvas.over_white(10, 10), [255, g, g], 2), "{:?}", canvas.over_white(10, 10));
    }
}

/// The step next to a compound shape that blends to a group of squares is a copy of the compound shape
/// in its own fill, with its hole, in the file as on the canvas.
#[test]
fn a_blend_from_a_compound_shape_to_a_group_is_written_as_the_canvas_draws_it() {
    let mut d = Document::new(300.0, 40.0);
    let outer = rect(&mut d, Rect::new(0.0, 0.0, 40.0, 40.0), [0, 255, 0]);
    let mut inner = rect(&mut d, Rect::new(10.0, 10.0, 30.0, 30.0), [0, 255, 0]);
    inner.extras_mut().shape_mode = vectorcraft_doc::ShapeMode::Subtract;
    let mut shape = Node::group(d.alloc_id(), vec![outer.into(), inner.into()]);
    shape.extras_mut().compound_shape = true;
    shape.appearance = Appearance::basic(Paint::solid(Color::rgb8(0, 0, 255)), Paint::None, 0.0).into();
    let squares = [200.0, 260.0].map(|x| rect(&mut d, Rect::new(x, 0.0, x + 40.0, 40.0), [255, 0, 0]).into());
    let group = Node::group(d.alloc_id(), squares.to_vec());
    let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(3), ..Default::default() };
    let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: vec![shape.into(), group.into()], spec: Box::new(spec) });
    add(&mut d, blend);
    let canvas = render_artboard(&d);
    let written = resvg_render(&export(&d, &ExportOptions::default()), 300, 40);
    // The first step goes from 50 to 105 across, and its hole from 63.75 to 91.25.
    for (x, want) in [(20, [255; 3]), (56, [0, 0, 255]), (77, [255; 3]), (110, [255, 0, 0]), (280, [255, 0, 0])] {
        let (c, w) = (canvas.over_white(x, 20), written.over_white(x, 20));
        assert!(within(c, want, 2) && within(w, want, 2), "x {x}: canvas {c:?}, svg {w:?}, want {want:?}");
    }
}

/// The steps of a blend are written with the effects and the symbol of the nearer key, as the canvas
/// draws them.
#[test]
fn the_steps_between_keys_with_effects_are_written_as_the_canvas_draws_them() {
    let blue = || Appearance::basic(Paint::solid(Color::rgb8(0, 0, 255)), Paint::None, 0.0);
    // The first digit of each id tells the keys and the symbols' art apart.
    let square =
        |id: u64, inset: f64, x: f64| Node::path(NodeId(id), shapes::rectangle(Rect::new(x + inset, inset, x + 40.0 - inset, 40.0 - inset)), blue());
    let group = |id: u64, members: Vec<Node>| Node::group(NodeId(id), members.into_iter().map(Into::into).collect());
    let with = |mut n: Node, id: &str, params| {
        n.appearance.effects.push(Effect { id: id.into(), params, visible: true });
        n
    };
    let offset = |n: Node| with(n, "path.offsetPath", serde_json::json!({"offset": 8.0}));
    let instance = |id: u64, name: &str, x: f64| {
        Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: name.into(), xf: craft_geom::Affine::translate((x, 0.0)) })
    };
    let filled = |id: u64, x: f64| {
        let mut n = group(id, vec![square(id + 1, 10.0, x)]);
        n.appearance = blue().into();
        n
    };
    let mut wide_fill = filled(100, 0.0);
    wide_fill.appearance.fill_mut().unwrap().effects = offset(square(100, 0.0, 0.0)).appearance.effects.clone();
    let [ring, unpunched] = [(100, 0.0), (200, 240.0)].map(|(id, x)| group(id, vec![square(id + 1, 0.0, x), square(id + 2, 10.0, x)]));
    // Between a key 36 px wide with its effect and one 20 px wide: the step next to the first is at 62
    // to 98, and the one halfway, a step of the second, at 130 to 150.
    let narrow = [(63, true), (127, false), (137, true)];
    // The step next to the ring is at 60 to 100, with its hole at 70 to 90. The one halfway has none.
    let hole = [(65, true), (72, false), (80, false), (140, true)];
    let cases = [
        ("a path", offset(square(100, 10.0, 0.0)), square(200, 10.0, 240.0), &narrow[..]),
        ("a group", offset(group(100, vec![square(101, 10.0, 0.0)])), group(200, vec![square(201, 10.0, 240.0)]), &narrow[..]),
        ("the fill of a group", wide_fill, filled(200, 240.0), &narrow[..]),
        ("a symbol", instance(100, "Wide", 0.0), instance(200, "Narrow", 240.0), &narrow[..]),
        ("a Pathfinder", with(ring, "pathfinder.subtract", serde_json::json!({})), unpunched, &hole[..]),
    ];
    for (what, a, b, points) in cases {
        let mut d = Document::new(300.0, 40.0);
        for (name, art) in [("Wide", offset(square(300, 10.0, 0.0))), ("Narrow", square(400, 10.0, 0.0))] {
            d.symbols.push(vectorcraft_doc::Symbol { name: name.into(), dynamic: false, art: art.into() });
        }
        d.raise_next_id(1000);
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(3), ..Default::default() };
        let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: vec![a.into(), b.into()], spec: Box::new(spec) });
        add(&mut d, blend);
        let canvas = render_artboard(&d);
        let written = resvg_render(&export(&d, &ExportOptions::default()), 300, 40);
        for &(x, painted) in points {
            let want = if painted { [0, 0, 255] } else { [255; 3] };
            let (c, w) = (canvas.over_white(x, 20), written.over_white(x, 20));
            assert!(within(c, want, 2) && within(w, want, 2), "{what}, x {x}: canvas {c:?}, svg {w:?}, want {want:?}");
        }
    }
}

/// A knockout group of opaque art draws its elements plainly: each covers what it knocks out, and
/// masks of their shapes would leave seams along the antialiased edges. An element below full
/// opacity still knocks out through a mask.
#[test]
fn a_knockout_group_of_opaque_art_needs_no_masks() {
    let knockout = |opacity: f32| {
        let mut d = Document::new(20.0, 20.0);
        let below = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), [200, 0, 0]);
        let mut top = rect(&mut d, Rect::new(5.0, 5.0, 15.0, 15.0), [0, 0, 200]);
        top.opacity = opacity;
        let mut group = Node::group(d.alloc_id(), vec![below.into(), top.into()]);
        group.knockout = vectorcraft_doc::Knockout::On;
        add(&mut d, group);
        export(&d, &ExportOptions::default())
    };
    let opaque = knockout(1.0);
    assert!(!opaque.contains("<mask"), "{opaque}");
    assert!(within(resvg_render(&opaque, 20, 20).over_white(10, 10), [0, 0, 200], 2));
    let translucent = knockout(0.5);
    assert!(translucent.contains("<mask"), "{translucent}");
    // The top half-shows white, not the red it knocks out.
    assert!(
        within(resvg_render(&translucent, 20, 20).over_white(10, 10), [128, 128, 228], 3),
        "{:?}",
        resvg_render(&translucent, 20, 20).over_white(10, 10)
    );
}

/// Hidden members of a knockout group are written, not displayed and in their place, when hidden
/// layers are kept, whether the group needs masks or not, and also in a plain group inside it. They
/// knock out nothing.
#[test]
fn a_knockout_group_keeps_its_hidden_members_in_place() {
    for opacity in [1.0, 0.5] {
        let mut d = Document::new(20.0, 20.0);
        let mut member = |name: &str, visible: bool| {
            let mut n = rect(&mut d, Rect::new(2.0, 2.0, 18.0, 18.0), [0, 0, 200]);
            (n.name, n.visible, n.opacity) = (Some(name.into()), visible, opacity);
            std::sync::Arc::new(n)
        };
        let (first, low, mid) = (member("First", false), member("Low", true), member("Mid", false));
        let nested = vec![member("Inner", false), member("Top", true)];
        let last = member("Last", false);
        let nested = Node::group(d.alloc_id(), nested);
        let mut group = Node::group(d.alloc_id(), vec![first, low, mid, nested.into(), last]);
        group.knockout = vectorcraft_doc::Knockout::On;
        add(&mut d, group);
        let svg = |hidden_layers: bool| export(&d, &ExportOptions { hidden_layers, ..Default::default() });
        let (left_out, kept) = (svg(false), svg(true));
        let places = ["First", "Low", "Mid", "Inner", "Top", "Last"].map(|name| kept.find(&format!("id=\"{name}\"")));
        assert!(places.iter().all(Option::is_some) && places.is_sorted(), "{places:?} {kept}");
        assert_eq!(kept.matches("<mask").count(), left_out.matches("<mask").count(), "{kept}");
        assert_eq!(kept.contains("<mask"), opacity < 1.0, "{kept}");
        for name in ["First", "Mid", "Inner", "Last"] {
            assert!(!left_out.contains(&format!("id=\"{name}\"")), "{left_out}");
        }
        let (a, b) = (resvg_render(&left_out, 20, 20), resvg_render(&kept, 20, 20));
        assert_eq!(a.over_white(10, 10), b.over_white(10, 10));
    }
}

/// Hidden members of a knockout group whose masks nest are written in their place too: one between
/// two elements is in the masks around both, and knocks out nothing.
#[test]
fn hidden_members_keep_their_place_under_nested_knockout_masks() {
    let mut d = Document::new(20.0, 20.0);
    let mut hidden = |name: &str| {
        let mut n = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), [0; 3]);
        (n.name, n.visible) = (Some(name.into()), false);
        n
    };
    let (first, mid, high, last) = (hidden("First"), hidden("Mid"), hidden("High"), hidden("Last"));
    let below = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), [200, 0, 0]);
    let green = half_opaque_group(&mut d, [0, 160, 0], 0.5);
    let blue = half_opaque_group(&mut d, [0, 0, 200], 0.6);
    let elements = [first, below, mid, green, high, blue, last].map(std::sync::Arc::new);
    let mut group = Node::group(d.alloc_id(), elements.to_vec());
    group.knockout = vectorcraft_doc::Knockout::On;
    add(&mut d, group);
    let svg = |hidden_layers: bool| export(&d, &ExportOptions { hidden_layers, ..Default::default() });
    let (left_out, kept) = (svg(false), svg(true));
    let xml = roxmltree::Document::parse_with_options(&kept, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).unwrap();
    let masks_around = |name: &str| {
        let member = xml.descendants().find(|n| n.attribute("id") == Some(name));
        member.map(|n| (n.range().start, n.ancestors().filter(|a| a.has_attribute("mask")).count()))
    };
    let places = ["First", "Mid", "High", "Last"].map(masks_around);
    assert_eq!(places.map(|p| p.map(|(_, masks)| masks)), [Some(2), Some(1), Some(0), Some(0)], "{kept}");
    assert!(places.is_sorted_by_key(|p| p.map(|(at, _)| at)), "{places:?} {kept}");
    // One mask for each of the two half-opaque groups.
    assert_eq!(left_out.matches("<mask ").count(), 2, "{left_out}");
    assert_eq!(kept.matches("<mask ").count(), left_out.matches("<mask ").count(), "{kept}");
    let canvas = render_artboard(&d).over_white(10, 10);
    for svg in [&left_out, &kept] {
        let got = resvg_render(svg, 20, 20).over_white(10, 10);
        assert!(within(got, canvas, 4), "{got:?}, canvas {canvas:?}\n{svg}");
    }
}

/// A 20 × 20 square in `rgb` at 50% opacity, in a group at `opacity` whose members don't knock each
/// other out: the group's knockout shape is half opaque.
fn half_opaque_group(d: &mut Document, rgb: [u8; 3], opacity: f32) -> Node {
    half_opaque(d, Rect::new(0.0, 0.0, 20.0, 20.0), rgb, opacity)
}

/// [`half_opaque_group`] with the square `r`.
fn half_opaque(d: &mut Document, r: Rect, rgb: [u8; 3], opacity: f32) -> Node {
    let mut square = rect(d, r, rgb);
    square.opacity = 0.5;
    let mut group = Node::group(d.alloc_id(), vec![square.into()]);
    (group.opacity, group.knockout) = (opacity, vectorcraft_doc::Knockout::Off);
    group
}

/// An element of a knockout group with a partly transparent knockout shape leaves as much of the
/// art below as its shape lets through, whatever its own opacity, as on the canvas. One that paints
/// as its shape does needs no mask for it.
#[test]
fn a_translucent_knockout_shape_keeps_the_art_below_as_on_the_canvas() {
    let (red, green, blue, yellow) = ([200, 0, 0], [0, 160, 0], [0, 0, 200], [200, 200, 0]);
    /// A group's color and opacity (`None` for a plain opaque square).
    type Element = ([u8; 3], Option<f32>);
    // The elements over the red square, bottom first, the color they show and the masks they need.
    let cases: [(&[Element], [u8; 3], usize); 5] = [
        // Half of the red, half blue.
        (&[(blue, Some(1.0))], [100, 0, 100], 0),
        // Half of the red, a quarter blue.
        (&[(blue, Some(0.5))], [164, 64, 114], 1),
        // The green covers the red, and half of it shows.
        (&[(green, None), (blue, Some(0.5))], [64, 144, 114], 1),
        // A quarter of the red, an eighth green, a quarter blue.
        (&[(green, Some(0.5)), (blue, Some(0.5))], [146, 116, 146], 2),
        // An eighth of the red, a sixteenth green, a quarter blue, a tenth yellow.
        (&[(green, Some(0.5)), (blue, Some(1.0)), (yellow, Some(0.2))], [163, 148, 168], 2),
    ];
    for (over, want, masks) in cases {
        let mut d = Document::new(20.0, 20.0);
        let mut elements = vec![rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), red).into()];
        for (rgb, opacity) in over {
            let element = match opacity {
                Some(o) => half_opaque_group(&mut d, *rgb, *o),
                None => rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), *rgb),
            };
            elements.push(element.into());
        }
        let mut group = Node::group(d.alloc_id(), elements);
        group.knockout = vectorcraft_doc::Knockout::On;
        add(&mut d, group);
        let svg = export(&d, &ExportOptions::default());
        for (what, image) in [("file", resvg_render(&svg, 20, 20)), ("canvas", render_artboard(&d))] {
            let got = image.over_white(10, 10);
            assert!(within(got, want, 4), "{over:?}, {what}: {got:?}, want {want:?}\n{svg}");
        }
        assert_eq!(svg.matches("<mask ").count(), masks, "{over:?}:\n{svg}");
    }
}

/// Object opacity fades an element with its effects: it is on the group of the effect's filter, or
/// on the element when SVG omits the effect. The knockout mask allows for it with any effect.
#[test]
fn a_knockout_mask_allows_for_the_opacity_of_an_element_with_an_effect() {
    let flood = r##"<filter id="f" filterUnits="objectBoundingBox" primitiveUnits="objectBoundingBox" x="0" y="0" width="1" height="1"><feFlood flood-color="#ff0000" x="0" y="0" width="1" height="1"/></filter>"##;
    for (id, params, has_filter) in [
        ("svg.filter", serde_json::json!({ "xml": flood }), true),
        ("stylize.outerGlow", serde_json::json!({"blur": 3.0, "color": "#ffff00", "opacity": 100.0, "mode": "normal"}), true),
        ("blur.gaussian", serde_json::json!({"radius": 3.0}), true),
        ("blur.radial", serde_json::json!({"amount": 30, "quality": "draft"}), false),
    ] {
        let mut d = Document::new(60.0, 60.0);
        let below = rect(&mut d, Rect::new(0.0, 0.0, 60.0, 60.0), [255, 0, 0]);
        let mut top = rect(&mut d, Rect::new(10.0, 10.0, 50.0, 50.0), [0, 0, 255]);
        top.opacity = 0.5;
        top.appearance.effects.push(vectorcraft_doc::Effect { id: id.into(), params, visible: true });
        let mut group = Node::group(d.alloc_id(), vec![below.into(), top.into()]);
        group.knockout = vectorcraft_doc::Knockout::On;
        add(&mut d, group);
        let svg = export(&d, &ExportOptions::default());
        let xml = roxmltree::Document::parse_with_options(&svg, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).unwrap();
        let filtered = xml.descendants().find(|n| n.has_tag_name("g") && n.has_attribute("filter") && !n.ancestors().any(|a| a.has_tag_name("defs")));
        assert_eq!(filtered.is_some(), has_filter, "{id}: {svg}");
        if let Some(filtered) = filtered {
            assert_eq!(filtered.attribute("opacity"), Some("0.5"), "{id}: {svg}");
        }
        assert_eq!(svg.matches("<mask ").count(), 1, "{id}: {svg}");
        assert!(svg.contains("tableValues"), "{id}: {svg}");
    }
}

/// The art below a translucent element's half opaque drop shadow shows through it as on the canvas.
#[test]
fn a_translucent_shadow_in_a_knockout_group_keeps_the_art_below_as_on_the_canvas() {
    let mut d = Document::new(60.0, 60.0);
    let below = rect(&mut d, Rect::new(0.0, 0.0, 60.0, 60.0), [255, 0, 0]);
    let mut top = rect(&mut d, Rect::new(10.0, 10.0, 30.0, 30.0), [0, 0, 255]);
    top.opacity = 0.5;
    let params = serde_json::json!({"x": 15, "y": 15, "blur": 0, "opacity": 50, "color": "#000000", "mode": "normal"});
    top.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params, visible: true });
    let mut group = Node::group(d.alloc_id(), vec![below.into(), top.into()]);
    (group.isolate, group.knockout) = (true, vectorcraft_doc::Knockout::On);
    add(&mut d, group);
    let svg = export(&d, &ExportOptions::default());
    // The shadow alone leaves half of the red and adds a quarter black. The square leaves none of
    // the red and adds half blue.
    for ((x, y), want) in [((40, 40), [191, 64, 64]), ((15, 15), [128, 128, 255])] {
        for (what, image) in [("file", resvg_render(&svg, 60, 60)), ("canvas", render_artboard(&d))] {
            let got = image.over_white(x, y);
            assert!(within(got, want, 4), "{what} at {x},{y}: {got:?}, want {want:?}\n{svg}");
        }
    }
}

/// A blend mode in an element of an isolated knockout group has nothing below it to blend with, on
/// the canvas and in the file: an element drawn without a mask is written in an isolated group.
#[test]
fn a_blend_mode_in_a_knockout_element_does_not_reach_the_elements_below() {
    for case in ["object", "fill", "member"] {
        let mut d = Document::new(20.0, 20.0);
        let below = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), [200, 0, 0]);
        let mut top = rect(&mut d, Rect::new(5.0, 5.0, 15.0, 15.0), [0, 0, 200]);
        match case {
            "fill" => top.appearance.items.iter_mut().for_each(|i| {
                if let vectorcraft_doc::AppearanceItem::Fill(f) = i {
                    f.blend = BlendMode::Multiply;
                }
            }),
            _ => top.blend = BlendMode::Multiply,
        }
        if case == "member" {
            top = Node::group(d.alloc_id(), vec![top.into()]);
            top.knockout = vectorcraft_doc::Knockout::Off;
        }
        let mut group = Node::group(d.alloc_id(), vec![below.into(), top.into()]);
        (group.isolate, group.knockout) = (true, vectorcraft_doc::Knockout::On);
        add(&mut d, group);
        let svg = export(&d, &ExportOptions::default());
        assert!(!svg.contains("<mask"), "{case}: {svg}");
        for (what, image) in [("file", resvg_render(&svg, 20, 20)), ("canvas", render_artboard(&d))] {
            let got = image.over_white(10, 10);
            assert!(within(got, [0, 0, 200], 2), "{case}, {what}: {got:?}\n{svg}");
        }
    }
}

/// Whether a masked group of `svg` is inside another.
fn masks_nest(svg: &str) -> bool {
    let xml = roxmltree::Document::parse_with_options(svg, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).unwrap();
    xml.descendants().filter(|n| n.has_attribute("mask")).any(|n| n.ancestors().skip(1).any(|a| a.has_attribute("mask")))
}

/// A blend that fades has a step at each of many opacities. A mask hides all the art under an opaque
/// shape at any of them, so the steps are siblings, each in one mask, the export doesn't warn, and
/// the file draws as the canvas does.
#[test]
fn a_fading_blend_of_opaque_shapes_nests_no_masks() {
    let mut d = Document::new(200.0, 200.0);
    let backdrop = rect(&mut d, Rect::new(0.0, 0.0, 200.0, 200.0), [230, 200, 50]);
    add(&mut d, backdrop);
    let mut a = rect(&mut d, Rect::new(20.0, 50.0, 120.0, 150.0), [255, 0, 0]);
    a.opacity = 0.2;
    let mut b = rect(&mut d, Rect::new(60.0, 50.0, 160.0, 150.0), [0, 0, 255]);
    b.opacity = 0.8;
    let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(20), ..Default::default() };
    let mut blend = Node::new(d.alloc_id(), NodeKind::Blend { children: vec![a.into(), b.into()], spec: Box::new(spec) });
    blend.knockout = vectorcraft_doc::Knockout::On;
    add(&mut d, blend);
    let (svg, warnings) = vectorcraft_svg::export_with_report(&d, &ExportOptions::default());
    assert!(warnings.is_empty(), "{warnings:?}");
    // The two objects and the steps between them, all but the top one in a mask.
    assert_eq!(svg.matches("<mask ").count(), 21, "{svg}");
    assert!(!masks_nest(&svg), "{svg}");
    let (file, canvas) = (resvg_render(&svg, 200, 200), render_artboard(&d));
    for (x, y) in [(30, 100), (45, 100), (100, 100), (150, 100), (10, 10)] {
        let (f, c) = (file.over_white(x, y), canvas.over_white(x, y));
        assert!(within(f, c, 3), "{x},{y}: file {f:?}, canvas {c:?}");
    }
}

/// Along the antialiased edge of an opaque shape, a mask allows for the opacity of that element and
/// not for that of a partly transparent one beside it, so the edge shows as much of the art below as
/// on the canvas.
#[test]
fn the_edge_of_an_opaque_shape_keeps_its_opacity_beside_a_partly_transparent_shape() {
    let mut d = Document::new(40.0, 20.0);
    let below = rect(&mut d, Rect::new(0.0, 0.0, 40.0, 20.0), [200, 0, 0]);
    let beside = half_opaque(&mut d, Rect::new(30.0, 0.0, 40.0, 20.0), [0, 160, 0], 0.9);
    // Its left edge covers half of the pixels at 5.
    let mut top = rect(&mut d, Rect::new(5.5, 0.0, 20.0, 20.0), [0, 0, 200]);
    top.opacity = 0.2;
    let mut group = Node::group(d.alloc_id(), vec![below.into(), beside.into(), top.into()]);
    group.knockout = vectorcraft_doc::Knockout::On;
    add(&mut d, group);
    let svg = export(&d, &ExportOptions::default());
    // One mask around the element below, with a filter for each of the two opacities.
    assert_eq!((svg.matches("<mask ").count(), svg.matches("<filter ").count()), (1, 2), "{svg}");
    let (file, canvas) = (resvg_render(&svg, 40, 20), render_artboard(&d));
    for x in [2, 5, 10, 35] {
        let (f, c) = (file.over_white(x, 10), canvas.over_white(x, 10));
        assert!(within(f, c, 6), "{x}: file {f:?}, canvas {c:?}\n{svg}");
    }
}

/// Opaque knockout shapes at different opacities each let the art below show through their
/// antialiased edges as on the canvas.
#[test]
fn the_edges_of_opaque_shapes_keep_their_own_opacities() {
    let mut d = Document::new(40.0, 20.0);
    let below = rect(&mut d, Rect::new(0.0, 0.0, 40.0, 20.0), [200, 0, 0]);
    let mut left = rect(&mut d, Rect::new(5.5, 0.0, 15.0, 20.0), [0, 0, 200]);
    let mut right = rect(&mut d, Rect::new(25.5, 0.0, 35.0, 20.0), [0, 0, 200]);
    left.opacity = 0.2;
    right.opacity = 0.8;
    let mut group = Node::group(d.alloc_id(), vec![below.into(), left.into(), right.into()]);
    group.knockout = vectorcraft_doc::Knockout::On;
    add(&mut d, group);
    let svg = export(&d, &ExportOptions::default());
    assert_eq!(svg.matches("<mask ").count(), 1, "{svg}");
    let (file, canvas) = (resvg_render(&svg, 40, 20), render_artboard(&d));
    for x in [5, 25] {
        let (f, c) = (file.over_white(x, 10), canvas.over_white(x, 10));
        assert!(within(f, c, 6), "{x}: file {f:?}, canvas {c:?}\n{svg}");
    }
}

/// Elements of a knockout group at different opacities nest their masks only when their shapes can
/// be partly transparent. Object opacity, blend modes and effects that reshape paths don't make them
/// so.
#[test]
fn only_partly_transparent_shapes_nest_knockout_masks() {
    let pixels = |alpha: u8| {
        let mut out = Vec::new();
        let image = image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 200, alpha]));
        image.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        vectorcraft_doc::ImageBlob::new("image/png", out)
    };
    let opaque = ["path", "multiply", "roughen", "group", "symbol", "type", "zero-width type stroke", "opaque image", "unread JPEG"];
    let partly = ["fill", "blur", "pattern", "member", "symbol art", "clear image", "unread image"];
    for (case, nests) in opaque.map(|c| (c, false)).into_iter().chain(partly.map(|c| (c, true))) {
        let mut d = Document::new(60.0, 60.0);
        d.images.insert("opaque image".into(), pixels(255));
        d.images.insert("clear image".into(), pixels(128));
        // What these draw can't be told here, but no JPEG has transparent pixels.
        for (key, mime) in [("unread image", "image/png"), ("unread JPEG", "image/jpeg")] {
            d.images.insert(key.into(), vectorcraft_doc::ImageBlob::new(mime, b"not a picture".to_vec()));
        }
        let dot = rect(&mut d, Rect::new(0.0, 0.0, 5.0, 5.0), [0; 3]);
        d.patterns.push(vectorcraft_doc::PatternDef::new("Dots", vec![dot.into()]));
        let square = Rect::new(10.0, 10.0, 50.0, 50.0);
        let mut art = rect(&mut d, square, [0, 0, 200]);
        art.opacity = if case == "symbol art" { 0.5 } else { 1.0 };
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Badge".into(), art: art.into() });
        let mut elements = vec![std::sync::Arc::new(rect(&mut d, Rect::new(0.0, 0.0, 60.0, 60.0), [200, 0, 0]))];
        for i in 0..10 {
            let mut element = rect(&mut d, square, [0, 160, 0]);
            let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
            match case {
                "multiply" => element.blend = BlendMode::Multiply,
                "roughen" => element.appearance.effects.push(effect("distort.roughen", serde_json::json!({"size": 2.0}))),
                "blur" => element.appearance.effects.push(effect("blur.gaussian", serde_json::json!({"radius": 3.0}))),
                "fill" => element.appearance.items.iter_mut().for_each(|i| {
                    if let vectorcraft_doc::AppearanceItem::Fill(f) = i {
                        f.opacity = 0.5;
                    }
                }),
                "pattern" => element.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Dots")),
                "group" | "member" => {
                    element.opacity = if case == "member" { 0.5 } else { 1.0 };
                    element = Node::group(d.alloc_id(), vec![element.into()]);
                }
                "symbol" | "symbol art" => {
                    let kind = NodeKind::SymbolInstance { symbol: "Badge".into(), xf: craft_geom::Affine::IDENTITY };
                    element = Node::new(d.alloc_id(), kind);
                }
                "type" | "zero-width type stroke" => {
                    let mut st = CharStyle::default();
                    if case == "zero-width type stroke" {
                        st.stroke = Paint::solid(Color::BLACK);
                        st.stroke_opacity = 0.5;
                        st.stroke_width = 0.0;
                    }
                    let text = TextObject::point(Point::new(5.0, 30.0), "Wide", st);
                    element = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
                }
                "opaque image" | "clear image" | "unread image" | "unread JPEG" => {
                    let xf = craft_geom::Affine::translate((10.0, 10.0)) * craft_geom::Affine::scale(20.0);
                    let (link, placement, pixels) = (None, Default::default(), None);
                    let image = vectorcraft_doc::ImageObject { key: case.into(), width: 2, height: 2, xf, link, placement, pixels };
                    element = Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)));
                }
                _ => {}
            }
            element.opacity = if i % 2 == 0 { 0.5 } else { 0.6 };
            elements.push(element.into());
        }
        let mut group = Node::group(d.alloc_id(), elements);
        group.knockout = vectorcraft_doc::Knockout::On;
        add(&mut d, group);
        let (svg, warnings) = vectorcraft_svg::export_with_report(&d, &ExportOptions::default());
        assert_eq!(masks_nest(&svg), nests, "{case}: {svg}");
        assert_eq!(warnings.iter().any(|w| w.contains("many different opacities")), nests, "{case}: {warnings:?}");
    }
}

/// Translucent art hidden in an element, or in the art of a symbol, leaves the shape of the element
/// opaque: keeping hidden art in the file nests no masks, causes no warning and draws the same.
#[test]
fn hidden_translucent_art_in_an_element_nests_no_knockout_masks() {
    for in_symbol in [false, true] {
        let mut d = Document::new(60.0, 60.0);
        let square = Rect::new(10.0, 10.0, 50.0, 50.0);
        let art = |d: &mut Document| {
            let shown = rect(d, square, [0, 0, 200]);
            let mut hidden = rect(d, square, [0, 160, 0]);
            (hidden.visible, hidden.opacity) = (false, 0.5);
            Node::group(d.alloc_id(), vec![shown.into(), hidden.into()])
        };
        let badge = art(&mut d);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Badge".into(), art: badge.into() });
        let mut elements = vec![std::sync::Arc::new(rect(&mut d, Rect::new(0.0, 0.0, 60.0, 60.0), [200, 0, 0]))];
        for i in 0..10 {
            let mut element = if in_symbol {
                Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: craft_geom::Affine::IDENTITY })
            } else {
                art(&mut d)
            };
            element.opacity = if i % 2 == 0 { 0.5 } else { 0.6 };
            elements.push(element.into());
        }
        let mut group = Node::group(d.alloc_id(), elements);
        group.knockout = vectorcraft_doc::Knockout::On;
        add(&mut d, group);
        let svg = |hidden_layers: bool| vectorcraft_svg::export_with_report(&d, &ExportOptions { hidden_layers, ..Default::default() });
        let ((left_out, _), (kept, warnings)) = (svg(false), svg(true));
        assert!(kept.contains("display=\"none\"") && !left_out.contains("display=\"none\""), "in a symbol {in_symbol}: {kept}");
        assert!(!masks_nest(&kept), "in a symbol {in_symbol}: {kept}");
        assert!(!warnings.iter().any(|w| w.contains("many different opacities")), "in a symbol {in_symbol}: {warnings:?}");
        assert_eq!([&kept, &left_out].map(|svg| svg.matches("<mask ").count()), [10, 10], "in a symbol {in_symbol}: {kept}");
        let (a, b) = (resvg_render(&left_out, 60, 60), resvg_render(&kept, 60, 60));
        assert_eq!(a.over_white(30, 30), b.over_white(30, 30), "in a symbol {in_symbol}");
    }
}

/// Neighbors in a knockout group with partly transparent shapes, drawn at different opacities, take
/// masks nested in each other, up to a limit over all the knockout groups around them: past it the
/// elements left share one level, with a warning.
#[test]
fn a_knockout_group_of_many_opacities_stays_shallow() {
    let mut d = Document::new(200.0, 200.0);
    let colors = [[255, 0, 0], [0, 200, 0], [0, 0, 255]];
    let mut inner: Option<Node> = None;
    // Each group is the bottom element of the next, so its elements are in all the masks there.
    for _ in 0..3 {
        let mut elements: Vec<std::sync::Arc<Node>> = inner.take().into_iter().map(Into::into).collect();
        for i in 0..20 {
            let x = f64::from(i) * 2.0;
            let opacity = if i % 2 == 0 { 0.5 } else { 0.6 };
            elements.push(half_opaque(&mut d, Rect::new(20.0 + x, 50.0, 120.0 + x, 150.0), colors[i as usize % 3], opacity).into());
        }
        let mut group = Node::group(d.alloc_id(), elements);
        group.knockout = vectorcraft_doc::Knockout::On;
        inner = Some(group);
    }
    add(&mut d, inner.unwrap());
    let (svg, warnings) = vectorcraft_svg::export_with_report(&d, &ExportOptions::default());
    assert!(warnings.iter().any(|w| w.contains("many different opacities")), "{warnings:?}");
    let depth = element_depth(&svg);
    // Twenty nested masks for one of the groups alone would be deeper.
    assert!(depth < 24, "{depth}");
    let (_, notes) = vectorcraft_svg::import_with_report(&svg).unwrap();
    assert!(!notes.contains(&vectorcraft_doc::depth::merged_note()), "{notes:?}");
}

/// An instance under as many knockout masks as may nest shares its definition with one outside
/// them, which draws as on the canvas.
#[test]
fn an_instance_under_many_knockout_masks_does_not_change_the_others() {
    let mut d = Document::new(60.0, 20.0);
    let red = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), [200, 0, 0]);
    let blue = half_opaque_group(&mut d, [0, 0, 200], 0.5);
    let mut art = Node::group(d.alloc_id(), vec![red.into(), blue.into()]);
    art.knockout = vectorcraft_doc::Knockout::On;
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Badge".into(), art: art.into() });
    let instance = |d: &mut Document, x: f64| {
        Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: craft_geom::Affine::translate((x, 0.0)) })
    };
    let under = instance(&mut d, 0.0);
    let group = under_eight_masks(&mut d, vec![under]);
    add(&mut d, group);
    let beside = instance(&mut d, 40.0);
    add(&mut d, beside);
    let svg = export(&d, &ExportOptions::default());
    assert_eq!(svg.matches("<symbol ").count(), 1, "{svg}");
    for (what, image) in [("file", resvg_render(&svg, 60, 20)), ("canvas", render_artboard(&d))] {
        let got = image.over_white(50, 10);
        assert!(within(got, [164, 64, 114], 4), "{what}: {got:?}\n{svg}");
    }
}

/// A knockout group of `bottom` under eight half opaque 10 × 10 squares at its top left, which
/// alternate between two opacities: `bottom` is in as many knockout masks as may nest.
fn under_eight_masks(d: &mut Document, bottom: Vec<Node>) -> Node {
    let mut elements: Vec<std::sync::Arc<Node>> = bottom.into_iter().map(Into::into).collect();
    for i in 0..8 {
        let opacity = if i % 2 == 0 { 0.6 } else { 0.5 };
        elements.push(half_opaque(d, Rect::new(0.0, 0.0, 10.0, 10.0), [0, 160, 0], opacity).into());
    }
    let mut group = Node::group(d.alloc_id(), elements);
    group.knockout = vectorcraft_doc::Knockout::On;
    group
}

/// The art of an opacity mask and of a pattern tile is a picture of its own: the masks of a
/// knockout group in it are not counted with those around the object that uses it.
#[test]
fn knockout_masks_in_mask_art_and_pattern_tiles_are_counted_on_their_own() {
    for case in ["mask", "pattern"] {
        let mut d = Document::new(60.0, 20.0);
        let red = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), [200, 0, 0]);
        let blue = half_opaque_group(&mut d, [0, 0, 200], 0.5);
        let mut art = Node::group(d.alloc_id(), vec![red.into(), blue.into()]);
        art.knockout = vectorcraft_doc::Knockout::On;
        let mut bottom = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), [90, 90, 90]);
        if case == "mask" {
            // A partly transparent shape, which shares no level with the squares over it.
            bottom = half_opaque_group(&mut d, [90, 90, 90], 1.0);
            bottom.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
        } else {
            d.patterns.push(vectorcraft_doc::PatternDef::new("Badge", vec![art.into()]));
            bottom.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Badge"));
        }
        let group = under_eight_masks(&mut d, vec![bottom]);
        add(&mut d, group);
        let (svg, warnings) = vectorcraft_svg::export_with_report(&d, &ExportOptions::default());
        // The eight around the object, and those in its art.
        assert!(svg.matches("<mask id=\"knockout").count() > 8, "{case}: {svg}");
        assert!(!warnings.iter().any(|w| w.contains("many different opacities")), "{case}: {warnings:?}");
    }
}

/// Past the limit on nested knockout masks, an element that overlaps nothing below it needs no
/// more of them, and one with an opaque shape needs only a mask of its own on the art below: the
/// export warns when one with a partly transparent shape is left over other art.
#[test]
fn a_knockout_element_past_the_limit_warns_only_when_its_mask_would_nest() {
    for (x, opaque, warns) in [(40.0, false, false), (5.0, false, true), (5.0, true, false)] {
        let mut d = Document::new(60.0, 40.0);
        let below = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), [200, 0, 0]);
        // Clear of the eight squares.
        let r = Rect::new(x, 15.0, x + 15.0, 30.0);
        let mut beside = half_opaque(&mut d, r, [0, 0, 200], 0.5);
        if opaque {
            beside = rect(&mut d, r, [0, 0, 200]);
            beside.opacity = 0.5;
        }
        // Painted as its shape, it keeps the element beside it out of the masks of the squares.
        let between = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), [90, 90, 90]);
        let group = under_eight_masks(&mut d, vec![below, beside, between]);
        add(&mut d, group);
        let (svg, warnings) = vectorcraft_svg::export_with_report(&d, &ExportOptions::default());
        assert_eq!(warnings.iter().any(|w| w.contains("many different opacities")), warns, "x {x}, opaque {opaque}: {warnings:?}\n{svg}");
        // Without the warning, the file draws as the canvas does.
        if !warns {
            let (file, canvas) = (resvg_render(&svg, 60, 40), render_artboard(&d));
            for (px, py) in [(15, 17), (15, 25), (45, 25)] {
                let (f, c) = (file.over_white(px, py), canvas.over_white(px, py));
                assert!(within(f, c, 4), "x {x}, opaque {opaque}, {px},{py}: file {f:?}, canvas {c:?}\n{svg}");
            }
        }
    }
}

/// The pieces of a brushed stroke carry their own opacity (a bristle brush's vary). The stroke
/// paints as its knockout shape does, so it is drawn over the art below without a mask.
#[test]
fn a_knockout_group_with_a_brushed_stroke_needs_no_masks() {
    let mut d = Document::new(40.0, 40.0);
    let below = rect(&mut d, Rect::new(0.0, 0.0, 40.0, 40.0), [200, 0, 0]);
    let mut stroke = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::rgb8(0, 0, 200)), 8.0);
    stroke.brush = Some("Bristle Round".into());
    let line = shapes::line(craft_geom::Point::new(5.0, 20.0), craft_geom::Point::new(35.0, 20.0));
    let top = Node::path(d.alloc_id(), line, Appearance { items: vec![vectorcraft_doc::AppearanceItem::Stroke(stroke)], ..Default::default() });
    let mut group = Node::group(d.alloc_id(), vec![below.into(), top.into()]);
    group.knockout = vectorcraft_doc::Knockout::On;
    add(&mut d, group);
    let svg = export(&d, &ExportOptions::default());
    assert!(!svg.contains("<mask"), "{svg}");
}

/// The `x`, `y`, `width` and `height` of each `<mask>` and `<filter>` element in `svg`.
fn regions(svg: &str) -> Vec<[f64; 4]> {
    let xml = roxmltree::Document::parse_with_options(svg, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).unwrap();
    xml.descendants()
        .filter(|n| matches!(n.tag_name().name(), "mask" | "filter"))
        .map(|n| ["x", "y", "width", "height"].map(|a| n.attribute(a).and_then(|v| v.parse().ok()).unwrap_or(f64::NAN)))
        .collect()
}

/// Mask and filter regions cover the art they apply to and no more: readers draw a mask into an
/// image of its region's size, and one drawn at 200,000 units square runs out of memory.
#[test]
fn mask_and_filter_regions_cover_their_art() {
    let knockout = {
        let mut d = Document::new(40.0, 20.0);
        let below = rect(&mut d, Rect::new(0.0, 0.0, 40.0, 20.0), [200, 0, 0]);
        let mut top = rect(&mut d, Rect::new(5.0, 5.0, 15.0, 15.0), [0, 0, 200]);
        top.opacity = 0.5;
        let mut group = Node::group(d.alloc_id(), vec![below.into(), top.into()]);
        group.knockout = vectorcraft_doc::Knockout::On;
        add(&mut d, group);
        d
    };
    for (what, d) in [("clip", masked(true, false)), ("no clip, inverted", masked(false, true)), ("knockout", knockout)] {
        let svg = export(&d, &ExportOptions::default());
        let found = regions(&svg);
        assert!(!found.is_empty(), "{what}: {svg}");
        for [x, y, w, h] in found {
            // The art is 40 × 20, with 2 to spare on each side.
            assert!(x >= -2.5 && y >= -2.5 && w <= 45.0 && h <= 25.0 && w >= 40.0 && h >= 20.0, "{what}: {x} {y} {w} {h} in {svg}");
        }
    }
}

/// A mask's region reaches as far as the masked art paints: a drop shadow of the object, or of an
/// object in the masked group, shows past the object as on the canvas.
#[test]
fn a_mask_region_keeps_the_shadows_of_the_masked_art() {
    let shadow = vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        params: serde_json::json!({"x": 15, "y": 15, "blur": 0, "opacity": 100}),
        visible: true,
    };
    for in_group in [false, true] {
        let mut d = Document::new(60.0, 60.0);
        let mut red = rect(&mut d, Rect::new(10.0, 10.0, 30.0, 30.0), [255, 0, 0]);
        red.appearance.effects.push(shadow.clone());
        let mut masked = if in_group { Node::group(d.alloc_id(), vec![red.into()]) } else { red };
        // An unclipped mask lets the art show outside the mask art: all of the shadow shows.
        let art = rect(&mut d, Rect::new(10.0, 10.0, 20.0, 30.0), [255, 255, 255]);
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(art, false)));
        add(&mut d, masked);
        let svg = export(&d, &ExportOptions::default());
        let (canvas, written) = (render_artboard(&d), resvg_render(&svg, 60, 60));
        for (x, y) in [(15, 15), (40, 40), (35, 28)] {
            let (c, w) = (canvas.over_white(x, y), written.over_white(x, y));
            assert!(within(c, w, 3), "in a group {in_group}, at {x},{y}: canvas {c:?}, svg {w:?}\n{svg}");
        }
        assert!(canvas.over_white(40, 40)[0] < 100, "the shadow shows on the canvas: {:?}", canvas.over_white(40, 40));
    }
}

/// An opacity mask applies to an object with its effects, as on the canvas: it cuts off the drop
/// shadow that falls outside it, and a feather softens the object's edges, not the mask's. The file
/// reopens looking the same.
#[test]
fn an_opacity_mask_cuts_the_effects_of_its_object() {
    let white = [255; 3];
    let red = [255, 0, 0];
    let fx = |id: &str, params: serde_json::Value| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let shadow = fx("stylize.dropShadow", serde_json::json!({"x": 15, "y": 15, "blur": 2, "opacity": 100}));
    let feather = fx("stylize.feather", serde_json::json!({"radius": 8}));
    // The object, the right edge of its clipping mask, and the color at some points (`None`: the
    // shadow's). Without the mask the shadow covers 25 to 45 both ways.
    for (effect, bounds, mask_right, points) in [
        (shadow, Rect::new(10.0, 10.0, 30.0, 30.0), 35.0, [((15, 15), Some(red)), ((31, 40), None), ((38, 40), Some(white))]),
        (feather, Rect::new(5.0, 5.0, 55.0, 55.0), 30.0, [((28, 30), Some(red)), ((29, 30), Some(red)), ((32, 30), Some(white))]),
    ] {
        let mut d = Document::new(60.0, 60.0);
        let mut square = rect(&mut d, bounds, red);
        square.appearance.effects.push(effect.clone());
        let art = rect(&mut d, Rect::new(0.0, 0.0, mask_right, 60.0), white);
        square.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
        add(&mut d, square);
        let svg = export(&d, &ExportOptions::default());
        assert_eq!(imported_paths(&svg), 1, "{}:\n{svg}", effect.id);
        let back = vectorcraft_svg::import(&svg).unwrap();
        let (canvas, written, reopened) = (render_artboard(&d), resvg_render(&svg, 60, 60), render_artboard(&back));
        for ((x, y), want) in points {
            let c = canvas.over_white(x, y);
            match want {
                Some(want) => assert!(within(c, want, 3), "{} at {x},{y}: canvas {c:?}", effect.id),
                None => assert!(c[0] < 100, "{} at {x},{y}: the shadow shows inside the mask: {c:?}", effect.id),
            }
            for (what, image) in [("svg", &written), ("reopened", &reopened)] {
                let p = image.over_white(x, y);
                assert!(within(c, p, 3), "{} at {x},{y}: canvas {c:?}, {what} {p:?}\n{svg}", effect.id);
            }
        }
    }
}

/// The blend mode of an object with an opacity mask applies to the art below it, with and without
/// effects: it is on the mask's group, which isolates the art in it.
#[test]
fn a_masked_object_blends_with_the_art_below() {
    let yellow = [255, 255, 0];
    for shadowed in [false, true] {
        for opacity in [1.0, 0.5] {
            let mut d = Document::new(40.0, 20.0);
            let below = rect(&mut d, Rect::new(0.0, 0.0, 40.0, 20.0), yellow);
            let mut blue = rect(&mut d, Rect::new(0.0, 0.0, 40.0, 20.0), [0, 0, 255]);
            (blue.blend, blue.opacity) = (BlendMode::Multiply, opacity);
            if shadowed {
                blue.appearance.effects.push(drop_shadow());
            }
            let art = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), [255; 3]);
            blue.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
            add(&mut d, below);
            add(&mut d, blue);
            let svg = export(&d, &ExportOptions::default());
            let back = vectorcraft_svg::import(&svg).unwrap();
            // Blue multiplied by yellow is black, over the yellow at the object's opacity.
            let half = (255.0 * (1.0 - opacity)).round() as u8;
            for (what, image) in [("canvas", render_artboard(&d)), ("svg", resvg_render(&svg, 40, 20)), ("reopened", render_artboard(&back))] {
                let (inside, outside) = (image.over_white(10, 10), image.over_white(30, 10));
                assert!(within(inside, [half, half, 0], 3), "shadowed {shadowed}, opacity {opacity}, {what}: {inside:?}\n{svg}");
                assert!(within(outside, yellow, 3), "shadowed {shadowed}, opacity {opacity}, {what}: {outside:?}\n{svg}");
            }
        }
    }
}

const YELLOW: [u8; 3] = [255, 255, 0];

/// The warnings about blend modes that don't reach the art below, and the SVG.
fn lost_blends(d: &Document) -> (Vec<String>, String) {
    let (svg, mut warnings) = vectorcraft_svg::export_with_report(d, &ExportOptions::default());
    warnings.retain(|w| w.contains("do not blend with the art below"));
    (warnings, svg)
}

fn multiply_fills(n: &mut Node) {
    for i in &mut n.appearance.items {
        if let vectorcraft_doc::AppearanceItem::Fill(f) = i {
            f.blend = BlendMode::Multiply;
        }
    }
}

/// The elements of a knockout group that isn't isolated blend with the art below the group and hide
/// the elements under them, in the file, on the canvas and in the file opened again, whether the
/// blend mode is on the element, on its fill or on the one member of a group.
#[test]
fn knockout_elements_blend_with_the_art_below_their_group() {
    // How the cyan square blends, and its color over the yellow.
    let cases = [("object", [0, 255, 0]), ("fill", [0, 255, 0]), ("member", [0, 255, 0]), ("half", [128, 255, 0])];
    for (case, want) in cases {
        let mut d = Document::new(20.0, 20.0);
        let backdrop = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), YELLOW);
        add(&mut d, backdrop);
        let below = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), [200, 0, 0]);
        let mut cyan = rect(&mut d, Rect::new(5.0, 5.0, 15.0, 15.0), [0, 255, 255]);
        if case == "fill" {
            multiply_fills(&mut cyan);
        } else {
            cyan.blend = BlendMode::Multiply;
        }
        if case == "half" {
            cyan.opacity = 0.5;
        }
        if case == "member" {
            cyan = Node::group(d.alloc_id(), vec![cyan.into()]);
            cyan.knockout = vectorcraft_doc::Knockout::Off;
        }
        let mut magenta = rect(&mut d, Rect::new(12.0, 12.0, 20.0, 20.0), [255, 0, 255]);
        magenta.blend = BlendMode::Multiply;
        let mut group = Node::group(d.alloc_id(), vec![below.into(), cyan.into(), magenta.into()]);
        (group.isolate, group.knockout) = (false, vectorcraft_doc::Knockout::On);
        add(&mut d, group);
        let (warnings, svg) = lost_blends(&d);
        assert_eq!(warnings, Vec::<String>::new(), "{case}: {svg}");
        assert!(!svg.contains("isolation"), "{case}: {svg}");
        let back = vectorcraft_svg::import(&svg).unwrap();
        let red = [255, 0, 0];
        for (what, image) in [("canvas", render_artboard(&d)), ("file", resvg_render(&svg, 20, 20)), ("reopened", render_artboard(&back))] {
            for ((x, y), want) in [((2, 2), [200, 0, 0]), ((8, 8), want), ((14, 14), red), ((17, 17), red)] {
                let got = image.over_white(x, y);
                assert!(within(got, want, 4), "{case}, {what} at {x},{y}: {got:?}, want {want:?}\n{svg}");
            }
        }
    }
}

/// A masked object that paints one thing with a blend mode, or a masked group whose one member has
/// one, blends with the art below through its mask: the blend mode is on the mask's group.
#[test]
fn the_one_blend_mode_in_a_masked_object_reaches_the_art_below() {
    // What holds the blue, and its color over the yellow in the mask.
    for (case, want) in [("fill", [0, 0, 0]), ("member", [0, 0, 0]), ("clip", [0, 0, 0]), ("half group", [128, 128, 0])] {
        let mut d = Document::new(40.0, 20.0);
        let below = rect(&mut d, Rect::new(0.0, 0.0, 40.0, 20.0), YELLOW);
        add(&mut d, below);
        let mut blue = rect(&mut d, Rect::new(0.0, 0.0, 40.0, 20.0), [0, 0, 255]);
        let mut object = if case == "fill" {
            multiply_fills(&mut blue);
            blue
        } else {
            blue.blend = BlendMode::Multiply;
            let mut members = vec![blue.into()];
            if case == "clip" {
                let clip = shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0));
                members.insert(0, Node::path(d.alloc_id(), clip, Appearance::default()).into());
            }
            let mut group = Node::group(d.alloc_id(), members);
            group.set_clips(case == "clip");
            group
        };
        if case == "half group" {
            object.opacity = 0.5;
        }
        let art = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), [255; 3]);
        object.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
        add(&mut d, object);
        let (warnings, svg) = lost_blends(&d);
        assert_eq!(warnings, Vec::<String>::new(), "{case}: {svg}");
        assert_eq!(svg.matches("mix-blend-mode").count(), 1, "{case}: {svg}");
        assert!(!svg.contains("data-vc-blend-through"), "{case}: {svg}");
        let back = vectorcraft_svg::import(&svg).unwrap();
        for (what, image) in [("canvas", render_artboard(&d)), ("file", resvg_render(&svg, 40, 20)), ("reopened", render_artboard(&back))] {
            for (x, want) in [(10, want), (30, YELLOW)] {
                let got = image.over_white(x, 10);
                assert!(within(got, want, 3), "{case}, {what} at {x}: {got:?}, want {want:?}\n{svg}");
            }
        }
    }
}

/// The top element of a knockout group, a translucent group of one Multiply square with nothing over
/// it, blends with the art below the knockout group too: its blend mode is on the element.
#[test]
fn a_translucent_top_element_blends_with_the_art_below_its_knockout_group() {
    let mut d = Document::new(20.0, 20.0);
    let page = Rect::new(0.0, 0.0, 20.0, 20.0);
    let (backdrop, red, mut cyan) = (rect(&mut d, page, YELLOW), rect(&mut d, page, [200, 0, 0]), rect(&mut d, page, [0, 255, 255]));
    cyan.blend = BlendMode::Multiply;
    let mut top = Node::group(d.alloc_id(), vec![cyan.into()]);
    (top.opacity, top.knockout) = (0.5, vectorcraft_doc::Knockout::Off);
    let mut group = Node::group(d.alloc_id(), vec![red.into(), top.into()]);
    group.knockout = vectorcraft_doc::Knockout::On;
    add(&mut d, backdrop);
    add(&mut d, group);
    let (warnings, svg) = lost_blends(&d);
    assert_eq!(warnings, Vec::<String>::new(), "{svg}");
    let got = resvg_render(&svg, 20, 20).over_white(10, 10);
    assert!(within(got, [128, 255, 0], 3), "{got:?}\n{svg}");
}

/// A translucent or clipped group whose one member has a blend mode, and a translucent path or compound
/// path whose one fill has one, blend with the art below: the blend mode is on the element that SVG
/// isolates.
#[test]
fn the_one_blend_mode_in_an_object_that_svg_isolates_reaches_the_art_below() {
    // What holds the blue, and its color over the yellow.
    let cases = [
        ("half group", [128, 128, 0]),
        ("clip group", [0, 0, 0]),
        ("half groups", [191, 191, 0]),
        ("half path", [128, 128, 0]),
        ("half compound", [128, 128, 0]),
    ];
    for (case, want) in cases {
        let r = Rect::new(0.0, 0.0, 20.0, 20.0);
        let mut d = Document::new(20.0, 20.0);
        let (yellow, mut object) = (rect(&mut d, r, YELLOW), rect(&mut d, r, [0, 0, 255]));
        if case == "half path" {
            multiply_fills(&mut object);
        } else if case == "half compound" {
            let look = object.appearance.clone();
            let kind = NodeKind::Compound { children: vec![object.into()], rule: craft_geom::FillRule::NonZero };
            object = Node::new(d.alloc_id(), kind);
            object.appearance = look;
            multiply_fills(&mut object);
        } else {
            object.blend = BlendMode::Multiply;
            let mut members = vec![object.into()];
            if case == "clip group" {
                members.insert(0, Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::default()).into());
            }
            object = Node::group(d.alloc_id(), members);
            object.set_clips(case == "clip group");
        }
        if case == "half groups" {
            object.opacity = 0.5;
            object = Node::group(d.alloc_id(), vec![object.into()]);
        }
        if case != "clip group" {
            object.opacity = 0.5;
        }
        add(&mut d, yellow);
        add(&mut d, object);
        let (warnings, svg) = lost_blends(&d);
        assert_eq!(warnings, Vec::<String>::new(), "{case}: {svg}");
        assert_eq!(svg.matches("mix-blend-mode").count(), 1, "{case}: {svg}");
        assert!(!svg.contains("data-vc-blend-through"), "{case}: {svg}");
        let back = vectorcraft_svg::import(&svg).unwrap();
        for (what, image) in [("canvas", render_artboard(&d)), ("file", resvg_render(&svg, 20, 20)), ("reopened", render_artboard(&back))] {
            let got = image.over_white(10, 10);
            assert!(within(got, want, 3), "{case}, {what}: {got:?}, want {want:?}\n{svg}");
        }
    }
}

/// Type with the fills of `look`: its own, or with `framed` those of the frame it is set in.
fn type_painted_as(d: &mut Document, r: Rect, look: &Node, framed: bool) -> Node {
    let mut t = TextObject::point(Point::new(2.0, 15.0), "HH", CharStyle::default());
    if framed {
        t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(r) };
        t.type_path_paint = Some(Box::new(Appearance { items: look.appearance.items.clone(), ..Appearance::default() }));
    }
    let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    if !framed {
        n.appearance = look.appearance.clone();
    }
    n
}

/// Where the blend mode can't go on the element that SVG isolates, for the art beside it or an effect,
/// or as type also paints its characters, the export warns. With Isolate Blending on, nothing below the
/// object is lost, and a fill still loses the blend with the shadow of its own.
#[test]
fn a_blend_mode_that_stays_in_an_object_that_svg_isolates_is_reported() {
    let warning = "blend modes inside some translucent, clipped or filtered objects do not blend with the art below the object";
    let own_shadow = "blend modes of some fills and strokes with effects of their own do not blend with the art below them";
    let r = Rect::new(0.0, 0.0, 20.0, 20.0);
    for case in ["half group", "clip group", "shadowed group", "half path", "half path with a shadowed fill", "half type", "half type in a frame"] {
        for isolate in [false, true] {
            let mut d = Document::new(20.0, 20.0);
            let (yellow, red, mut top) = (rect(&mut d, r, YELLOW), rect(&mut d, r, [200, 0, 0]), rect(&mut d, r, [0, 255, 255]));
            let mut object = if case == "half path" {
                multiply_fills(&mut top);
                let stroke = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
                top.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(stroke));
                top
            } else if case == "half path with a shadowed fill" {
                multiply_with_effects(top, &[drop_shadow()])
            } else if case.starts_with("half type") {
                multiply_fills(&mut top);
                type_painted_as(&mut d, r, &top, case == "half type in a frame")
            } else {
                top.blend = BlendMode::Multiply;
                let mut members = vec![top.into()];
                if case != "shadowed group" {
                    members.insert(0, red.into());
                }
                if case == "clip group" {
                    members.insert(0, Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::default()).into());
                }
                Node::group(d.alloc_id(), members)
            };
            match case {
                "clip group" => object.set_clips(true),
                "shadowed group" => object.appearance.effects.push(drop_shadow()),
                _ => object.opacity = 0.5,
            }
            object.isolate = isolate;
            add(&mut d, yellow);
            add(&mut d, object);
            let (warnings, svg) = lost_blends(&d);
            let want: &[&str] = match (isolate, case == "half path with a shadowed fill") {
                (false, false) => &[warning],
                (false, true) => &[warning, own_shadow],
                (true, false) => &[],
                (true, true) => &[own_shadow],
            };
            assert_eq!(warnings, want, "{case}, isolated {isolate}: {svg}");
        }
    }
}

/// A half-opaque path whose fill has Multiply and is fully transparent loses nothing under its stroke. The
/// stroke's own blend mode, the only one that shows, goes on the path, and the file draws as the canvas does.
#[test]
fn a_blend_mode_on_fully_transparent_paint_is_not_reported() {
    let r = Rect::new(0.0, 0.0, 20.0, 20.0);
    for (stroke_blend, want) in [(BlendMode::Normal, [128, 255, 128]), (BlendMode::Multiply, [128, 255, 0])] {
        let mut d = Document::new(20.0, 20.0);
        let (yellow, mut top) = (rect(&mut d, r, YELLOW), rect(&mut d, r, [200, 0, 0]));
        multiply_fills(&mut top);
        top.appearance.fill_mut().unwrap().opacity = 0.0;
        let mut stroke = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::rgb8(0, 255, 255)), 40.0);
        stroke.blend = stroke_blend;
        top.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(stroke));
        top.opacity = 0.5;
        add(&mut d, yellow);
        add(&mut d, top);
        let (warnings, svg) = lost_blends(&d);
        assert_eq!(warnings, Vec::<String>::new(), "stroke {stroke_blend:?}: {svg}");
        let back = vectorcraft_svg::import(&svg).unwrap();
        for (what, image) in [("canvas", render_artboard(&d)), ("file", resvg_render(&svg, 20, 20)), ("reopened", render_artboard(&back))] {
            let got = image.over_white(10, 10);
            assert!(within(got, want, 3), "stroke {stroke_blend:?}, {what}: {got:?}, want {want:?}\n{svg}");
        }
    }
}

/// `n` with Multiply and `effects` on its lowest fill or stroke.
fn multiply_with_effects(mut n: Node, effects: &[vectorcraft_doc::Effect]) -> Node {
    let item = &mut n.appearance.items[0];
    item.effects_mut().extend(effects.iter().cloned());
    match item {
        vectorcraft_doc::AppearanceItem::Fill(f) => f.blend = BlendMode::Multiply,
        vectorcraft_doc::AppearanceItem::Stroke(s) => s.blend = BlendMode::Multiply,
    }
    n
}

/// A Multiply fill or stroke with a blur or a Feather of its own blends with the art below in the file:
/// its blend mode is on the group of its outermost filter.
#[test]
fn a_blending_fill_or_stroke_with_a_blur_of_its_own_reaches_the_art_below() {
    let effect = |id: &str| Effect { id: id.into(), params: serde_json::json!({"radius": 1}), visible: true };
    let (blur, feather) = (effect("blur.gaussian"), effect("stylize.feather"));
    let r = Rect::new(0.0, 0.0, 20.0, 20.0);
    // What has the blue Multiply paint, its effects, and its color over the yellow.
    let cases = [
        ("fill", vec![blur.clone()], [0, 0, 0]),
        ("fill", vec![feather.clone()], [0, 0, 0]),
        ("fill", vec![feather, blur.clone()], [0, 0, 0]),
        ("half fill", vec![blur.clone()], [128, 128, 0]),
        ("compound fill", vec![blur.clone()], [0, 0, 0]),
        ("stroke", vec![blur], [0, 0, 0]),
    ];
    for (case, effects, want) in cases {
        let mut d = Document::new(20.0, 20.0);
        let (yellow, mut blue) = (rect(&mut d, r, YELLOW), rect(&mut d, r, [0, 0, 255]));
        match case {
            "half fill" => blue.appearance.fill_mut().unwrap().opacity = 0.5,
            "compound fill" => {
                let look = blue.appearance.clone();
                blue = Node::new(d.alloc_id(), NodeKind::Compound { children: vec![blue.into()], rule: craft_geom::FillRule::NonZero });
                blue.appearance = look;
            }
            "stroke" => {
                let line = shapes::line(Point::new(0.0, 10.0), Point::new(20.0, 10.0));
                blue = Node::path(d.alloc_id(), line, Appearance::basic(Paint::None, Paint::solid(Color::rgb8(0, 0, 255)), 12.0));
                blue.appearance.items.retain(|i| !i.is_fill());
            }
            _ => {}
        }
        let filters = effects.len();
        add(&mut d, yellow);
        add(&mut d, multiply_with_effects(blue, &effects));
        let (warnings, svg) = lost_blends(&d);
        let case = format!("{case} with {filters} effects");
        assert_eq!(warnings, Vec::<String>::new(), "{case}: {svg}");
        assert!(!svg.contains("data-vc-blend-through"), "{case}: {svg}");
        let xml = roxmltree::Document::parse(&svg).unwrap();
        let blended = |e: &roxmltree::Node| e.attributes().any(|a| a.value().contains("mix-blend-mode"));
        let holders: Vec<_> = xml.descendants().filter(blended).map(|e| e.descendants().filter(|e| e.has_attribute("filter")).count()).collect();
        assert_eq!(holders, [filters], "{case}, the filter groups from the one that blends: {svg}");
        let back = vectorcraft_svg::import(&svg).unwrap();
        for (what, image) in [("canvas", render_artboard(&d)), ("file", resvg_render(&svg, 20, 20)), ("reopened", render_artboard(&back))] {
            let got = image.over_white(10, 10);
            assert!(within(got, want, 4), "{case}, {what}: {got:?}, want {want:?}\n{svg}");
        }
    }
}

/// The blend mode of a blurred fill is on its filter's group in an exported file, and in SVG Source on the
/// element of the fill inside that group.
#[test]
fn svg_source_keeps_the_blend_mode_on_the_element_of_a_blurred_fill() {
    let blur = Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 1}), visible: true };
    let mut d = Document::new(20.0, 20.0);
    let fill = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), [0, 0, 255]);
    add(&mut d, multiply_with_effects(fill, &[blur]));
    for (editor_markers, want) in [(false, [(true, 1)]), (true, [(false, 1)])] {
        let svg = export(&d, &ExportOptions { editor_markers, ..ExportOptions::default() });
        let xml = roxmltree::Document::parse(&svg).unwrap();
        let blended = |e: &roxmltree::Node| e.attributes().any(|a| a.value().contains("mix-blend-mode"));
        // Whether each element that blends has the filter, and how many filters there are from it up.
        let holders: Vec<_> = xml
            .descendants()
            .filter(blended)
            .map(|e| (e.has_attribute("filter"), e.ancestors().filter(|e| e.has_attribute("filter")).count()))
            .collect();
        assert_eq!(holders, want, "SVG Source {editor_markers}: {svg}");
    }
}

/// The object of `case` in [`a_blending_fill_with_a_shadow_of_its_own_is_reported`]: it has a Multiply
/// fill with `effect`, over the 20 × 20 page.
fn shadowed_object(d: &mut Document, case: &str, effect: Effect) -> Node {
    let r = Rect::new(0.0, 0.0, 20.0, 20.0);
    let (yellow, cyan) = (rect(d, r, YELLOW), rect(d, r, [0, 255, 255]));
    let mut object = multiply_with_effects(cyan, &[effect]);
    match case {
        "type frame" | "isolated type frame" => object = type_painted_as(d, r, &object, true),
        "isolated instance of a type frame" => {
            let art = type_painted_as(d, r, &object, true);
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Badge".into(), art: art.into() });
            object = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: craft_geom::Affine::IDENTITY });
        }
        "blurred fill" => {
            let blur = Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 1}), visible: true };
            object.appearance.items[0].effects_mut().push(blur);
        }
        "isolated type over its characters" => object = type_painted_as(d, r, &object, false),
        "isolated type without character paint" | "isolated emoji without character paint" | "isolated type over its frame alone" => {
            let framed = case == "isolated type over its frame alone";
            let mut t = type_painted_as(d, r, &yellow, framed);
            t.appearance = object.appearance.clone();
            object = t;
            let NodeKind::Text(t) = &mut object.kind else { panic!("type") };
            t.runs.iter_mut().for_each(|run| run.style.fill = Paint::None);
            if case == "isolated emoji without character paint" {
                vectorcraft_text::FontDb::global().add_font(colour_bitmap_font(false).unwrap());
                t.runs[0].text = COLOUR_CHAR.to_string();
                t.runs[0].style.font_family = colour_bitmap_family(false).into();
            }
        }
        "empty type" | "empty type in a painted frame" => {
            let mut t = type_painted_as(d, r, &yellow, case != "empty type");
            t.appearance = object.appearance.clone();
            object = t;
            let NodeKind::Text(t) = &mut object.kind else { panic!("type") };
            t.runs.iter_mut().for_each(|run| run.text.clear());
        }
        "only member of an isolated group" => object = Node::group(d.alloc_id(), vec![object.into()]),
        "member of an isolated knockout group" => {
            object = Node::group(d.alloc_id(), vec![yellow.into(), object.into()]);
            object.knockout = vectorcraft_doc::Knockout::On;
        }
        "fill over another in an isolated path" => object.appearance.items.insert(0, yellow.appearance.items[0].clone()),
        "path without points" => {
            let NodeKind::Path { path, .. } = &mut object.kind else { panic!("a path") };
            *path = Default::default();
        }
        "clear fill" => object.appearance.fill_mut().unwrap().opacity = 0.0,
        "hidden fill" => object.appearance.fill_mut().unwrap().visible = false,
        _ => {}
    }
    object.isolate = case.contains("isolated");
    object
}

/// The canvas draws the shadow or glow of a fill in a mode of its own beside the paint, and blends the paint
/// with a shadow or outer glow. SVG isolates the two together, so the export warns, also where the fill has
/// nothing else below it. It doesn't warn about a fill that doesn't show, nor about one with nothing below it
/// and a clear shadow or an inner glow, which is above the paint. The fill of isolated type can be over its
/// frame or its characters, and over an emoji whose characters have no paint. A blurred fill that also has a
/// transparent Bitmap Rasterize is reported too.
#[test]
fn a_blending_fill_with_a_shadow_of_its_own_is_reported() {
    let warning = "blend modes of some fills and strokes with effects of their own do not blend with the art below them";
    let r = Rect::new(0.0, 0.0, 20.0, 20.0);
    let effect = |id: &str| Effect { id: id.into(), params: serde_json::json!({}), visible: true };
    let bitmap = Effect { params: serde_json::json!({"colorModel": "bitmap", "background": "transparent"}), ..effect("rasterize") };
    for (case, effect, lost) in [
        ("blurred fill", bitmap, true),
        ("isolated type over its frame alone", drop_shadow(), true),
        ("isolated instance of a type frame", drop_shadow(), true),
        ("isolated instance of a type frame", clear_shadow(), false),
        ("member of an isolated knockout group", drop_shadow(), true),
        ("member of an isolated knockout group", clear_shadow(), false),
        ("path without points", drop_shadow(), false),
        ("empty type", drop_shadow(), false),
        ("empty type in a painted frame", drop_shadow(), true),
        ("fill", drop_shadow(), true),
        ("fill", effect("stylize.outerGlow"), true),
        ("fill", effect("stylize.innerGlow"), true),
        ("blurred fill", drop_shadow(), true),
        ("isolated type over its characters", drop_shadow(), true),
        ("isolated type over its characters", clear_shadow(), true),
        ("isolated type without character paint", drop_shadow(), true),
        ("isolated type without character paint", clear_shadow(), false),
        ("isolated emoji without character paint", clear_shadow(), true),
        ("type frame", drop_shadow(), true),
        ("isolated fill", drop_shadow(), true),
        ("isolated fill", effect("stylize.outerGlow"), true),
        ("isolated fill", effect("stylize.innerGlow"), false),
        ("isolated fill", clear_shadow(), false),
        ("isolated fill", Effect { visible: false, ..drop_shadow() }, false),
        ("isolated type frame", drop_shadow(), true),
        ("isolated type frame", clear_shadow(), false),
        ("only member of an isolated group", drop_shadow(), true),
        ("only member of an isolated group", clear_shadow(), false),
        ("fill over another in an isolated path", drop_shadow(), true),
        ("clear fill", drop_shadow(), false),
        ("hidden fill", drop_shadow(), false),
        ("fill", Effect { visible: false, ..drop_shadow() }, false),
    ] {
        let mut d = Document::new(20.0, 20.0);
        let yellow = rect(&mut d, r, YELLOW);
        let what = format!("{case}, {} {}, shown {}", effect.id, effect.params, effect.visible);
        let object = shadowed_object(&mut d, case, effect);
        add(&mut d, yellow);
        add(&mut d, object);
        let (warnings, svg) = lost_blends(&d);
        let want: &[&str] = if lost { &[warning] } else { &[] };
        assert_eq!(warnings, want, "{what}: {svg}");
        // An instance written as a shared definition takes the warnings kept for that definition.
        assert_eq!(svg.contains("<use "), case.contains("instance"), "{what}: {svg}");
    }
}

/// The Multiply stroke of a clipping path is written over the clipped group, not in it, so it isn't
/// reported. A clipped member that blends is, and so is the stroke when the group is translucent.
#[test]
fn a_blending_stroke_of_a_clipping_path_is_reported_only_where_it_is_isolated() {
    let r = Rect::new(0.0, 0.0, 20.0, 20.0);
    for (member_blend, opacity, lost) in [(BlendMode::Normal, 1.0, false), (BlendMode::Multiply, 1.0, true), (BlendMode::Normal, 0.5, true)] {
        let mut d = Document::new(20.0, 20.0);
        let (yellow, mut red) = (rect(&mut d, r, YELLOW), rect(&mut d, r, [200, 0, 0]));
        red.blend = member_blend;
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::rgb8(0, 255, 255)), 4.0);
        look.stroke_mut().unwrap().blend = BlendMode::Multiply;
        let clip = Node::path(d.alloc_id(), shapes::rectangle(r), look);
        let mut group = Node::group(d.alloc_id(), vec![clip.into(), red.into()]);
        group.set_clips(true);
        group.opacity = opacity;
        add(&mut d, yellow);
        add(&mut d, group);
        let (warnings, svg) = lost_blends(&d);
        assert_eq!(!warnings.is_empty(), lost, "member {member_blend:?}, opacity {opacity}: {warnings:?}\n{svg}");
    }
}

/// Cyan with Multiply in a clipping layer at `opacity`, over yellow in the layer below.
fn clipping_layer_with_multiply(opacity: f32) -> Document {
    let r = Rect::new(0.0, 0.0, 20.0, 20.0);
    let mut d = Document::new(20.0, 20.0);
    let (yellow, mut cyan) = (rect(&mut d, r, YELLOW), rect(&mut d, r, [0, 255, 255]));
    cyan.blend = BlendMode::Multiply;
    add(&mut d, yellow);
    let trim = Node::layer(d.alloc_id(), "Trim", vectorcraft_doc::LayerColor::Preset(1));
    let trim = d.insert(None, usize::MAX, trim).unwrap();
    let clip = Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::default());
    for n in [clip, cyan] {
        d.insert(Some(trim), usize::MAX, n).unwrap();
    }
    let layer = d.node_mut(trim).unwrap();
    layer.set_clips(true);
    layer.opacity = opacity;
    d
}

/// A translucent clipping layer is written with the blend mode of its one object, so the file draws as
/// the canvas does.
#[test]
fn a_translucent_clipping_layer_takes_the_one_blend_mode_in_it() {
    let d = clipping_layer_with_multiply(0.5);
    let (warnings, svg) = lost_blends(&d);
    assert_eq!(warnings, Vec::<String>::new(), "{svg}");
    let back = vectorcraft_svg::import(&svg).unwrap();
    // Half of the green that cyan over yellow makes.
    for (what, image) in [("canvas", render_artboard(&d)), ("file", resvg_render(&svg, 20, 20)), ("reopened", render_artboard(&back))] {
        let got = image.over_white(10, 10);
        assert!(within(got, [128, 255, 0], 3), "{what}: {got:?}\n{svg}");
    }
}

/// A clipping layer at full opacity keeps the blend mode of its one object inside, with the warning, so
/// that the file opens with its layers.
#[test]
fn a_clipping_layer_with_one_object_that_blends_comes_back_as_a_layer() {
    let (warnings, svg) = lost_blends(&clipping_layer_with_multiply(1.0));
    assert_eq!(warnings, ["blend modes inside some translucent, clipped or filtered objects do not blend with the art below the object"], "{svg}");
    let back = vectorcraft_svg::import(&svg).unwrap();
    let layers: Vec<_> = back.layers.iter().map(|l| (l.name.as_deref(), l.clips())).collect();
    assert_eq!(layers, [(Some("Layer 1"), false), (Some("Trim"), true)], "{svg}");
    let got = render_artboard(&back).over_white(10, 10);
    assert!(within(got, [0, 255, 0], 3), "{got:?}\n{svg}");
}

/// A Multiply stroke draws its brush art in an isolated group. In a half-opaque group, which takes the
/// stroke's blend mode, the art stays isolated, also beside a Multiply path that paints nothing. The
/// group is marked as isolated.
#[test]
fn a_blending_stroke_in_a_translucent_group_keeps_its_brush_art_isolated() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};

    let r = Rect::new(0.0, 0.0, 20.0, 20.0);
    for beside_unpainted in [false, true] {
        let mut d = Document::new(20.0, 20.0);
        let (yellow, mut art) = (rect(&mut d, r, YELLOW), rect(&mut d, r, [0, 255, 255]));
        art.blend = BlendMode::Multiply;
        store(&mut d, &[Brush { name: "Brush".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        let stroke = look.stroke_mut().unwrap();
        (stroke.brush, stroke.blend) = (Some("Brush".into()), BlendMode::Multiply);
        let line = Node::path(d.alloc_id(), shapes::line(Point::new(0.0, 10.0), Point::new(20.0, 10.0)), look);
        let mut members = vec![line.into()];
        if beside_unpainted {
            let mut unpainted = Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.0));
            unpainted.blend = BlendMode::Multiply;
            members.push(unpainted.into());
        }
        let mut group = Node::group(d.alloc_id(), members);
        group.opacity = 0.5;
        add(&mut d, yellow);
        add(&mut d, group);
        let (warnings, svg) = lost_blends(&d);
        assert_eq!(warnings, Vec::<String>::new(), "beside unpainted {beside_unpainted}: {svg}");
        assert!(svg.contains("isolation:isolate"), "beside unpainted {beside_unpainted}: {svg}");
        assert!(!svg.contains("data-vc-blend-through"), "beside unpainted {beside_unpainted}: {svg}");
        // Half of the green that cyan over yellow makes.
        let back = vectorcraft_svg::import(&svg).unwrap();
        for (what, image) in [("canvas", render_artboard(&d)), ("file", resvg_render(&svg, 20, 20)), ("reopened", render_artboard(&back))] {
            let got = image.over_white(5, 10);
            assert!(within(got, [128, 255, 0], 3), "beside unpainted {beside_unpainted}, {what}: {got:?}\n{svg}");
        }
    }
}

/// The art of an opacity mask has nothing below it: the elements of a knockout group in it don't blend
/// with the backdrop that stands for an inverted mask in the file, and no warning says so. White
/// inverts to black, which hides the object. The group is the art itself, or in it over other art.
#[test]
fn a_knockout_group_in_inverted_mask_art_does_not_blend_with_the_backdrop() {
    for over_art in [false, true] {
        let mut d = Document::new(20.0, 20.0);
        let page = Rect::new(0.0, 0.0, 20.0, 20.0);
        let (mut red, mut white) = (rect(&mut d, page, [255, 0, 0]), rect(&mut d, page, [255; 3]));
        white.blend = BlendMode::Multiply;
        let mut art = Node::group(d.alloc_id(), vec![white.into()]);
        art.knockout = vectorcraft_doc::Knockout::On;
        if over_art {
            let corner = rect(&mut d, Rect::new(0.0, 0.0, 5.0, 5.0), [255; 3]);
            art = Node::group(d.alloc_id(), vec![corner.into(), art.into()]);
        }
        let mut mask = OpacityMask::new(art, true);
        mask.invert = true;
        red.extras_mut().mask = Some(Box::new(mask));
        add(&mut d, red);
        let (warnings, svg) = lost_blends(&d);
        assert_eq!(warnings, Vec::<String>::new(), "over art {over_art}: {svg}");
        let back = vectorcraft_svg::import(&svg).unwrap();
        for (what, image) in [("canvas", render_artboard(&d)), ("file", resvg_render(&svg, 20, 20)), ("reopened", render_artboard(&back))] {
            let got = image.over_white(10, 10);
            assert!(within(got, [255; 3], 2), "over art {over_art}, {what}: {got:?}\n{svg}");
        }
    }
}

/// Mask art that has an opacity mask of its own: a blend mode in it doesn't blend with the backdrop that
/// stands for an inverted or unclipped mask in the file, and no warning says so. White inverts to
/// black, and black stays black in the unclipped mask: either hides the object.
#[test]
fn a_masked_object_in_mask_art_does_not_blend_with_the_backdrop() {
    let page = Rect::new(0.0, 0.0, 20.0, 20.0);
    for invert in [true, false] {
        let (rgb, mode) = if invert { ([255; 3], BlendMode::Multiply) } else { ([0; 3], BlendMode::Screen) };
        for case in ["fill", "member", "two members", "knockout"] {
            let mut d = Document::new(20.0, 20.0);
            let (mut red, mut square) = (rect(&mut d, page, [255, 0, 0]), rect(&mut d, page, rgb));
            let mut art = if case == "fill" {
                square.appearance.fill_mut().unwrap().blend = mode;
                square
            } else {
                square.blend = mode;
                let mut members = vec![square.into()];
                if case == "two members" {
                    members.push(rect(&mut d, page, rgb).into());
                }
                Node::group(d.alloc_id(), members)
            };
            if case == "knockout" {
                art.knockout = vectorcraft_doc::Knockout::On;
            }
            let white = rect(&mut d, page, [255; 3]);
            art.extras_mut().mask = Some(Box::new(OpacityMask::new(white, true)));
            let mut mask = OpacityMask::new(art, invert);
            mask.invert = invert;
            red.extras_mut().mask = Some(Box::new(mask));
            add(&mut d, red);
            let (warnings, svg) = lost_blends(&d);
            assert_eq!(warnings, Vec::<String>::new(), "{case}, inverted {invert}: {svg}");
            let back = vectorcraft_svg::import(&svg).unwrap();
            for (what, image) in [("canvas", render_artboard(&d)), ("file", resvg_render(&svg, 20, 20)), ("reopened", render_artboard(&back))] {
                let got = image.over_white(10, 10);
                assert!(within(got, [255; 3], 2), "{case}, inverted {invert}, {what}: {got:?}\n{svg}");
            }
        }
    }
}

/// The Multiply fill of a masked gray square in inverted mask art multiplies with the gray below it, to a
/// darker gray, whose inverse lets more of the red through. The art is a plain group, one that the file
/// isolates, or a symbol instance.
#[test]
fn a_masked_object_in_inverted_mask_art_blends_with_the_art_below_it() {
    let page = Rect::new(0.0, 0.0, 20.0, 20.0);
    // The color of the red over white.
    for (case, want) in [("plain", 64), ("isolated", 64), ("half", 32), ("half symbol", 32)] {
        let mut d = Document::new(20.0, 20.0);
        let (mut red, below, mut square) = (rect(&mut d, page, [255, 0, 0]), rect(&mut d, page, [128; 3]), rect(&mut d, page, [128; 3]));
        multiply_fills(&mut square);
        let white = rect(&mut d, page, [255; 3]);
        square.extras_mut().mask = Some(Box::new(OpacityMask::new(white, true)));
        let mut art = Node::group(d.alloc_id(), vec![below.into(), square.into()]);
        if case == "half symbol" {
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Badge".into(), art: art.into() });
            art = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: craft_geom::Affine::IDENTITY });
        }
        art.isolate = case == "isolated";
        if case.starts_with("half") {
            art.opacity = 0.5;
        }
        let mut mask = OpacityMask::new(art, true);
        mask.invert = true;
        red.extras_mut().mask = Some(Box::new(mask));
        add(&mut d, red);
        let (warnings, svg) = lost_blends(&d);
        assert_eq!(warnings, Vec::<String>::new(), "{case}: {svg}");
        for (what, image) in [("canvas", render_artboard(&d)), ("file", resvg_render(&svg, 20, 20))] {
            let got = image.over_white(10, 10);
            assert!(within(got, [255, want, want], 4), "{case}, {what}: {got:?}\n{svg}");
        }
    }
}

/// A symbol whose art is a knockout group with a Multiply element, used first in the art of an inverted
/// mask: the instance on the page still multiplies with the yellow below it, to green.
#[test]
fn a_symbol_in_inverted_mask_art_still_blends_on_the_page() {
    let mut d = Document::new(20.0, 10.0);
    let mut cyan = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), [0, 255, 255]);
    cyan.blend = BlendMode::Multiply;
    let mut art = Node::group(d.alloc_id(), vec![cyan.into()]);
    art.knockout = vectorcraft_doc::Knockout::On;
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Badge".into(), art: art.into() });
    let badge = |d: &mut Document, x: f64| {
        Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: craft_geom::Affine::translate((x, 0.0)) })
    };
    let mut red = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), [255, 0, 0]);
    let mut mask = OpacityMask::new(badge(&mut d, 0.0), true);
    mask.invert = true;
    red.extras_mut().mask = Some(Box::new(mask));
    let yellow = rect(&mut d, Rect::new(10.0, 0.0, 20.0, 10.0), [255, 255, 0]);
    let above = badge(&mut d, 10.0);
    for n in [red, yellow, above] {
        add(&mut d, n);
    }
    let svg = export(&d, &ExportOptions::default());
    let (canvas, file) = (render_artboard(&d), resvg_render(&svg, 20, 10));
    assert!(within(file.over_white(15, 5), [0, 255, 0], 3), "{:?}\n{svg}", file.over_white(15, 5));
    for x in [5, 15] {
        assert!(within(file.over_white(x, 5), canvas.over_white(x, 5), 3), "{x}: {:?}\n{svg}", file.over_white(x, 5));
    }
}

/// The steps of a live blend of Multiply squares, a knockout group, blend with the art below through
/// masks of their own. Where SVG isolates the blend, for its opacity mask, its shadow or its
/// opacity, nothing in it can reach that art, and the steps are drawn over each other without masks.
#[test]
fn the_steps_of_a_multiply_blend_take_masks_only_over_the_art_below() {
    for (case, masks) in [("plain", 21), ("masked", 1), ("shadow", 0), ("half", 0)] {
        let mut d = Document::new(200.0, 200.0);
        let backdrop = rect(&mut d, Rect::new(0.0, 0.0, 200.0, 200.0), YELLOW);
        add(&mut d, backdrop);
        let [mut a, mut b] = [20.0, 60.0].map(|x| rect(&mut d, Rect::new(x, 50.0, x + 100.0, 150.0), [0, 255, 255]));
        (a.blend, b.blend) = (BlendMode::Multiply, BlendMode::Multiply);
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(20), ..Default::default() };
        let mut blend = Node::new(d.alloc_id(), NodeKind::Blend { children: vec![a.into(), b.into()], spec: Box::new(spec) });
        blend.knockout = vectorcraft_doc::Knockout::On;
        match case {
            "masked" => {
                let art = rect(&mut d, Rect::new(0.0, 0.0, 200.0, 200.0), [255; 3]);
                blend.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
            }
            "shadow" => blend.appearance.effects.push(drop_shadow()),
            "half" => blend.opacity = 0.5,
            _ => {}
        }
        add(&mut d, blend);
        let (warnings, svg) = lost_blends(&d);
        assert_eq!(svg.matches("<mask ").count(), masks, "{case}: {svg}");
        assert_eq!(warnings.len(), usize::from(case != "plain"), "{case}: {warnings:?}");
        if case == "plain" {
            let got = resvg_render(&svg, 200, 200).over_white(90, 100);
            assert!(within(got, [0, 255, 0], 3), "{got:?}\n{svg}");
        }
    }
}

/// Where SVG can't draw the blending, the group stays isolated and the export warns once, however
/// many objects lose a blend mode. An isolated object loses nothing, and neither does a knockout
/// group in an isolated one, which has nothing below it.
#[test]
fn blend_modes_that_svg_isolates_are_reported_once() {
    let knockout = "blend modes inside some knockout groups do not blend with the art below the group";
    let masked = "blend modes inside some objects with an opacity mask do not blend with the art below the object";
    // What holds the blend mode, and the warning without isolation.
    let cases = [
        ("half knockout", knockout),
        ("translucent element", knockout),
        ("knockout in half", knockout),
        ("knockout in clip", knockout),
        ("two members", masked),
        ("fill in shadow", masked),
    ];
    for (case, warning) in cases {
        for isolate in [false, true] {
            let mut d = Document::new(40.0, 20.0);
            let below = rect(&mut d, Rect::new(0.0, 0.0, 40.0, 20.0), YELLOW);
            add(&mut d, below);
            for x in [0.0, 20.0] {
                let r = Rect::new(x, 0.0, x + 20.0, 20.0);
                let red = rect(&mut d, r, [200, 0, 0]);
                let mut top = if case == "translucent element" { half_opaque(&mut d, r, [0, 255, 255], 1.0) } else { rect(&mut d, r, [0, 255, 255]) };
                top.blend = BlendMode::Multiply;
                let mut group = Node::group(d.alloc_id(), vec![red.into(), top.into()]);
                group.isolate = isolate;
                if case == "two members" {
                    let art = rect(&mut d, r, [255; 3]);
                    group.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
                } else {
                    group.knockout = vectorcraft_doc::Knockout::On;
                }
                if case == "half knockout" {
                    group.opacity = 0.5;
                }
                if case == "fill in shadow" {
                    // One masked object that blends through its mask, in a group with a shadow.
                    group = rect(&mut d, r, [0, 255, 255]);
                    multiply_fills(&mut group);
                    group.isolate = isolate;
                    let art = rect(&mut d, r, [255; 3]);
                    group.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
                }
                let mut outer = vec![group.into()];
                if case == "knockout in clip" {
                    outer.insert(0, Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::default()).into());
                }
                let mut outer = Node::group(d.alloc_id(), outer);
                match case {
                    "knockout in half" => outer.opacity = 0.5,
                    "knockout in clip" => outer.set_clips(true),
                    "fill in shadow" => outer.appearance.effects.push(drop_shadow()),
                    _ => {}
                }
                add(&mut d, outer);
            }
            let (warnings, svg) = lost_blends(&d);
            let want: &[&str] = if isolate { &[] } else { &[warning] };
            assert_eq!(warnings, want, "{case}, isolated {isolate}: {svg}");
        }
    }
    // The mask's group takes the blend mode of the knockout group, not the one of its element.
    let mut d = Document::new(20.0, 20.0);
    let mut top = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), [0, 255, 255]);
    top.blend = BlendMode::Screen;
    let mut inner = Node::group(d.alloc_id(), vec![top.into()]);
    (inner.blend, inner.knockout) = (BlendMode::Multiply, vectorcraft_doc::Knockout::On);
    let mut outer = Node::group(d.alloc_id(), vec![inner.into()]);
    let art = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), [255; 3]);
    outer.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
    add(&mut d, outer);
    let (warnings, svg) = lost_blends(&d);
    assert_eq!(warnings, [masked], "{svg}");
    // A Multiply stroke without a width paints nothing that could blend.
    let mut d = Document::new(20.0, 20.0);
    let mut object = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), [0, 255, 255]);
    let mut stroke = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 0.0);
    stroke.blend = BlendMode::Multiply;
    object.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(stroke));
    let art = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), [255; 3]);
    object.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
    add(&mut d, object);
    let (warnings, svg) = lost_blends(&d);
    assert_eq!(warnings, Vec::<String>::new(), "{svg}");
    // The inner group and the outer one it is an element of.
    let mut d = Document::new(20.0, 20.0);
    let mut top = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), [0, 255, 255]);
    top.blend = BlendMode::Multiply;
    let mut inner = Node::group(d.alloc_id(), vec![top.into()]);
    (inner.opacity, inner.knockout) = (0.5, vectorcraft_doc::Knockout::On);
    let mut outer = Node::group(d.alloc_id(), vec![inner.into()]);
    (outer.isolate, outer.knockout) = (true, vectorcraft_doc::Knockout::On);
    add(&mut d, outer);
    let (warnings, svg) = lost_blends(&d);
    assert_eq!(warnings, Vec::<String>::new(), "{svg}");
}

/// The one member that an isolated object with an opacity mask paints has nothing below it, whatever
/// hidden art or guide is written before it, so its blend modes aren't lost.
#[test]
fn hidden_art_below_the_one_member_reports_no_lost_blend_mode() {
    let masked = "blend modes inside some objects with an opacity mask do not blend with the art below the object";
    let r = Rect::new(0.0, 0.0, 20.0, 20.0);
    // Whether the group is isolated, and the warnings.
    let cases: [(bool, &[&str]); 2] = [(true, &[]), (false, &[masked])];
    for below in ["nothing", "hidden", "guide"] {
        for hidden_layers in [false, true] {
            for (isolate, want) in cases {
                let mut d = Document::new(20.0, 20.0);
                let (red, mut top) = (rect(&mut d, r, [200, 0, 0]), rect(&mut d, r, [0, 255, 255]));
                top.blend = BlendMode::Multiply;
                let mut inner = Node::group(d.alloc_id(), vec![red.into(), top.into()]);
                let art = rect(&mut d, r, [255; 3]);
                inner.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
                let mut members = vec![inner.into()];
                if below != "nothing" {
                    let mut other = rect(&mut d, r, [0, 0, 200]);
                    if below == "hidden" {
                        other.visible = false;
                    } else if let NodeKind::Path { guide, .. } = &mut other.kind {
                        *guide = true;
                    }
                    members.insert(0, other.into());
                }
                let mut outer = Node::group(d.alloc_id(), members);
                outer.isolate = isolate;
                let art = rect(&mut d, r, [255; 3]);
                outer.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
                add(&mut d, outer);
                let options = ExportOptions { hidden_layers, ..Default::default() };
                let (svg, mut warnings) = vectorcraft_svg::export_with_report(&d, &options);
                warnings.retain(|w| w.contains("do not blend with the art below"));
                assert_eq!(warnings, want, "below {below}, hidden layers {hidden_layers}, isolated {isolate}: {svg}");
            }
        }
    }
}

/// The one member that a group with Isolate Blending paints has nothing below it, so its blend modes
/// aren't lost and it is drawn as on the canvas. With art below it in the group, or without
/// Isolate Blending, they are lost. The group clips or not.
#[test]
fn the_one_member_of_an_isolated_group_reports_no_lost_blend_mode() {
    let masked = "blend modes inside some objects with an opacity mask do not blend with the art below the object";
    let r = Rect::new(0.0, 0.0, 20.0, 20.0);
    for member in ["masked", "knockout"] {
        for clips in [false, true] {
            for (isolate, over_art) in [(true, false), (true, true), (false, false)] {
                let mut d = Document::new(20.0, 20.0);
                let (yellow, red, mut top) = (rect(&mut d, r, YELLOW), rect(&mut d, r, [200, 0, 0]), rect(&mut d, r, [0, 255, 255]));
                top.blend = BlendMode::Multiply;
                let mut inner = Node::group(d.alloc_id(), vec![red.into(), top.into()]);
                if member == "masked" {
                    let art = rect(&mut d, r, [255; 3]);
                    inner.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
                } else {
                    inner.knockout = vectorcraft_doc::Knockout::On;
                }
                let mut members = vec![inner.into()];
                if over_art {
                    members.insert(0, rect(&mut d, r, [0, 0, 200]).into());
                }
                if clips {
                    members.insert(0, Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::default()).into());
                }
                let mut outer = Node::group(d.alloc_id(), members);
                outer.set_clips(clips);
                outer.isolate = isolate;
                add(&mut d, yellow);
                add(&mut d, outer);
                let (warnings, svg) = lost_blends(&d);
                let case = format!("{member}, clips {clips}, isolated {isolate}, over art {over_art}");
                if isolate && !over_art {
                    assert_eq!(warnings, Vec::<String>::new(), "{case}: {svg}");
                    let (canvas, file) = (render_artboard(&d).over_white(10, 10), resvg_render(&svg, 20, 20).over_white(10, 10));
                    assert!(within(file, canvas, 3), "{case}: {file:?}, canvas {canvas:?}\n{svg}");
                } else if member == "masked" {
                    assert_eq!(warnings, [masked], "{case}: {svg}");
                }
            }
        }
    }
}

/// Hidden art that the options keep shows no blend modes, so the export reports none lost in it,
/// whether a hidden group, symbol instance or square with a pattern holds the art. A symbol or a
/// pattern that a visible object shows too reports them, in either order.
#[test]
fn hidden_art_reports_no_lost_blend_modes() {
    let knockout = "blend modes inside some knockout groups do not blend with the art below the group";
    let masked = "blend modes inside some objects with an opacity mask do not blend with the art below the object";
    let r = Rect::new(0.0, 0.0, 20.0, 20.0);
    let art = |d: &mut Document, case: &str| {
        let (red, mut top) = (rect(d, r, [200, 0, 0]), rect(d, r, [0, 255, 255]));
        top.blend = BlendMode::Multiply;
        let mut group = Node::group(d.alloc_id(), vec![red.into(), top.into()]);
        match case {
            "masked" => {
                let white = rect(d, r, [255; 3]);
                group.extras_mut().mask = Some(Box::new(OpacityMask::new(white, true)));
            }
            "half knockout" => (group.opacity, group.knockout) = (0.5, vectorcraft_doc::Knockout::On),
            // The translucent element of a knockout group.
            _ => {
                (group.opacity, group.knockout) = (0.5, vectorcraft_doc::Knockout::Off);
                group = Node::group(d.alloc_id(), vec![group.into()]);
                group.knockout = vectorcraft_doc::Knockout::On;
            }
        }
        group
    };
    for (case, warning) in [("masked", masked), ("half knockout", knockout), ("half element", knockout)] {
        for holder in ["group", "symbol", "pattern"] {
            for shown in [vec![false], vec![true], vec![false, true], vec![true, false]] {
                let mut d = Document::new(20.0, 20.0);
                let shared = art(&mut d, case);
                match holder {
                    "symbol" => d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Badge".into(), art: shared.into() }),
                    "pattern" => {
                        let below = rect(&mut d, r, [0, 0, 200]);
                        d.patterns.push(vectorcraft_doc::PatternDef::new("Badge", vec![below.into(), shared.into()]));
                    }
                    _ => {}
                }
                for visible in &shown {
                    let mut n = match holder {
                        "group" => {
                            let member = art(&mut d, case);
                            Node::group(d.alloc_id(), vec![member.into()])
                        }
                        "symbol" => Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: craft_geom::Affine::IDENTITY }),
                        _ => {
                            let mut square = rect(&mut d, r, [0; 3]);
                            square.appearance.fill_mut().unwrap().paint =
                                Paint::Pattern { pattern: "Badge".into(), xf: craft_geom::Affine::IDENTITY };
                            square
                        }
                    };
                    n.visible = *visible;
                    add(&mut d, n);
                }
                let options = ExportOptions { hidden_layers: true, ..Default::default() };
                let (svg, mut warnings) = vectorcraft_svg::export_with_report(&d, &options);
                warnings.retain(|w| w.contains("do not blend with the art below"));
                let want: &[&str] = if shown.contains(&true) { &[warning] } else { &[] };
                assert_eq!(warnings, want, "{case} in {holder}, shown {shown:?}: {svg}");
                assert_eq!(svg.contains("display=\"none\""), shown.contains(&false), "{case} in {holder}, shown {shown:?}: {svg}");
            }
        }
    }
}

/// SVG isolates a masked group, so the blend mode of art that an object in it shows by name is lost
/// there, which is reported: that of a symbol, a placed file or a brush. So is one on a masked object
/// in such art, in a half-opaque group. That of art that doesn't blend, that the object isolates or
/// that a stroke without paint doesn't draw isn't.
#[test]
fn groups_that_svg_isolates_report_the_lost_blend_modes_of_the_art_shown_in_them() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
    use vectorcraft_doc::{ImageBlob, LinkInfo, PlacedDocument, placed_document};

    let warning = "blend modes inside some objects with an opacity mask do not blend with the art below the object";
    let r = Rect::new(0.0, 0.0, 20.0, 20.0);
    let cases = [
        ("masked", "symbol", true),
        ("masked", "file", true),
        ("masked", "brush", true),
        ("masked", "brush without paint", false),
        ("half", "symbol", true),
        ("half", "file", true),
        ("half", "brush", true),
        ("half", "brush without paint", false),
    ];
    for (around, shows, lost) in cases {
        for (blend, isolate) in [(BlendMode::Multiply, false), (BlendMode::Multiply, true), (BlendMode::Normal, false)] {
            let case = format!("{around} group around a {shows}, {blend:?}, isolate {isolate}");
            let mut d = Document::new(20.0, 20.0);
            let (yellow, mut top, white) = (rect(&mut d, r, YELLOW), rect(&mut d, r, [0, 255, 255]), rect(&mut d, r, [255; 3]));
            top.blend = blend;
            let mask = Some(Box::new(OpacityMask::new(white, true)));
            let mut art = Node::group(d.alloc_id(), vec![top.into()]);
            if around == "half" {
                art.extras_mut().mask = mask.clone();
                art = Node::group(d.alloc_id(), vec![art.into()]);
            }
            let mut members = vec![];
            let mut n = match shows {
                "symbol" => {
                    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Badge".into(), art: art.into() });
                    Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: craft_geom::Affine::IDENTITY })
                }
                "file" => {
                    let p = PlacedDocument {
                        link: LinkInfo::new("/art/card.vectorcraft"),
                        key: format!("svg-lost-blend {case}"),
                        bounding: false,
                        page_box: Default::default(),
                        width: 20.0,
                        height: 20.0,
                        xf: craft_geom::Affine::IDENTITY,
                        placement: Default::default(),
                    };
                    let blob = ImageBlob::new("application/json", p.key.as_bytes().to_vec());
                    placed_document::prime(&p, blob.bytes.clone(), (Document::new(20.0, 20.0), art, r));
                    d.images.insert(p.key.clone(), blob);
                    // A copy without a size, which draws nothing, is searched first.
                    let empty = PlacedDocument { width: 0.0, ..p.clone() };
                    members.push(Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(empty))).into());
                    Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(p)))
                }
                _ => {
                    store(&mut d, &[Brush { name: "Brush".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
                    let mut n = rect(&mut d, r, [200, 0, 0]);
                    let stroke = if shows == "brush" { Paint::solid(Color::BLACK) } else { Paint::None };
                    n.appearance = Appearance::basic(Paint::solid(Color::rgb8(200, 0, 0)), stroke, 1.0).into();
                    n.appearance.stroke_mut().unwrap().brush = Some("Brush".into());
                    n
                }
            };
            n.isolate = isolate;
            members.push(n.into());
            let mut group = Node::group(d.alloc_id(), members);
            if around == "half" {
                group.opacity = 0.5;
            } else {
                group.extras_mut().mask = mask;
            }
            add(&mut d, yellow);
            add(&mut d, group);
            let (warnings, svg) = lost_blends(&d);
            let want: &[&str] = if lost && blend == BlendMode::Multiply && !isolate { &[warning] } else { &[] };
            assert_eq!(warnings, want, "{case}: {svg}");
        }
    }
}

/// For paths drawn as stored, only open paths and type paths use the start tile. A hidden open
/// member in a compound path contributes no start tile. Every tile counts in a symbol's art, and a
/// malformed brush entry takes no number from the brushes stored under the same name.
#[test]
fn a_brush_tile_that_a_stroke_does_not_draw_reports_no_lost_blend_mode() {
    use vectorcraft_brush::{Brush, BrushKind, PatternBrush, store};
    use vectorcraft_doc::TextKind;

    let warning = "blend modes inside some objects with an opacity mask do not blend with the art below the object";
    let r = Rect::new(0.0, 0.0, 40.0, 40.0);
    for (paths, open_member_visible, in_symbol, type_path, brush, lost) in [
        (&[true][..], None, false, false, "Ink 2", false),
        (&[false][..], None, false, false, "Ink 2", true),
        (&[true, false][..], None, false, false, "Ink 2", true),
        (&[false, true][..], None, false, false, "Ink 2", true),
        (&[true][..], Some(false), false, false, "Ink 2", false),
        (&[true][..], Some(true), false, false, "Ink 2", true),
        (&[true][..], None, true, false, "Ink 2", true),
        (&[false][..], None, true, false, "Ink 2", true),
        (&[true][..], None, true, false, "Ink", false),
        (&[true][..], None, false, true, "Ink 2", false),
        (&[false][..], None, false, true, "Ink 2", true),
    ] {
        let mut d = Document::new(40.0, 40.0);
        let (yellow, white) = (rect(&mut d, r, YELLOW), rect(&mut d, r, [255; 3]));
        let tile = Rect::new(0.0, 0.0, 2.0, 2.0);
        let (side, mut start) = (rect(&mut d, tile, [200, 0, 0]), rect(&mut d, tile, [0, 255, 255]));
        start.blend = BlendMode::Multiply;
        let kind = BrushKind::Pattern(PatternBrush { side, start: Some(start), ..Default::default() });
        let side = rect(&mut d, tile, [200, 0, 0]);
        let plain = Brush { name: "Ink".into(), kind: BrushKind::Pattern(PatternBrush { side, ..Default::default() }) };
        store(&mut d, &[plain.clone(), plain, Brush { name: "Ink".into(), kind }]);
        d.unknown.get_mut(vectorcraft_brush::DOC_KEY).unwrap()[0]["scale"] = serde_json::json!("invalid");
        add(&mut d, yellow);
        for closed in paths {
            let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
            look.stroke_mut().unwrap().brush = Some(brush.into());
            let mut path = shapes::rectangle(Rect::new(5.0, 5.0, 35.0, 35.0));
            path.subpaths[0].closed = *closed;
            let art = if let Some(visible) = open_member_visible {
                let closed = Node::path(d.alloc_id(), path, Appearance::default());
                let open_path = shapes::line(Point::new(5.0, 20.0), Point::new(35.0, 20.0));
                let mut open = Node::path(d.alloc_id(), open_path, Appearance::default());
                open.visible = visible;
                let kind = NodeKind::Compound { children: vec![closed.into(), open.into()], rule: craft_geom::FillRule::NonZero };
                let mut compound = Node::new(d.alloc_id(), kind);
                compound.appearance = look.into();
                compound
            } else if type_path {
                let mut t = TextObject::point(Point::ZERO, "Type", CharStyle { size: 8.0, ..CharStyle::default() });
                t.kind = TextKind::OnPath { path, start: 0.0, end: None };
                t.type_path_paint = Some(Box::new(look));
                Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))
            } else {
                Node::path(d.alloc_id(), path, look)
            };
            let art = if in_symbol {
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Badge".into(), art: art.into() });
                Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: craft_geom::Affine::IDENTITY })
            } else {
                art
            };
            let mut group = Node::group(d.alloc_id(), vec![art.into()]);
            group.extras_mut().mask = Some(Box::new(OpacityMask::new(white.clone(), true)));
            add(&mut d, group);
        }
        let (warnings, svg) = lost_blends(&d);
        let want: &[&str] = if lost { &[warning] } else { &[] };
        let case = format!("closed {paths:?}, open member visibility {open_member_visible:?}, in symbol {in_symbol}, type path {type_path}, {brush}");
        assert_eq!(warnings, want, "{case}: {svg}");
        assert_eq!(svg.contains("data-vc-blend-through"), lost, "{case}: {svg}");
    }
}

/// A stroke draws nothing of a brush tile at no opacity, and leaves out an instance in a tile whose own
/// art draws with a brush. A masked group loses no blend mode of theirs.
#[test]
fn blend_modes_that_a_stroke_leaves_out_of_its_brush_tile_are_not_reported() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};

    let r = Rect::new(0.0, 0.0, 20.0, 20.0);
    for (nested_brush, opacity, lost) in [(false, 1.0, true), (true, 1.0, false), (false, 0.0, false)] {
        let mut d = Document::new(20.0, 20.0);
        let (yellow, mut top, white) = (rect(&mut d, r, YELLOW), rect(&mut d, r, [0, 255, 255]), rect(&mut d, r, [255; 3]));
        top.blend = BlendMode::Multiply;
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        look.stroke_mut().unwrap().brush = Some("Brush".into());
        let line = Node::path(d.alloc_id(), shapes::line(Point::new(0.0, 10.0), Point::new(20.0, 10.0)), look);
        let mut members = vec![top.into()];
        if nested_brush {
            members.push(line.clone().into());
        }
        let art = Node::group(d.alloc_id(), members);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Badge".into(), art: art.into() });
        let badge = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: craft_geom::Affine::IDENTITY });
        let plain = rect(&mut d, r, [200, 0, 0]);
        let mut art = Node::group(d.alloc_id(), vec![plain.into(), badge.into()]);
        art.opacity = opacity;
        store(&mut d, &[Brush { name: "Brush".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
        let mut group = Node::group(d.alloc_id(), vec![line.into()]);
        group.extras_mut().mask = Some(Box::new(OpacityMask::new(white, true)));
        add(&mut d, yellow);
        add(&mut d, group);
        let (warnings, svg) = lost_blends(&d);
        let warning = "blend modes inside some objects with an opacity mask do not blend with the art below the object";
        let want: &[&str] = if lost { &[warning] } else { &[] };
        assert_eq!(warnings, want, "a brush in the symbol: {nested_brush}, the tile at {opacity}: {svg}");
    }
}

/// The canvas draws Multiply brush art straight onto the yellow below when shadows and glows are the
/// stroke's only effects. SVG isolates the art with the shadow or glow, so the export warns and marks the
/// filter's group. A blur makes a picture of the brush art, which blends with no art below it on the canvas
/// either. The picture holds the shadow when the shadow is listed before the blur, and the file loses the blend
/// with that.
#[test]
fn brush_art_that_blends_beside_a_shadow_or_glow_of_its_stroke_is_reported() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};

    let warning = "blend modes of some fills and strokes with effects of their own do not blend with the art below them";
    let r = Rect::new(0.0, 0.0, 20.0, 20.0);
    let effect = |id: &str| Effect { id: id.into(), params: serde_json::json!({}), visible: true };
    let blur = Effect { params: serde_json::json!({"radius": 1}), ..effect("blur.gaussian") };
    let hidden = Effect { visible: false, ..drop_shadow() };
    // A blur or Feather of radius 0 changes nothing on the canvas.
    let clear = |id: &str| Effect { params: serde_json::json!({"radius": 0}), ..effect(id) };
    // The effects of the stroke, whether its path isolates, whether the canvas blends the brush art with the
    // yellow, and whether the file loses that or the blend with the shadow.
    for (effects, isolated, blends, lost) in [
        (vec![drop_shadow()], false, true, true),
        (vec![effect("stylize.outerGlow")], false, true, true),
        (vec![effect("stylize.innerGlow")], false, true, true),
        (vec![drop_shadow()], true, false, true),
        (vec![effect("stylize.innerGlow")], true, false, false),
        (vec![hidden], false, true, false),
        (vec![blur.clone()], false, false, false),
        (vec![blur.clone(), drop_shadow()], false, false, false),
        (vec![drop_shadow(), blur], false, false, true),
        (vec![drop_shadow(), clear("blur.gaussian")], false, true, true),
        (vec![clear("blur.gaussian"), drop_shadow()], false, true, true),
        (vec![drop_shadow(), clear("stylize.feather")], false, true, true),
        (vec![clear("stylize.feather")], false, true, true),
    ] {
        let case = format!("{:?}, isolated: {isolated}", effects.iter().map(|e| (&e.id, &e.params, e.visible)).collect::<Vec<_>>());
        let drawn = |blend: BlendMode, fill: Paint| {
            let mut d = Document::new(20.0, 20.0);
            let (yellow, mut art) = (rect(&mut d, r, YELLOW), rect(&mut d, r, [0, 255, 255]));
            art.blend = blend;
            store(&mut d, &[Brush { name: "Brush".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
            let mut look = Appearance::basic(fill, Paint::solid(Color::BLACK), 1.0);
            let stroke = look.stroke_mut().unwrap();
            stroke.brush = Some("Brush".into());
            stroke.effects.clone_from(&effects);
            let mut line = Node::path(d.alloc_id(), shapes::line(Point::new(0.0, 10.0), Point::new(20.0, 10.0)), look);
            line.isolate = isolated;
            add(&mut d, yellow);
            add(&mut d, line);
            (lost_blends(&d), render_artboard(&d))
        };
        let ((plain, svg), without) = drawn(BlendMode::Normal, Paint::None);
        assert_eq!((plain, svg.contains("data-vc-blend-through")), (vec![], false), "{case}, art without a blend mode: {svg}");
        let ((warnings, svg), with) = drawn(BlendMode::Multiply, Paint::None);
        let want: &[&str] = if lost { &[warning] } else { &[] };
        assert_eq!(warnings, want, "{case}: {svg}");
        if lost {
            let ((warnings, svg), _) = drawn(BlendMode::Multiply, Paint::solid(Color::BLACK));
            assert_eq!(warnings, want, "{case}, with a fill below the stroke: {svg}");
        }
        let differs = (0..20).any(|x| !within(with.over_white(x, 10), without.over_white(x, 10), 8));
        assert_eq!(differs, blends, "{case}: the canvas");
        // A picture of the brush art blends with nothing below its group.
        if lost && (blends || isolated) {
            assert!(svg.contains("data-vc-blend-through"), "{case}: {svg}");
        }
    }
}

const LOST_BELOW_OBJECT: &str = "blend modes inside some translucent, clipped or filtered objects do not blend with the art below the object";
const LOST_ON_SHADOW: &str = "blend modes inside some objects with a shadow or glow do not blend with that shadow or glow";

/// A page with a group `kind` that has `effects`: a small red square and a cyan one that is `member`.
fn group_with_effects(kind: &str, member: &str, effects: &[Effect]) -> Document {
    let mut d = Document::new(40.0, 40.0);
    let red = rect(&mut d, Rect::new(5.0, 5.0, 10.0, 10.0), [200, 0, 0]);
    let mut cyan = rect(&mut d, Rect::new(5.0, 5.0, 25.0, 25.0), [0, 255, 255]);
    match member {
        "Multiply" => cyan.blend = BlendMode::Multiply,
        "Multiply fill" => multiply_fills(&mut cyan),
        "hidden Multiply" => (cyan.blend, cyan.visible) = (BlendMode::Multiply, false),
        _ => {}
    }
    let mut group = Node::group(d.alloc_id(), vec![red.into(), cyan.into()]);
    group.appearance.effects.extend(effects.iter().cloned());
    group.isolate = kind.starts_with("isolated");
    if kind == "isolated knockout" {
        group.knockout = vectorcraft_doc::Knockout::On;
    }
    if kind == "alone in an isolated group" {
        group = Node::group(d.alloc_id(), vec![group.into()]);
        group.isolate = true;
    }
    let yellow = rect(&mut d, Rect::new(0.0, 0.0, 40.0, 40.0), YELLOW);
    add(&mut d, yellow);
    add(&mut d, group);
    d
}

/// Every warning of `d` about a blend mode that the file does not apply, and the SVG.
fn all_lost_blends(d: &Document, opts: &ExportOptions) -> (Vec<String>, String) {
    let (svg, mut warnings) = vectorcraft_svg::export_with_report(d, opts);
    warnings.retain(|w| w.contains("do not blend with"));
    (warnings, svg)
}

/// A Multiply object in a group blends on the canvas with the shadow or outer glow of the group, also where
/// nothing else is below. The file draws it over them in Normal mode, so the export warns. A blur or Feather
/// listed before the shadow makes a picture of the group first, which blends with nothing. A group over other
/// art loses the blend with that art too.
#[test]
fn a_blend_mode_in_a_group_with_a_shadow_or_glow_is_reported() {
    let effect = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
    let glow = effect("stylize.outerGlow", serde_json::json!({"blur": 3, "opacity": 100, "color": "#000000", "mode": "normal"}));
    let blur = effect("blur.gaussian", serde_json::json!({"radius": 1}));
    let feather = effect("stylize.feather", serde_json::json!({"radius": 1}));
    let no_blur = effect("blur.gaussian", serde_json::json!({"radius": 0}));
    // The effects of the group, what its cyan object is, and whether that blends with the shadow or glow.
    let cases = [
        (vec![drop_shadow()], "Multiply", true),
        (vec![drop_shadow()], "Multiply fill", true),
        (vec![drop_shadow()], "hidden Multiply", false),
        (vec![drop_shadow()], "Normal", false),
        (vec![glow.clone()], "Multiply", true),
        (vec![glow], "Normal", false),
        (vec![blur.clone()], "Multiply", false),
        (vec![clear_shadow()], "Multiply", false),
        (vec![Effect { visible: false, ..drop_shadow() }], "Multiply", false),
        (vec![blur.clone(), drop_shadow()], "Multiply", false),
        (vec![feather, drop_shadow()], "Multiply", false),
        (vec![no_blur, drop_shadow()], "Multiply", true),
        (vec![drop_shadow(), blur], "Multiply", true),
    ];
    for (effects, member, on_shadow) in cases {
        for kind in ["isolated", "isolated knockout", "alone in an isolated group", "over other art"] {
            let case = format!("{kind}, {member}, {:?}", effects.iter().map(|e| (&e.id, &e.params, e.visible)).collect::<Vec<_>>());
            let d = group_with_effects(kind, member, &effects);
            let (warnings, svg) = all_lost_blends(&d, &ExportOptions::default());
            let filtered = effects.iter().any(|e| e.visible);
            let mut want = vec![];
            if kind == "over other art" && filtered && member.starts_with("Multiply") {
                want.push(LOST_BELOW_OBJECT);
            }
            if on_shadow {
                want.push(LOST_ON_SHADOW);
            }
            assert_eq!(warnings, want, "{case}: {svg}");
            if kind != "over other art" {
                // Cyan multiplied by the black shadow or glow is black.
                let (canvas, file) = (render_artboard(&d).over_white(22, 22), resvg_render(&svg, 40, 40).over_white(22, 22));
                assert_eq!(!within(canvas, file, 60), on_shadow, "{case}: canvas {canvas:?}, file {file:?}\n{svg}");
            }
        }
    }
}

/// The fill of an object with a blur of its own blends inside the picture that the blur makes, and a fully
/// transparent object shows nothing. Neither blends with the shadow of the group. The blend mode of the object
/// itself applies to the picture.
#[test]
fn a_blend_mode_that_stays_in_a_member_is_not_reported_for_the_shadow_of_its_group() {
    let blur = Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 1}), visible: true };
    for (member, blurred, opacity, on_shadow) in
        [("Multiply fill", false, 1.0, true), ("Multiply fill", true, 1.0, false), ("Multiply", true, 1.0, true), ("Multiply", false, 0.0, false)]
    {
        let mut d = group_with_effects("isolated", member, &[drop_shadow()]);
        let cyan = d.layers[0].children().unwrap().last().unwrap().children().unwrap().last().unwrap().id;
        let cyan = d.node_mut(cyan).unwrap();
        cyan.opacity = opacity;
        if blurred {
            cyan.appearance.effects.push(blur.clone());
        }
        let (warnings, svg) = all_lost_blends(&d, &ExportOptions::default());
        let case = format!("{member}, blurred: {blurred}, opacity {opacity}");
        assert_eq!(warnings.iter().filter(|w| *w == LOST_ON_SHADOW).count(), usize::from(on_shadow), "{case}: {warnings:?}\n{svg}");
        let (canvas, file) = (render_artboard(&d).over_white(22, 22), resvg_render(&svg, 40, 40).over_white(22, 22));
        assert_eq!(!within(canvas, file, 60), on_shadow, "{case}: canvas {canvas:?}, file {file:?}\n{svg}");
    }
}

#[test]
fn an_empty_path_does_not_blend_with_its_shadow_or_its_groups_shadow() {
    let mut object_doc = Document::new(40.0, 40.0);
    let mut object = rect(&mut object_doc, Rect::new(5.0, 5.0, 25.0, 25.0), [0, 255, 255]);
    let object_id = object.id;
    multiply_fills(&mut object);
    object.appearance.effects.push(drop_shadow());
    add(&mut object_doc, object);

    let group_doc = group_with_effects("isolated", "Multiply fill", &[drop_shadow()]);
    let group = group_doc.layers[0].children().unwrap().last().unwrap();
    let member_id = group.children().unwrap().last().unwrap().id;
    let opts = ExportOptions::default();
    for (case, mut doc, id) in [("object", object_doc, object_id), ("group member", group_doc, member_id)] {
        let NodeKind::Path { path, .. } = &mut doc.node_mut(id).unwrap().kind else { panic!("expected a path") };
        let shape = std::mem::take(path);
        let (warnings, svg) = all_lost_blends(&doc, &opts);
        assert_eq!(warnings.iter().filter(|w| *w == LOST_ON_SHADOW).count(), 0, "empty {case}: {warnings:?}\n{svg}");

        let NodeKind::Path { path, .. } = &mut doc.node_mut(id).unwrap().kind else { panic!("expected a path") };
        *path = shape;
        let (warnings, svg) = all_lost_blends(&doc, &opts);
        assert_eq!(warnings.iter().filter(|w| *w == LOST_ON_SHADOW).count(), 1, "restored {case}: {warnings:?}\n{svg}");
    }
}

/// A Multiply member blends with its group's shadow only when the member shows art.
#[test]
fn transparent_paint_does_not_blend_with_its_groups_shadow() {
    let opts = ExportOptions::default();
    for nested in [false, true] {
        let mut d = group_with_effects("isolated", "Multiply", &[drop_shadow()]);
        let group = d.layers[0].children().unwrap().last().unwrap();
        let group_id = group.id;
        let mut cyan = Node::clone(group.children().unwrap().last().unwrap());
        let cyan_id = cyan.id;
        if nested {
            cyan.blend = BlendMode::Normal;
            let mut member = Node::group(d.alloc_id(), vec![cyan.into()]);
            member.blend = BlendMode::Multiply;
            *d.node_mut(group_id).unwrap().children_mut().unwrap().last_mut().unwrap() = member.into();
        }
        for (opacity, expected) in [(0.0, 0), (1.0, 1)] {
            d.node_mut(cyan_id).unwrap().appearance.fill_mut().unwrap().opacity = opacity;
            let (warnings, svg) = all_lost_blends(&d, &opts);
            let shadow_warnings = warnings.iter().filter(|w| *w == LOST_ON_SHADOW).count();
            assert_eq!(shadow_warnings, expected, "nested {nested}, opacity {opacity}: {warnings:?}\n{svg}");
        }
    }
}

/// A Multiply member, or a Multiply fill of one, blends with the shadow of the group only when its paint shows on
/// the canvas, and such a fill also with a shadow of the member itself. A gradient that is clear at every stop shows
/// nothing, as the fill of a path, of characters or of a type frame, and neither does a brushed stroke at 0% opacity. A
/// brush draws its own art on a stroke with a clear gradient, an emoji has colors of its own, and a filter with a flood
/// paints over clear art.
#[test]
fn a_member_with_clear_paint_does_not_blend_with_its_groups_shadow() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    use vectorcraft_doc::{AppearanceItem, FillLayer};

    let gradient = |opacity: f32| {
        let stops = [0.0, 1.0].map(|at| GradientStop { opacity, ..GradientStop::new(at, Color::rgb8(0, 255, 255)) });
        Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops.to_vec()))))
    };
    let filled = |paint: Paint| Appearance::basic(paint, Paint::None, 0.0);
    let with_filtered_fill = |paint: Paint, opacity: f32, effects: Vec<Effect>| {
        let mut look = filled(Paint::solid(Color::rgb8(0, 255, 255)));
        look.items.push(AppearanceItem::Fill(FillLayer { blend: BlendMode::Multiply, opacity, effects, ..FillLayer::new(paint) }));
        look
    };
    let with_multiply_fill = |paint: Paint| with_filtered_fill(paint, 1.0, vec![]);
    let brushed = |paint: Paint, opacity: f32| {
        let mut look = Appearance::basic(Paint::None, paint, 1.0);
        let stroke = look.stroke_mut().unwrap();
        (stroke.brush, stroke.opacity) = (Some("Dots".into()), opacity);
        look
    };
    let typed = |fill: Paint| {
        let style = CharStyle { size: 20.0, fill, ..CharStyle::default() };
        NodeKind::Text(Box::new(TextObject::point(Point::new(5.0, 25.0), "HH", style)))
    };
    vectorcraft_text::FontDb::global().add_font(colour_bitmap_font(false).unwrap());
    let emoji = || {
        let style = CharStyle { font_family: colour_bitmap_family(false).into(), size: 20.0, fill: gradient(0.0), ..CharStyle::default() };
        NodeKind::Text(Box::new(TextObject::point(Point::new(5.0, 25.0), &COLOUR_CHAR.to_string(), style)))
    };
    // Area type whose frame has a clear gradient, with `effects` on the frame's fill.
    let framed = |text: &str, effects: Vec<Effect>| {
        let mut t = TextObject::point(Point::ZERO, text, CharStyle { size: 8.0, fill: gradient(0.0), ..CharStyle::default() });
        t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(5.0, 5.0, 25.0, 25.0)) };
        let mut frame = filled(gradient(0.0));
        *frame.items[0].effects_mut() = effects;
        t.type_path_paint = Some(Box::new(frame));
        NodeKind::Text(Box::new(t))
    };
    let filter = |xml: &str| vec![Effect { id: "svg.filter".into(), params: serde_json::json!({ "xml": xml }), visible: true }];
    let flood = || filter(r##"<filter id="Flood"><feFlood flood-color="#ff0000"/></filter>"##);
    let blur = || filter(r#"<filter id="Soft"><feGaussianBlur stdDeviation="1"/></filter>"#);
    let (black, plain) = (Paint::solid(Color::BLACK), Appearance::default());
    // The member's kind when it is no path, its fills and strokes, its own blend mode, and whether it blends with the shadow.
    let cases = [
        ("a gradient", None, filled(gradient(1.0)), BlendMode::Multiply, true),
        ("a clear gradient", None, filled(gradient(0.0)), BlendMode::Multiply, false),
        ("a fill with a gradient", None, with_multiply_fill(gradient(1.0)), BlendMode::Normal, true),
        ("a fill with a clear gradient", None, with_multiply_fill(gradient(0.0)), BlendMode::Normal, false),
        ("a clear fill that a filter paints", None, with_filtered_fill(gradient(0.0), 1.0, flood()), BlendMode::Normal, true),
        ("a clear fill with a filter that blurs", None, with_filtered_fill(gradient(0.0), 1.0, blur()), BlendMode::Normal, false),
        ("a fill at 0% that a filter paints", None, with_filtered_fill(gradient(1.0), 0.0, flood()), BlendMode::Normal, true),
        ("a fill at 0% with a filter that blurs", None, with_filtered_fill(gradient(1.0), 0.0, blur()), BlendMode::Normal, false),
        ("type with a gradient", Some(typed(gradient(1.0))), plain.clone(), BlendMode::Multiply, true),
        ("type with a clear gradient", Some(typed(gradient(0.0))), plain.clone(), BlendMode::Multiply, false),
        ("an emoji with a clear gradient", Some(emoji()), plain.clone(), BlendMode::Multiply, true),
        ("a type frame with a clear gradient", Some(framed("HH", vec![])), plain.clone(), BlendMode::Multiply, false),
        ("a type frame that a filter paints", Some(framed("HH", flood())), plain.clone(), BlendMode::Multiply, true),
        ("an empty type frame with a clear gradient", Some(framed("", vec![])), plain.clone(), BlendMode::Multiply, false),
        ("an empty type frame that a filter paints", Some(framed("", flood())), plain, BlendMode::Multiply, true),
        ("a brushed stroke", None, brushed(black.clone(), 1.0), BlendMode::Multiply, true),
        ("a brushed stroke at 0%", None, brushed(black, 0.0), BlendMode::Multiply, false),
        ("a brushed stroke with a clear gradient", None, brushed(gradient(0.0), 1.0), BlendMode::Multiply, true),
    ];
    for (case, kind, look, blend, on_shadow) in cases {
        // The fills of the member blend with a shadow of the member itself as well.
        for own in [false, true].into_iter().filter(|own| !own || blend == BlendMode::Normal) {
            let shadow = [drop_shadow()];
            let (of_group, of_member): (&[Effect], &[Effect]) = if own { (&[], &shadow) } else { (&shadow, &[]) };
            let mut d = group_with_effects("isolated", "Normal", of_group);
            let art = rect(&mut d, Rect::new(0.0, 0.0, 4.0, 4.0), [0, 255, 255]);
            store(&mut d, &[Brush { name: "Dots".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
            let cyan = d.layers[0].children().unwrap().last().unwrap().children().unwrap().last().unwrap().id;
            let cyan = d.node_mut(cyan).unwrap();
            if let Some(kind) = &kind {
                cyan.kind = kind.clone();
            }
            cyan.appearance = look.clone().into();
            cyan.appearance.effects.extend_from_slice(of_member);
            cyan.blend = blend;
            let (warnings, svg) = all_lost_blends(&d, &ExportOptions::default());
            let what = format!("{case}, a shadow of its own: {own}");
            assert_eq!(warnings.iter().filter(|w| *w == LOST_ON_SHADOW).count(), usize::from(on_shadow), "{what}: {warnings:?}\n{svg}");
            if !on_shadow {
                let (canvas, file) = (render_artboard(&d).over_white(22, 22), resvg_render(&svg, 40, 40).over_white(22, 22));
                assert!(within(canvas, file, 60), "{what}: canvas {canvas:?}, file {file:?}\n{svg}");
            }
        }
    }
}

#[test]
fn an_empty_clipping_region_hides_blending_with_the_groups_shadow() {
    use craft_geom::{BezPath, PathData};

    let opts = ExportOptions::default();
    let mut line = BezPath::new();
    line.move_to((5.0, 5.0));
    line.line_to((25.0, 5.0));
    let area = shapes::rectangle(Rect::new(5.0, 5.0, 25.0, 25.0));
    for (path, expected) in [(PathData::from_bezpath(&line), 0), (area, 1)] {
        let mut d = group_with_effects("isolated", "Multiply", &[drop_shadow()]);
        let group = d.layers[0].children().unwrap().last().unwrap();
        let group_id = group.id;
        let cyan = group.children().unwrap().last().unwrap().clone();
        let clip = Node::path(d.alloc_id(), path, Appearance::basic(Paint::None, Paint::None, 0.0));
        let mut clipped = Node::group(d.alloc_id(), vec![clip.into(), cyan]);
        clipped.set_clips(true);
        *d.node_mut(group_id).unwrap().children_mut().unwrap().last_mut().unwrap() = clipped.into();

        let (warnings, svg) = all_lost_blends(&d, &opts);
        assert_eq!(warnings.iter().filter(|w| *w == LOST_ON_SHADOW).count(), expected, "{warnings:?}\n{svg}");
    }
}

#[test]
fn blur_without_paint_does_not_blend_with_its_groups_shadow() {
    let opts = ExportOptions::default();
    for radius in [0, 2] {
        let mut d = group_with_effects("isolated", "Multiply", &[drop_shadow()]);
        let group = d.layers[0].children().unwrap().last().unwrap();
        let cyan_id = group.children().unwrap().last().unwrap().id;
        let cyan = d.node_mut(cyan_id).unwrap();
        cyan.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: serde_json::json!({ "radius": radius }), visible: true });
        let fill = std::mem::replace(&mut cyan.appearance.fill_mut().unwrap().paint, Paint::None);

        let (warnings, svg) = all_lost_blends(&d, &opts);
        assert_eq!(warnings.iter().filter(|w| *w == LOST_ON_SHADOW).count(), 0, "unpainted, radius {radius}: {warnings:?}\n{svg}");

        d.node_mut(cyan_id).unwrap().appearance.fill_mut().unwrap().paint = fill;
        let (warnings, svg) = all_lost_blends(&d, &opts);
        assert_eq!(warnings.iter().filter(|w| *w == LOST_ON_SHADOW).count(), 1, "painted, radius {radius}: {warnings:?}\n{svg}");
    }
}

/// The loss is reported once for two such groups and for a symbol that holds one. It is not reported for a
/// hidden group that the options keep in the file, or for SVG Tiny, which has no blend modes at all.
#[test]
fn a_blend_mode_lost_on_a_shadow_is_reported_once_for_art_that_shows() {
    use vectorcraft_svg::Profile;

    let defaults = ExportOptions::default;
    let cases = [
        ("one group", defaults(), true),
        ("two groups", defaults(), true),
        ("a symbol", defaults(), true),
        ("a hidden group", ExportOptions { hidden_layers: true, ..defaults() }, false),
        ("SVG Tiny", ExportOptions { profile: Profile::Tiny12, ..defaults() }, false),
    ];
    for (case, opts, reported) in cases {
        let mut d = group_with_effects("isolated", "Multiply", &[drop_shadow()]);
        let mut group = Node::clone(d.layers[0].children().unwrap().last().unwrap());
        match case {
            "two groups" => {
                let mut cyan = rect(&mut d, Rect::new(5.0, 5.0, 25.0, 25.0), [0, 255, 255]);
                cyan.blend = BlendMode::Multiply;
                let mut second = Node::group(d.alloc_id(), vec![cyan.into()]);
                second.isolate = true;
                second.appearance.effects.push(drop_shadow());
                add(&mut d, second);
            }
            "a symbol" => {
                let shown = group.id;
                group.id = d.alloc_id();
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Badge".into(), art: group.into() });
                let kind = NodeKind::SymbolInstance { symbol: "Badge".into(), xf: craft_geom::Affine::IDENTITY };
                *d.node_mut(shown).unwrap() = Node::new(shown, kind);
            }
            "a hidden group" => d.node_mut(group.id).unwrap().visible = false,
            _ => {}
        }
        let (warnings, svg) = all_lost_blends(&d, &opts);
        let want: &[&str] = if reported { &[LOST_ON_SHADOW] } else { &[] };
        assert_eq!(warnings, want, "{case}: {svg}");
        assert_eq!(svg.contains("<use "), case == "a symbol", "{case}: {svg}");
    }
}

/// Multiply brush art with nothing below its stroke blends with the stroke's own shadow or outer glow on the
/// canvas. SVG draws the art over them in Normal mode, so the export warns. Nothing is lost beside a clear
/// shadow, or an inner glow, which is above the art: the file draws as the canvas does.
#[test]
fn brush_art_that_blends_with_the_shadow_of_its_stroke_alone_is_reported() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};

    let warning = "blend modes of some fills and strokes with effects of their own do not blend with the art below them";
    let r = Rect::new(0.0, 0.0, 20.0, 20.0);
    let effect = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
    let shadow = |opacity: i32| effect("stylize.dropShadow", serde_json::json!({"x": 5, "y": 5, "blur": 0, "opacity": opacity}));
    for (stroke_effect, lost) in [
        (shadow(100), true),
        (effect("stylize.outerGlow", serde_json::json!({})), true),
        (shadow(0), false),
        (effect("stylize.innerGlow", serde_json::json!({})), false),
    ] {
        for in_knockout_group in [false, true] {
            let case = format!("{} {}, in a knockout group: {in_knockout_group}", stroke_effect.id, stroke_effect.params);
            let mut d = Document::new(20.0, 20.0);
            let mut art = rect(&mut d, r, [0, 255, 255]);
            art.blend = BlendMode::Multiply;
            store(&mut d, &[Brush { name: "Brush".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
            let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
            let stroke = look.stroke_mut().unwrap();
            stroke.brush = Some("Brush".into());
            stroke.effects = vec![stroke_effect.clone()];
            let mut object = Node::path(d.alloc_id(), shapes::line(Point::new(0.0, 10.0), Point::new(20.0, 10.0)), look);
            if in_knockout_group {
                object = Node::group(d.alloc_id(), vec![object.into()]);
                object.knockout = vectorcraft_doc::Knockout::On;
            }
            object.isolate = true;
            add(&mut d, object);
            let (warnings, svg) = lost_blends(&d);
            let want: &[&str] = if lost { &[warning] } else { &[] };
            assert_eq!(warnings, want, "{case}: {svg}");
            let (canvas, file) = (render_artboard(&d).over_white(10, 10), resvg_render(&svg, 20, 20).over_white(10, 10));
            assert_eq!(!within(canvas, file, 8), lost, "{case}: canvas {canvas:?}, file {file:?}\n{svg}");
        }
    }
}

/// A masked group loses the blend mode of the corner tile used by the flipped copy in a repeat.
#[test]
fn a_corner_tile_of_a_flipped_repeat_reports_a_lost_blend_mode() {
    use craft_geom::{BezPath, PathData};
    use vectorcraft_brush::{Brush, BrushKind, PatternBrush, store};
    use vectorcraft_doc::{RepeatKind, RepeatSpec, TileType};

    let r = Rect::new(0.0, 0.0, 40.0, 40.0);
    for repeated in [false, true] {
        let mut d = Document::new(40.0, 40.0);
        let (yellow, white) = (rect(&mut d, r, YELLOW), rect(&mut d, r, [255; 3]));
        add(&mut d, yellow);
        let tile = Rect::new(0.0, 0.0, 2.0, 2.0);
        let mut outer = rect(&mut d, tile, [0, 255, 255]);
        outer.blend = BlendMode::Multiply;
        let kind = BrushKind::Pattern(PatternBrush {
            side: rect(&mut d, tile, [200, 0, 0]),
            inner_corner: Some(rect(&mut d, tile, [200, 0, 0])),
            outer_corner: Some(outer),
            ..Default::default()
        });
        store(&mut d, &[Brush { name: "Ink".into(), kind }]);
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.5);
        look.stroke_mut().unwrap().brush = Some("Ink".into());
        let path = BezPath::from_svg("M5 10 H15 V20 H5 Z").unwrap();
        let art = Node::path(d.alloc_id(), PathData::from_bezpath(&path), look);
        let art = if repeated {
            let kind =
                RepeatKind::Grid { h_spacing: 4.0, v_spacing: 0.0, rows: 1, cols: 2, grid_type: TileType::Grid, flip_rows: false, flip_cols: true };
            Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec { kind, source: vec![art.into()] }))
        } else {
            art
        };
        let mut group = Node::group(d.alloc_id(), vec![art.into()]);
        group.extras_mut().mask = Some(Box::new(OpacityMask::new(white, true)));
        add(&mut d, group);
        let (warnings, svg) = lost_blends(&d);
        let warning = "blend modes inside some objects with an opacity mask do not blend with the art below the object";
        let want: &[&str] = if repeated { &[warning] } else { &[] };
        assert_eq!(warnings, want, "repeated {repeated}: {svg}");
    }
}

/// A Multiply stroke draws its brush art in an isolated group, so the blend mode of that art isn't lost
/// when the group of an opacity mask takes the stroke's. The cyan art over the yellow is green, on the
/// canvas and in the file opened again.
#[test]
fn a_masked_stroke_that_blends_reports_no_lost_blend_mode_of_its_brush_art() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};

    let r = Rect::new(0.0, 0.0, 20.0, 20.0);
    for in_group in [false, true] {
        let mut d = Document::new(20.0, 20.0);
        let (yellow, mut art, white) = (rect(&mut d, r, YELLOW), rect(&mut d, r, [0, 255, 255]), rect(&mut d, r, [255; 3]));
        art.blend = BlendMode::Multiply;
        store(&mut d, &[Brush { name: "Brush".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        let stroke = look.stroke_mut().unwrap();
        (stroke.brush, stroke.blend) = (Some("Brush".into()), BlendMode::Multiply);
        let mut n = Node::path(d.alloc_id(), shapes::line(Point::new(0.0, 10.0), Point::new(20.0, 10.0)), look);
        if in_group {
            n = Node::group(d.alloc_id(), vec![n.into()]);
        }
        n.extras_mut().mask = Some(Box::new(OpacityMask::new(white, true)));
        add(&mut d, yellow);
        add(&mut d, n);
        let (warnings, svg) = lost_blends(&d);
        assert_eq!(warnings, Vec::<String>::new(), "in a group {in_group}: {svg}");
        assert!(!svg.contains("data-vc-blend-through"), "in a group {in_group}: {svg}");
        let back = vectorcraft_svg::import(&svg).unwrap();
        for (what, image) in [("canvas", render_artboard(&d)), ("reopened", render_artboard(&back))] {
            let got = image.over_white(5, 10);
            assert!(within(got, [0, 255, 0], 3), "in a group {in_group}, {what}: {got:?}\n{svg}");
        }
    }
}

/// The art of a symbol instance that is isolated has nothing below it, as the only art of a pattern
/// has, so their blend modes aren't lost. They are where another instance, translucent or not, shows
/// the symbol over other art, in either order, and where they reach art in the symbol or the pattern
/// itself. The instances share the symbol's art, or each has its own.
#[test]
fn art_of_an_isolated_instance_reports_no_lost_blend_mode() {
    let warning = "blend modes inside some objects with an opacity mask do not blend with the art below the object";
    let r = Rect::new(0.0, 0.0, 20.0, 20.0);
    let art = |d: &mut Document, over_art: bool, stroke: Paint| {
        let (mut red, mut top) = (rect(d, r, [200, 0, 0]), rect(d, r, [0, 255, 255]));
        red.appearance = Appearance::basic(Paint::solid(Color::rgb8(200, 0, 0)), stroke, 1.0).into();
        top.blend = BlendMode::Multiply;
        let mut group = Node::group(d.alloc_id(), vec![red.into(), top.into()]);
        let white = rect(d, r, [255; 3]);
        group.extras_mut().mask = Some(Box::new(OpacityMask::new(white, true)));
        if over_art {
            let below = rect(d, r, [0, 0, 200]);
            group = Node::group(d.alloc_id(), vec![below.into(), group.into()]);
        }
        group
    };
    for over_art in [false, true] {
        for scale in [1.0, 2.0] {
            for uses in [vec!["plain"], vec!["isolated"], vec!["translucent"], vec!["plain", "isolated"], vec!["isolated", "plain"]] {
                let mut d = Document::new(20.0, 20.0);
                // An instance that scales a stroke has its own art.
                let art = art(&mut d, over_art, Paint::solid(Color::BLACK));
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Badge".into(), art: art.into() });
                let yellow = rect(&mut d, r, YELLOW);
                add(&mut d, yellow);
                for of in &uses {
                    let xf = craft_geom::Affine::scale(scale);
                    let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Badge".into(), xf });
                    instance.isolate = *of == "isolated";
                    instance.opacity = if *of == "translucent" { 0.5 } else { 1.0 };
                    add(&mut d, instance);
                }
                let (warnings, svg) = lost_blends(&d);
                let case = format!("over art {over_art}, scale {scale}, {uses:?}");
                let want: &[&str] = if over_art || uses != ["isolated"] { &[warning] } else { &[] };
                assert_eq!(warnings, want, "{case}: {svg}");
                assert_eq!(svg.contains("<use "), scale == 1.0, "{case}: {svg}");
            }
        }
        let mut d = Document::new(20.0, 20.0);
        // The art's own members, so that the pattern holds the art below the group beside it.
        let mut tile = vec![std::sync::Arc::new(art(&mut d, over_art, Paint::None))];
        if over_art {
            tile = tile[0].children().unwrap().clone();
        }
        d.patterns.push(vectorcraft_doc::PatternDef::new("Badge", tile));
        let mut square = rect(&mut d, r, [0; 3]);
        square.appearance.fill_mut().unwrap().paint = Paint::Pattern { pattern: "Badge".into(), xf: craft_geom::Affine::IDENTITY };
        add(&mut d, square);
        let (warnings, svg) = lost_blends(&d);
        let want: &[&str] = if over_art { &[warning] } else { &[] };
        assert_eq!(warnings, want, "pattern, over art {over_art}: {svg}");
    }
}

/// The blend modes of a knockout group in symbol art reach the art below the instance on the canvas, so
/// the export warns where SVG isolates the instance, or a group around it. With Isolate Blending on
/// they reach nothing, on the canvas either.
#[test]
fn a_knockout_group_in_symbol_art_that_svg_isolates_is_reported() {
    let warning = "blend modes inside some knockout groups do not blend with the art below the group";
    let r = Rect::new(0.0, 0.0, 20.0, 20.0);
    let cases = [("plain", false), ("half instance", true), ("shadowed instance", true), ("half group", true), ("nested symbol", true)];
    for (case, lost) in cases {
        for isolate in [false, true] {
            let mut d = Document::new(20.0, 20.0);
            let (yellow, red, mut top) = (rect(&mut d, r, YELLOW), rect(&mut d, r, [200, 0, 0]), rect(&mut d, r, [0, 255, 255]));
            top.blend = BlendMode::Multiply;
            let mut art = Node::group(d.alloc_id(), vec![red.into(), top.into()]);
            art.knockout = vectorcraft_doc::Knockout::On;
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Badge".into(), art: art.into() });
            let instance = |d: &mut Document, symbol: &str| {
                Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: craft_geom::Affine::IDENTITY })
            };
            let mut n = instance(&mut d, "Badge");
            if case == "nested symbol" {
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Holder".into(), art: n.into() });
                n = instance(&mut d, "Holder");
            }
            if case == "half group" {
                n = Node::group(d.alloc_id(), vec![n.into()]);
            }
            if case == "shadowed instance" {
                n.appearance.effects.push(drop_shadow());
            } else if case != "plain" {
                n.opacity = 0.5;
            }
            n.isolate = isolate;
            add(&mut d, yellow);
            add(&mut d, n);
            let (warnings, svg) = lost_blends(&d);
            let want: &[&str] = if lost && !isolate { &[warning] } else { &[] };
            assert_eq!(warnings, want, "{case}, isolated {isolate}: {svg}");
        }
    }
}

/// The warning about a knockout group in symbol art does not depend on which instance is written first:
/// one of the symbol that holds the group, or one of a symbol that shows it 64 or 70 symbols deep. With
/// overrides on every instance it is the same.
#[test]
fn a_knockout_group_in_symbol_art_is_reported_whichever_symbol_comes_first() {
    let warning = "blend modes inside some knockout groups do not blend with the art below the group";
    let r = Rect::new(0.0, 0.0, 20.0, 20.0);
    for overridden in [false, true] {
        let instance = |d: &mut Document, symbol: &str| {
            let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: craft_geom::Affine::IDENTITY });
            if overridden {
                let whole = vectorcraft_doc::symbol_overrides::SymbolOverride { blend: Some(BlendMode::Normal), ..Default::default() };
                n.extras_mut().symbol_overrides.push(whole);
            }
            n
        };
        for shown in [&["Badge"][..], &["Level 70"], &["Badge", "Level 64"], &["Level 64", "Badge"]] {
            let mut d = Document::new(20.0, 20.0);
            let (yellow, red, mut top) = (rect(&mut d, r, YELLOW), rect(&mut d, r, [200, 0, 0]), rect(&mut d, r, [0, 255, 255]));
            top.blend = BlendMode::Multiply;
            let mut art = Node::group(d.alloc_id(), vec![red.into(), top.into()]);
            art.knockout = vectorcraft_doc::Knockout::On;
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Badge".into(), art: art.into() });
            let mut below = "Badge".to_string();
            for level in 1..=70 {
                let art = instance(&mut d, &below);
                below = format!("Level {level}");
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: below.clone(), art: art.into() });
            }
            add(&mut d, yellow);
            for symbol in shown {
                let mut n = instance(&mut d, symbol);
                n.opacity = 0.5;
                add(&mut d, n);
            }
            let (warnings, svg) = lost_blends(&d);
            assert_eq!(warnings, [warning], "{shown:?}, overrides {overridden}: {svg}");
        }
    }
}

/// A sampled paint of None takes the paints of symbol art away, so a knockout group in it has no blend
/// mode to lose. A sampled red keeps them. The instance shows the group itself or through another symbol,
/// where its paint replaces the sampled None of the instance in that symbol.
#[test]
fn symbol_art_without_paint_reports_no_lost_blend_mode() {
    let warning = "blend modes inside some knockout groups do not blend with the art below the group";
    let r = Rect::new(0.0, 0.0, 20.0, 20.0);
    for symbol in ["Badge", "Holder"] {
        for (sampled, lost) in [(Paint::None, false), (Paint::solid(Color::rgb8(255, 0, 0)), true)] {
            let mut d = Document::new(20.0, 20.0);
            let (yellow, red, mut top) = (rect(&mut d, r, YELLOW), rect(&mut d, r, [200, 0, 0]), rect(&mut d, r, [0, 255, 255]));
            top.blend = BlendMode::Multiply;
            let mut art = Node::group(d.alloc_id(), vec![red.into(), top.into()]);
            art.knockout = vectorcraft_doc::Knockout::On;
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Badge".into(), art: art.into() });
            let mut held = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: craft_geom::Affine::IDENTITY });
            held.extras_mut().repeater_color = Some(Box::new(Paint::None));
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Holder".into(), art: held.into() });
            let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: craft_geom::Affine::IDENTITY });
            n.opacity = 0.5;
            n.extras_mut().repeater_color = Some(Box::new(sampled));
            add(&mut d, yellow);
            add(&mut d, n);
            let (warnings, svg) = lost_blends(&d);
            let want: &[&str] = if lost { &[warning] } else { &[] };
            assert_eq!(warnings, want, "{symbol}, warns {lost}: {svg}");
        }
    }
}

/// An inline graphic that its type's frame has no room for is not in the file, so its symbol's blend
/// modes aren't lost: on translucent type, in a translucent group and in the art of a translucent
/// instance. In a frame with room for its line, or with type that shrinks enough to fit, they are.
#[test]
fn an_inline_graphic_past_its_frame_reports_no_lost_blend_mode() {
    use vectorcraft_doc::AreaFit;

    let warning = "blend modes inside some knockout groups do not blend with the art below the group";
    let r = Rect::new(0.0, 0.0, 20.0, 20.0);
    let shrink = |min_percent: f64| AreaFit::ShrinkText { min_percent };
    // The height of the frame, how its type fits, and whether the graphic is drawn.
    let frames = [(60.0, AreaFit::None, true), (14.0, AreaFit::None, false), (14.0, shrink(10.0), true), (14.0, shrink(100.0), false)];
    for holder in ["type", "group", "symbol"] {
        for (height, fit, drawn) in frames {
            let mut d = Document::new(60.0, 60.0);
            let (yellow, red, mut top) = (rect(&mut d, r, YELLOW), rect(&mut d, r, [200, 0, 0]), rect(&mut d, r, [0, 255, 255]));
            top.blend = BlendMode::Multiply;
            let mut art = Node::group(d.alloc_id(), vec![red.into(), top.into()]);
            art.knockout = vectorcraft_doc::Knockout::On;
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Badge".into(), art: art.into() });
            let style = CharStyle { size: 10.0, ..CharStyle::default() };
            let mut text = TextObject::point(Point::ZERO, "First\n", style.clone());
            text.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 60.0, height)) };
            text.area.fit = fit;
            text.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("Badge"), style));
            let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
            if holder == "group" {
                n = Node::group(d.alloc_id(), vec![n.into()]);
            }
            if holder == "symbol" {
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Label".into(), art: n.into() });
                n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Label".into(), xf: craft_geom::Affine::IDENTITY });
            }
            n.opacity = 0.5;
            add(&mut d, yellow);
            add(&mut d, n);
            let (warnings, svg) = lost_blends(&d);
            let case = format!("{holder}, frame {height} pt tall, {fit:?}");
            assert_eq!(svg.contains("mix-blend-mode"), drawn, "{case}: {svg}");
            let want: &[&str] = if drawn { &[warning] } else { &[] };
            assert_eq!(warnings, want, "{case}: {svg}");
        }
    }
}

/// An instance whose symbol's art is a cyan Multiply square, as the element of a knockout group that
/// isn't isolated, multiplies with the yellow below the group, to green: on the canvas, in the file and
/// in the file opened again, over another element too. Under one that blends, the instance needs a mask,
/// whose group can't take a blend mode from its art, so the export isolates the group and warns.
#[test]
fn an_instance_in_a_knockout_group_blends_with_the_art_below_the_group() {
    let warning = "blend modes inside some knockout groups do not blend with the art below the group";
    let r = Rect::new(0.0, 0.0, 20.0, 20.0);
    for case in ["alone", "over red", "under magenta"] {
        let mut d = Document::new(20.0, 20.0);
        let (yellow, red, mut cyan) = (rect(&mut d, r, YELLOW), rect(&mut d, r, [200, 0, 0]), rect(&mut d, r, [0, 255, 255]));
        cyan.blend = BlendMode::Multiply;
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Badge".into(), art: cyan.into() });
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: craft_geom::Affine::IDENTITY });
        let mut members = vec![instance.into()];
        if case == "over red" {
            members.insert(0, red.into());
        }
        let under = case == "under magenta";
        if under {
            let mut magenta = rect(&mut d, Rect::new(14.0, 14.0, 20.0, 20.0), [255, 0, 255]);
            magenta.blend = BlendMode::Multiply;
            members.push(magenta.into());
        }
        let mut group = Node::group(d.alloc_id(), members);
        group.knockout = vectorcraft_doc::Knockout::On;
        add(&mut d, yellow);
        add(&mut d, group);
        let (warnings, svg) = lost_blends(&d);
        let want: &[&str] = if under { &[warning] } else { &[] };
        assert_eq!(warnings, want, "{case}: {svg}");
        let mut images = vec![("canvas", render_artboard(&d))];
        if !under {
            images.push(("file", resvg_render(&svg, 20, 20)));
            images.push(("reopened", render_artboard(&vectorcraft_svg::import(&svg).unwrap())));
        }
        for (what, image) in images {
            let got = image.over_white(8, 8);
            assert!(within(got, [0, 255, 0], 3), "{case}, {what}: {got:?}\n{svg}");
        }
    }
}

/// An instance that sets the Multiply art of its symbol to Normal needs no mask of its own under a magenta
/// Multiply square in a knockout group, so the magenta still blends with the yellow below the group.
#[test]
fn an_instance_that_takes_its_symbols_blend_mode_away_lets_the_one_above_it_blend() {
    let mut d = Document::new(20.0, 20.0);
    let r = Rect::new(0.0, 0.0, 20.0, 20.0);
    let (yellow, mut cyan) = (rect(&mut d, r, YELLOW), rect(&mut d, r, [0, 255, 255]));
    let mut magenta = rect(&mut d, Rect::new(10.0, 10.0, 20.0, 20.0), [255, 0, 255]);
    (cyan.blend, magenta.blend) = (BlendMode::Multiply, BlendMode::Multiply);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Badge".into(), art: cyan.into() });
    let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: craft_geom::Affine::IDENTITY });
    let normal = vectorcraft_doc::symbol_overrides::SymbolOverride { blend: Some(BlendMode::Normal), ..Default::default() };
    instance.extras_mut().symbol_overrides.push(normal);
    let mut group = Node::group(d.alloc_id(), vec![instance.into(), magenta.into()]);
    group.knockout = vectorcraft_doc::Knockout::On;
    add(&mut d, yellow);
    add(&mut d, group);
    let (warnings, svg) = lost_blends(&d);
    assert_eq!(warnings, Vec::<String>::new(), "{svg}");
    for (what, image) in [("canvas", render_artboard(&d)), ("file", resvg_render(&svg, 20, 20))] {
        for (at, want) in [(5, [0, 255, 255]), (15, [255, 0, 0])] {
            let got = image.over_white(at, at);
            assert!(within(got, want, 3), "{what} at {at}: {got:?}, want {want:?}\n{svg}");
        }
    }
}

/// SVG has no guides, so the blend mode of a guide in a group, or of its fill, isn't lost: in an
/// object with an opacity mask, in a knockout group and in a clipped group that holds a masked one. A
/// square in the guide's place loses its blend mode there.
#[test]
fn guides_report_no_lost_blend_modes() {
    let r = Rect::new(0.0, 0.0, 20.0, 20.0);
    for holder in ["masked", "knockout", "clipped"] {
        for on_fill in [false, true] {
            for is_guide in [true, false] {
                let mut d = Document::new(20.0, 20.0);
                let (yellow, red, mut top) = (rect(&mut d, r, YELLOW), rect(&mut d, r, [200, 0, 0]), rect(&mut d, r, [0, 255, 255]));
                if on_fill {
                    multiply_fills(&mut top);
                } else {
                    top.blend = BlendMode::Multiply;
                }
                let NodeKind::Path { guide, .. } = &mut top.kind else { panic!("a path") };
                *guide = is_guide;
                let mut group = Node::group(d.alloc_id(), vec![red.into(), top.into()]);
                if holder == "knockout" {
                    (group.opacity, group.knockout) = (0.5, vectorcraft_doc::Knockout::On);
                } else {
                    let art = rect(&mut d, r, [255; 3]);
                    group.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
                }
                if holder == "clipped" {
                    let clip = Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::default());
                    group = Node::group(d.alloc_id(), vec![clip.into(), group.into()]);
                    group.set_clips(true);
                }
                add(&mut d, yellow);
                add(&mut d, group);
                let (warnings, svg) = lost_blends(&d);
                assert_eq!(warnings.is_empty(), is_guide, "{holder}, on the fill {on_fill}, guide {is_guide}: {warnings:?}\n{svg}");
            }
        }
    }
}

/// What paints nothing doesn't blend, and doesn't keep the blend mode of the one member that a group
/// with an opacity mask paints from the art below: a path or type with only a stroke of zero width, and
/// a clipping path that is a guide. With a width, or with a clipping path that paints, a blend mode is
/// lost.
#[test]
fn what_paints_nothing_reports_no_lost_blend_mode() {
    let masked = "blend modes inside some objects with an opacity mask do not blend with the art below the object";
    let r = Rect::new(0.0, 0.0, 20.0, 20.0);
    let multiply_stroke = |width: f64| {
        let mut stroke = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::rgb8(0, 0, 200)), width);
        stroke.blend = BlendMode::Multiply;
        Appearance { items: vec![vectorcraft_doc::AppearanceItem::Stroke(stroke)], ..Appearance::default() }
    };
    for case in ["type", "path above", "path below", "clipping path"] {
        for paints in [false, true] {
            let mut d = Document::new(20.0, 20.0);
            let yellow = rect(&mut d, r, YELLOW);
            add(&mut d, yellow);
            let width = if paints { 2.0 } else { 0.0 };
            let mut object = match case {
                "type" => {
                    let text = TextObject::point(Point::new(2.0, 15.0), "HH", CharStyle::default());
                    let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
                    n.appearance = multiply_stroke(width).into();
                    n
                }
                "clipping path" => {
                    let mut clip = rect(&mut d, r, [0, 255, 255]);
                    clip.blend = BlendMode::Multiply;
                    if let NodeKind::Path { guide, .. } = &mut clip.kind {
                        *guide = !paints;
                    }
                    let (red, blue) = (rect(&mut d, r, [200, 0, 0]), rect(&mut d, r, [0, 0, 200]));
                    let mut group = Node::group(d.alloc_id(), vec![clip.into(), red.into(), blue.into()]);
                    group.set_clips(true);
                    group
                }
                _ => {
                    let mut cyan = rect(&mut d, r, [0, 255, 255]);
                    cyan.blend = BlendMode::Multiply;
                    let other = Node::path(d.alloc_id(), shapes::rectangle(r), multiply_stroke(width));
                    let mut members = vec![cyan.into(), other.into()];
                    if case == "path below" {
                        members.reverse();
                    }
                    Node::group(d.alloc_id(), members)
                }
            };
            let art = rect(&mut d, r, [255; 3]);
            object.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
            add(&mut d, object);
            let (warnings, svg) = lost_blends(&d);
            let want: &[&str] = if paints { &[masked] } else { &[] };
            assert_eq!(warnings, want, "{case}, paints {paints}: {svg}");
            if case.starts_with("path") && !paints {
                // Cyan multiplied by the yellow below the group.
                let got = resvg_render(&svg, 20, 20).over_white(10, 10);
                assert!(within(got, [0, 255, 0], 3), "{case}: {got:?}\n{svg}");
            }
        }
    }
    // The steps of a blend paint between a key with a stroke of zero width and one with a width.
    let mut d = Document::new(20.0, 20.0);
    let yellow = rect(&mut d, r, YELLOW);
    add(&mut d, yellow);
    let keys = [0.0, 10.0].map(|width| {
        let mut key = Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::None, Paint::solid(Color::rgb8(0, 0, 200)), width));
        key.blend = if width > 0.0 { BlendMode::Normal } else { BlendMode::Multiply };
        std::sync::Arc::new(Node::group(d.alloc_id(), vec![key.into()]))
    });
    let mut object = Node::new(d.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec: Default::default() });
    let art = rect(&mut d, r, [255; 3]);
    object.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
    add(&mut d, object);
    let (warnings, svg) = lost_blends(&d);
    assert_eq!(warnings, [masked], "{svg}");
}

fn drop_shadow() -> vectorcraft_doc::Effect {
    vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        params: serde_json::json!({"x": 15, "y": 15, "blur": 0, "opacity": 100}),
        visible: true,
    }
}

/// [`drop_shadow`] at 0% opacity, which draws nothing.
fn clear_shadow() -> Effect {
    Effect { params: serde_json::json!({"x": 15, "y": 15, "blur": 0, "opacity": 0}), ..drop_shadow() }
}

/// The shadow distances and stroke widths of a placed document in a symbol are those of the same document
/// placed on the page at the size that the instances around it give it.
#[test]
fn a_placed_document_in_a_symbol_keeps_the_size_of_its_shadow_and_stroke() {
    use craft_geom::Affine;
    use vectorcraft_doc::{ImageBlob, LinkInfo, PlacedDocument, Symbol, placed_document};

    fn numbers(svg: &str, before: &str) -> Vec<f64> {
        svg.split(before).skip(1).map(|rest| rest.split_once('"').unwrap().0.parse().unwrap()).collect()
    }
    let page = Rect::new(0.0, 0.0, 40.0, 40.0);
    for scale in [1.0, 0.5] {
        let mut written = vec![];
        for symbols in 0..3 {
            let mut d = Document::new(100.0, 100.0);
            let mut art = rect(&mut d, Rect::new(5.0, 5.0, 15.0, 15.0), YELLOW);
            art.appearance = Appearance::basic(Paint::solid(Color::rgb8(255, 255, 0)), Paint::solid(Color::BLACK), 4.0).into();
            art.appearance.effects.push(drop_shadow());
            // A symbol holds its art in a small square, which its instances enlarge.
            let small = if symbols == 0 { scale } else { 0.1 };
            let placed = PlacedDocument {
                link: LinkInfo::new("/art/shadow.vectorcraft"),
                key: format!("svg-placed-shadow {symbols} {scale}"),
                bounding: false,
                page_box: Default::default(),
                width: 40.0,
                height: 40.0,
                xf: Affine::scale(small),
                placement: Default::default(),
            };
            let blob = ImageBlob::new("application/json", placed.key.as_bytes().to_vec());
            placed_document::prime(&placed, blob.bytes.clone(), (Document::new(40.0, 40.0), art, page));
            d.images.insert(placed.key.clone(), blob);
            let mut shown = Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(placed)));
            for level in 0..symbols {
                let symbol = format!("Badge {level}");
                d.symbols.push(Symbol { dynamic: false, name: symbol.clone(), art: shown.into() });
                let xf = Affine::scale(if level + 1 == symbols { scale / small / 0.5_f64.powi(level) } else { 0.5 });
                shown = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol, xf });
            }
            add(&mut d, shown);
            let svg = export(&d, &ExportOptions::default());
            written.push((numbers(&svg, "<feOffset dx=\""), numbers(&svg, " stroke-width=\"")));
        }
        let want = (vec![15.0 * scale], vec![4.0 * scale]);
        assert_eq!(written, [want.clone(), want.clone(), want], "at {scale}, on the page, in a symbol and in two");
    }
}

/// Art in twelve symbols inside one another is in the file, and looks the same when it is opened again.
#[test]
fn art_in_twelve_nested_symbols_opens_as_on_the_canvas() {
    let mut d = Document::new(40.0, 40.0);
    let mut art = rect(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), [18, 171, 52]);
    for level in 0..12 {
        let symbol = format!("Level {level}");
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: symbol.clone(), art: art.into() });
        art = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol, xf: craft_geom::Affine::translate((1.0, 1.0)) });
    }
    add(&mut d, art);
    let svg = export(&d, &ExportOptions::default());
    let (back, _) = vectorcraft_svg::import_with_report(&svg).unwrap();
    let (canvas, opened) = (render_artboard(&d), render_artboard(&back));
    for (at, want) in [(17, [18, 171, 52]), (5, [255; 3])] {
        assert_eq!((canvas.over_white(at, at), opened.over_white(at, at)), (want, want), "at {at}: {svg}");
    }
}

/// Whether every `<g mask>` in `svg` starts with a hidden, unpainted rectangle over its mask's region,
/// and whether any does.
fn spanning_rects(svg: &str) -> (bool, bool) {
    let spans = masked_group_spans(svg);
    (spans.iter().all(|s| *s), spans.iter().any(|s| *s))
}

/// For each `<g mask>` in `svg`, in document order, whether it starts with a hidden, unpainted
/// rectangle over its mask's region.
fn masked_group_spans(svg: &str) -> Vec<bool> {
    let xml = roxmltree::Document::parse_with_options(svg, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).unwrap();
    let spans: Vec<bool> = xml
        .descendants()
        .filter(|n| n.has_tag_name("g") && n.has_attribute("mask"))
        .map(|group| {
            let id = group.attribute("mask").unwrap().trim_start_matches("url(#").trim_end_matches(')');
            let mask = xml.descendants().find(|n| n.has_tag_name("mask") && n.attribute("id") == Some(id)).unwrap();
            let first = group.children().find(|n| n.is_element()).unwrap();
            first.has_tag_name("rect")
                && first.attribute("fill") == Some("none")
                && first.attribute("visibility") == Some("hidden")
                && ["x", "y", "width", "height"].iter().all(|a| first.attribute(*a).is_some() && first.attribute(*a) == mask.attribute(*a))
        })
        .collect();
    assert!(!spans.is_empty(), "no masked group in {svg}");
    spans
}

/// The number of paths `svg` imports as.
fn imported_paths(svg: &str) -> usize {
    let (back, warnings) = vectorcraft_svg::import_with_report(svg).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let mut paths = 0;
    back.walk(|n| paths += usize::from(n.path_data().is_some()));
    paths
}

#[test]
fn a_masked_symbol_spans_the_output_of_its_deepest_written_child() {
    let mut d = Document::new(100.0, 60.0);
    let mut art = rect(&mut d, Rect::new(10.0, 10.0, 30.0, 30.0), [255, 0, 0]);
    art.appearance.effects.push(drop_shadow());
    // The top instance plus eight nested ones reaches the SVG writer's depth limit.
    for depth in 0..9 {
        let symbol = format!("Nested {depth}");
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: symbol.clone(), art: art.into() });
        art = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol, xf: craft_geom::Affine::IDENTITY });
    }
    let mut group = Node::group(d.alloc_id(), vec![art.into()]);
    let mask = rect(&mut d, Rect::new(0.0, 0.0, 80.0, 50.0), [255; 3]);
    group.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, false)));
    add(&mut d, group);

    let svg = export(&d, &ExportOptions::default());
    assert!(svg.contains("<feGaussianBlur "), "the deepest effect is written");
    assert!(spanning_rects(&svg).0, "the mask spans that effect's bounds");
}

#[test]
fn a_masked_group_spans_effects_of_differently_painted_nested_symbols() {
    let mut d = Document::new(100.0, 60.0);
    let mut square = rect(&mut d, Rect::new(10.0, 10.0, 30.0, 30.0), [255, 0, 0]);
    square.appearance.items[0].effects_mut().push(drop_shadow());
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Square".into(), art: square.into() });
    let nested = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf: craft_geom::Affine::IDENTITY });
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Holder".into(), art: nested.into() });
    let copies = [Paint::solid(Color::lab(40.0, 20.0, 0.0)), Paint::None].map(|paint| {
        let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Holder".into(), xf: craft_geom::Affine::IDENTITY });
        n.extras_mut().repeater_color = Some(Box::new(paint));
        std::sync::Arc::new(n)
    });
    let mut group = Node::group(d.alloc_id(), copies.into());
    let mask = rect(&mut d, Rect::new(0.0, 0.0, 80.0, 50.0), [255; 3]);
    group.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, false)));
    add(&mut d, group);

    let svg = export(&d, &ExportOptions::default());
    assert!(svg.contains("<feGaussianBlur "), "the Lab-painted copy draws its effect");
    assert!(spanning_rects(&svg).0, "the mask spans that effect's bounds: {svg}");
}

/// A masked group whose content holds a raster effect (a drop shadow, blur, glow or feather, which
/// paint past the shapes) starts with a hidden, unpainted rectangle over the mask's region, so that
/// a reader that draws a masked group only inside the box of its shapes still draws it. Art without
/// one gets none, brushed strokes (written as shapes) included. Import leaves the rectangle out.
#[test]
fn a_masked_group_spans_its_region_when_its_art_paints_past_its_shapes() {
    // How the red square sits under the mask.
    #[derive(Debug, Clone, Copy)]
    enum Case {
        Alone,
        InGroup,
        InNestedGroup,
        FillEffect,
        HiddenFill,
        UnpaintedStroke,
        HiddenInGroup,
        Brushed,
        InSymbol,
        OverriddenSymbol,
        InBlend,
    }
    use Case::*;
    for (case, shadowed, want) in [
        (InGroup, true, true),
        (InGroup, false, false),
        (Alone, true, true),
        (Alone, false, false),
        (InNestedGroup, true, true),
        (FillEffect, true, true),
        (FillEffect, false, false),
        // A fill or stroke that isn't written doesn't count.
        (HiddenFill, true, false),
        (UnpaintedStroke, true, false),
        (HiddenInGroup, true, false),
        (Brushed, false, false),
        (Brushed, true, true),
        (InSymbol, true, true),
        (InSymbol, false, false),
        // An unpainted fill in a dynamic symbol's art that the instance paints counts.
        (OverriddenSymbol, true, true),
        (OverriddenSymbol, false, false),
        (InBlend, true, true),
        (InBlend, false, false),
    ] {
        let mut d = Document::new(100.0, 60.0);
        let mut red = rect(&mut d, Rect::new(10.0, 10.0, 30.0, 30.0), [255, 0, 0]);
        if matches!(case, Brushed) {
            let mut stroke = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::rgb8(0, 0, 200)), 8.0);
            stroke.brush = Some("Bristle Round".into());
            red.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(stroke));
        }
        if matches!(case, UnpaintedStroke) {
            red.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(Paint::None, 8.0)));
        }
        if shadowed {
            match case {
                FillEffect | HiddenFill | OverriddenSymbol => red.appearance.items[0].effects_mut().push(drop_shadow()),
                UnpaintedStroke => red.appearance.items.last_mut().unwrap().effects_mut().push(drop_shadow()),
                _ => red.appearance.effects.push(drop_shadow()),
            }
        }
        if matches!(case, HiddenFill)
            && let vectorcraft_doc::AppearanceItem::Fill(f) = &mut red.appearance.items[0]
        {
            f.visible = false;
        }
        if matches!(case, OverriddenSymbol) {
            red.appearance.set_fill(Paint::None);
        }
        let group = |d: &mut Document, n: Node| Node::group(d.alloc_id(), vec![n.into()]);
        let mut masked = match case {
            Alone | FillEffect => red,
            HiddenFill | UnpaintedStroke => group(&mut d, red),
            InGroup | Brushed => group(&mut d, red),
            InNestedGroup => {
                let inner = group(&mut d, red);
                group(&mut d, inner)
            }
            HiddenInGroup => {
                red.visible = false;
                group(&mut d, red)
            }
            InSymbol => {
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Square".into(), art: std::sync::Arc::new(red) });
                let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf: craft_geom::Affine::IDENTITY });
                group(&mut d, instance)
            }
            OverriddenSymbol => {
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Square".into(), art: std::sync::Arc::new(red) });
                let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf: craft_geom::Affine::IDENTITY });
                let fill = Some(Paint::solid(Color::rgb8(255, 0, 0)));
                instance.extras_mut().symbol_overrides.push(vectorcraft_doc::symbol_overrides::SymbolOverride { fill, ..Default::default() });
                group(&mut d, instance)
            }
            InBlend => {
                let mut blue = rect(&mut d, Rect::new(60.0, 10.0, 80.0, 30.0), [0, 0, 255]);
                blue.appearance.effects = red.appearance.effects.clone();
                let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: vec![red.into(), blue.into()], spec: Default::default() });
                group(&mut d, blend)
            }
        };
        let art = rect(&mut d, Rect::new(10.0, 10.0, 20.0, 30.0), [255, 255, 255]);
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(art, false)));
        add(&mut d, masked);
        let svg = export(&d, &ExportOptions::default());
        assert_eq!(spanning_rects(&svg).0, want, "{case:?}, shadowed {shadowed}:\n{svg}");
        if matches!(case, Alone | InGroup | InNestedGroup | FillEffect) {
            // The red square alone: no rectangle of the region's size comes back.
            assert_eq!(imported_paths(&svg), 1, "{case:?}, shadowed {shadowed}:\n{svg}");
        }
    }
    // Type can't be measured, so its mask's region covers any artwork: a group of type gets the
    // rectangle only when it holds a raster effect, on the type or on a path beside it.
    for (shadowed, path_shadowed) in [(false, false), (true, false), (false, true)] {
        let mut d = Document::new(80.0, 40.0);
        let style = CharStyle { size: 24.0, fill: Paint::solid(Color::BLACK), ..CharStyle::default() };
        let mut t = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(5.0, 30.0), "Wide", style))));
        if shadowed {
            t.appearance.effects.push(drop_shadow());
        }
        let mut red = rect(&mut d, Rect::new(50.0, 5.0, 60.0, 15.0), [255, 0, 0]);
        if path_shadowed {
            red.appearance.effects.push(drop_shadow());
        }
        let mut group = Node::group(d.alloc_id(), vec![t.into(), red.into()]);
        let art = rect(&mut d, Rect::new(0.0, 0.0, 40.0, 40.0), [255, 255, 255]);
        group.extras_mut().mask = Some(Box::new(OpacityMask::new(art, false)));
        add(&mut d, group);
        let svg = export(&d, &ExportOptions::default());
        let want = shadowed || path_shadowed;
        assert_eq!(svg.contains("visibility=\"hidden\""), want, "type {shadowed}, path {path_shadowed}:\n{svg}");
    }
}

/// A masked group holding area type spans its mask's region when the filled type path has a
/// visible stack or fill-row raster effect. Hidden effects do not add a spanning rectangle.
#[test]
fn a_masked_group_spans_its_region_for_type_path_raster_effects() {
    for id in ["stylize.dropShadow", "blur.gaussian"] {
        for row in [false, true] {
            for visible in [false, true] {
                let mut d = Document::new(100.0, 60.0);
                let mut t = TextObject::point(Point::ZERO, "Area", CharStyle::default());
                t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 40.0)) };
                let mut ap = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
                let fx = vectorcraft_doc::Effect { id: id.into(), params: serde_json::json!({"x": 5, "y": 10, "blur": 3, "radius": 3}), visible };
                if row {
                    ap.items[0].effects_mut().push(fx);
                } else {
                    ap.effects.push(fx);
                }
                t.type_path_paint = Some(Box::new(ap));
                let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
                assert!(text.appearance.items.is_empty() && text.appearance.effects.is_empty());
                let mut group = Node::group(d.alloc_id(), vec![text.into()]);
                let art = rect(&mut d, Rect::new(0.0, 0.0, 100.0, 60.0), [255, 255, 255]);
                group.extras_mut().mask = Some(Box::new(OpacityMask::new(art, false)));
                add(&mut d, group);
                let svg = export(&d, &ExportOptions::default());
                assert_eq!(spanning_rects(&svg), (visible, visible), "{id}, row {row}, visible {visible}:\n{svg}");
                assert_eq!(svg.contains("<filter "), visible, "{id}, row {row}, visible {visible}:\n{svg}");
            }
        }
    }
}

/// In a knockout group, each element is drawn inside one mask of the elements above it. When the
/// element inside a mask's group has a drop shadow, that group starts with the same hidden,
/// unpainted rectangle over the region, the other groups don't, and import leaves it out.
#[test]
fn a_knockout_group_spans_its_masks_when_an_element_paints_past_its_shapes() {
    for shadowed in [false, true] {
        let mut d = Document::new(60.0, 60.0);
        let mut below = rect(&mut d, Rect::new(5.0, 5.0, 25.0, 25.0), [200, 0, 0]);
        if shadowed {
            below.appearance.effects.push(drop_shadow());
        }
        let mut middle = rect(&mut d, Rect::new(15.0, 15.0, 35.0, 35.0), [0, 200, 0]);
        middle.opacity = 0.5;
        let mut top = rect(&mut d, Rect::new(20.0, 5.0, 30.0, 40.0), [0, 0, 200]);
        top.opacity = 0.5;
        let mut group = Node::group(d.alloc_id(), vec![below.into(), middle.into(), top.into()]);
        group.knockout = vectorcraft_doc::Knockout::On;
        add(&mut d, group);
        let svg = export(&d, &ExportOptions::default());
        // The bottom and middle elements are masked, in paint order; the top one isn't.
        assert_eq!(masked_group_spans(&svg), [shadowed, false], "shadowed {shadowed}:\n{svg}");
        assert_eq!(imported_paths(&svg), 3, "shadowed {shadowed}:\n{svg}");
    }
}

/// Type is measured by its layout or its path, and a reader sets live type in its own font, so a
/// mask or knockout over type keeps the region that covers any artwork.
#[test]
fn mask_and_filter_regions_over_type_cover_any_artwork() {
    let style = CharStyle { size: 24.0, fill: Paint::solid(Color::BLACK), ..CharStyle::default() };
    let text = |d: &mut Document| Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(5.0, 30.0), "Wide", style.clone()))));
    let masked = {
        let mut d = Document::new(80.0, 40.0);
        let mut t = text(&mut d);
        let art = rect(&mut d, Rect::new(0.0, 0.0, 40.0, 40.0), [255, 255, 255]);
        t.extras_mut().mask = Some(Box::new(OpacityMask::new(art, false)));
        add(&mut d, t);
        d
    };
    let knockout = {
        let mut d = Document::new(80.0, 40.0);
        let below = rect(&mut d, Rect::new(0.0, 0.0, 80.0, 40.0), [200, 0, 0]);
        let mut top = text(&mut d);
        top.opacity = 0.5;
        let mut group = Node::group(d.alloc_id(), vec![below.into(), top.into()]);
        group.knockout = vectorcraft_doc::Knockout::On;
        add(&mut d, group);
        d
    };
    for (what, d) in [("masked type", masked), ("type in a knockout group", knockout)] {
        let svg = export(&d, &ExportOptions::default());
        let found = regions(&svg);
        assert!(!found.is_empty(), "{what}: {svg}");
        for [x, y, w, h] in found {
            assert!(x <= -100000.0 && y <= -100000.0 && w >= 200000.0 && h >= 200000.0, "{what}: {x} {y} {w} {h} in {svg}");
        }
    }
}

/// A live object under a mask is measured as it is written, expanded: the mask's region covers
/// the drop shadows of a blend's steps.
#[test]
fn a_mask_region_covers_a_blend_as_written() {
    let shadow = vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        params: serde_json::json!({"x": 15, "y": 15, "blur": 0, "opacity": 100}),
        visible: true,
    };
    let mut d = Document::new(100.0, 50.0);
    let mut a = rect(&mut d, Rect::new(10.0, 10.0, 20.0, 20.0), [255, 0, 0]);
    let mut b = rect(&mut d, Rect::new(70.0, 10.0, 80.0, 20.0), [0, 0, 255]);
    a.appearance.effects.push(shadow.clone());
    b.appearance.effects.push(shadow);
    let mut blend = Node::new(d.alloc_id(), NodeKind::Blend { children: vec![a.into(), b.into()], spec: Default::default() });
    let art = rect(&mut d, Rect::new(0.0, 0.0, 5.0, 5.0), [255, 255, 255]);
    blend.extras_mut().mask = Some(Box::new(OpacityMask::new(art, false)));
    add(&mut d, blend);
    let svg = export(&d, &ExportOptions::default());
    // The steps' drop shadows are filters with regions of their own; the mask's covers them all:
    // the steps run from 10 to 80 across, and their shadows 15 further.
    let xml = roxmltree::Document::parse_with_options(&svg, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).unwrap();
    let mask = xml.descendants().find(|n| n.has_tag_name("mask")).unwrap();
    let [x, y, w, h] = ["x", "y", "width", "height"].map(|a| mask.attribute(a).and_then(|v| v.parse::<f64>().ok()).unwrap_or(f64::NAN));
    assert!(x <= 0.0 && y <= 0.0 && x + w >= 95.0 && y + h >= 35.0 && w < 200.0 && h < 200.0, "{x} {y} {w} {h} in {svg}");
}

/// The region of a mask over a symbol instance has room for the brush art of a stroke that only the
/// instance paints, also for an instance inside another symbol's art and next to a drop shadow in
/// the art, as when the art has the paint itself.
#[test]
fn a_mask_region_covers_a_brushed_stroke_that_only_the_instance_paints() {
    use vectorcraft_brush::{Brush, BrushKind, Calligraphic};
    use vectorcraft_doc::symbol_overrides::SymbolOverride;
    let region = |in_art: bool, by_instance: bool, nested: bool, shadowed: bool| {
        let mut d = Document::new(300.0, 300.0);
        // The nib paints 50 to each side of the 1 pt line.
        let nib = Calligraphic { size: 100.0, ..Default::default() };
        vectorcraft_brush::store(&mut d, &[Brush { name: "Wide".into(), kind: BrushKind::Calligraphic(nib) }]);
        let black = Paint::solid(Color::rgb8(0, 0, 0));
        let mut appearance = Appearance::basic(Paint::None, if in_art { black.clone() } else { Paint::None }, 1.0);
        appearance.stroke_mut().unwrap().brush = Some("Wide".into());
        if shadowed {
            appearance.effects.push(vectorcraft_doc::Effect {
                id: "stylize.dropShadow".into(),
                params: serde_json::json!({"x": 30, "y": 30, "blur": 0, "opacity": 100}),
                visible: true,
            });
        }
        let line = Node::path(d.alloc_id(), shapes::line(Point::new(100.0, 150.0), Point::new(200.0, 150.0)), appearance);
        let mut symbol = |name: &str, art: Node| {
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: name.into(), art: std::sync::Arc::new(art) });
            Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: craft_geom::Affine::IDENTITY })
        };
        let mut instance = symbol("Line", line);
        if by_instance {
            instance.extras_mut().symbol_overrides.push(SymbolOverride { stroke: Some(black), ..Default::default() });
        }
        if nested {
            instance = symbol("Holder", instance);
        }
        // The mask art lies on the line, so only the instance decides the region.
        let art = rect(&mut d, Rect::new(148.0, 148.0, 152.0, 152.0), [255, 255, 255]);
        instance.extras_mut().mask = Some(Box::new(OpacityMask::new(art, false)));
        add(&mut d, instance);
        let svg = export(&d, &ExportOptions::default());
        let xml = roxmltree::Document::parse_with_options(&svg, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).unwrap();
        let mask = xml.descendants().find(|n| n.has_tag_name("mask")).unwrap();
        ["x", "y", "width", "height"].map(|a| mask.attribute(a).and_then(|v| v.parse::<f64>().ok()).unwrap_or(f64::NAN))
    };
    for (nested, shadowed) in [(false, false), (true, false), (false, true), (true, true)] {
        let what = format!("nested {nested}, shadowed {shadowed}");
        let [x, y, w, h] = region(false, true, nested, shadowed);
        let past = if shadowed { 80.0 } else { 50.0 };
        assert!(x <= 50.0 && y <= 100.0 && x + w >= 200.0 + past && y + h >= 150.0 + past, "{what}: {x} {y} {w} {h}");
        // The room for the brush counts once: the region is about as large as over painted art.
        let painted = region(true, false, nested, shadowed);
        let apart: f64 = [x, y, w, h].iter().zip(&painted).map(|(a, b)| (a - b).abs()).sum();
        assert!(apart < 40.0, "{what}: {x} {y} {w} {h}, painted {painted:?}");
    }
    // A brushed stroke that nothing paints draws no brush art, so it is left no room.
    let [_, y, _, h] = region(false, false, false, false);
    assert!(y > 120.0 && h < 60.0, "{y} {h}");
}

/// A knockout group of `n` red, green and blue squares at 50% opacity that all overlap, over an
/// opaque backdrop. `knockout_shape`: their opacity defines their knockout shape.
fn knockout_squares(n: usize, knockout_shape: bool) -> Document {
    let mut d = Document::new(200.0, 200.0);
    let backdrop = rect(&mut d, Rect::new(0.0, 0.0, 200.0, 200.0), [230, 200, 50]);
    add(&mut d, backdrop);
    let colors = [[255, 0, 0], [0, 200, 0], [0, 0, 255]];
    let squares = (0..n)
        .map(|i| {
            let x = (i % 20) as f64 * 2.0;
            let mut s = rect(&mut d, Rect::new(20.0 + x, 50.0, 120.0 + x, 150.0), colors[i % 3]);
            (s.opacity, s.knockout_shape) = (0.5, knockout_shape);
            std::sync::Arc::new(s)
        })
        .collect();
    let mut group = Node::group(d.alloc_id(), squares);
    group.knockout = vectorcraft_doc::Knockout::On;
    add(&mut d, group);
    d
}

/// The deepest an element of `svg` nests, counting the root element as 1.
fn element_depth(svg: &str) -> usize {
    let xml = roxmltree::Document::parse_with_options(svg, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).unwrap();
    xml.descendants().filter(|n| n.is_element()).map(|n| n.ancestors().filter(|a| a.is_element()).count()).max().unwrap_or(0)
}

/// The elements of a knockout group at one opacity are siblings, each in one mask of the
/// overlapping elements above it, however many there are: 200 translucent elements stay well within
/// the nesting the web build reads (34 levels), and the file reads back with nothing merged.
/// Elements whose opacity defines their knockout shapes take no masks. The file draws as the canvas
/// does.
#[test]
fn a_knockout_group_of_many_translucent_elements_stays_shallow() {
    for knockout_shape in [false, true] {
        let d = knockout_squares(200, knockout_shape);
        let (svg, warnings) = vectorcraft_svg::export_with_report(&d, &ExportOptions::default());
        assert!(warnings.is_empty(), "{warnings:?}");
        // Each mask uses the shapes of the elements above, and each shape is written once.
        let (masks, uses) = if knockout_shape { (0, 0) } else { (199, 200 * 199 / 2) };
        assert_eq!(svg.matches("<mask").count(), masks);
        assert_eq!(svg.matches("<use ").count(), uses);
        let depth = element_depth(&svg);
        assert!(depth < 12, "{depth}");
        let (back, notes) = vectorcraft_svg::import_with_report(&svg).unwrap();
        assert!(!notes.contains(&vectorcraft_doc::depth::merged_note()), "{notes:?}");
        assert!(back.layers[0].children().is_some_and(|c| !c.is_empty()));
        let (file, canvas) = (resvg_render(&svg, 200, 200), render_artboard(&d));
        for (x, y) in [(30, 100), (100, 100), (150, 100), (10, 10)] {
            let (f, c) = (file.over_white(x, y), canvas.over_white(x, y));
            assert!(within(f, c, 3), "knockout shape {knockout_shape}, {x},{y}: file {f:?}, canvas {c:?}");
        }
    }
}

/// When the masks of a knockout group would use more than 65,536 shapes, the group is written as
/// a plain group, with a warning.
#[test]
fn a_knockout_group_too_large_to_mask_is_a_plain_group_with_a_warning() {
    // 400 elements that all overlap: 79,800 shapes in their masks.
    let d = knockout_squares(400, false);
    let (svg, warnings) = vectorcraft_svg::export_with_report(&d, &ExportOptions::default());
    assert!(warnings.iter().any(|w| w.contains("too many overlapping elements")), "{warnings:?}");
    assert!(!svg.contains("<mask"));
    assert!(element_depth(&svg) < 12);
}

/// Elements that don't overlap need no masks of each other.
#[test]
fn knockout_masks_hold_only_the_elements_that_overlap() {
    let mut d = Document::new(200.0, 100.0);
    let squares = (0..3)
        .map(|i| {
            let x = f64::from(i) * 60.0;
            let mut s = rect(&mut d, Rect::new(x, 0.0, x + 40.0, 40.0), [0, 0, 255]);
            s.opacity = 0.5;
            std::sync::Arc::new(s)
        })
        .collect();
    let mut group = Node::group(d.alloc_id(), squares);
    group.knockout = vectorcraft_doc::Knockout::On;
    add(&mut d, group);
    let svg = export(&d, &ExportOptions::default());
    assert!(!svg.contains("<mask"), "{svg}");
}

/// The square around the middle of [`nested_knockout`]'s art that is `half` to each side.
fn middle(half: f64) -> Rect {
    Rect::new(60.0 - half, 60.0 - half, 60.0 + half, 60.0 + half)
}

const LEVEL_COLORS: [[u8; 3]; 3] = [[200, 0, 0], [0, 160, 0], [0, 0, 200]];

/// `levels` knockout groups inside each other. The group of level k holds an opaque square, 10·k
/// to each side of (60, 60) in the color k of [`LEVEL_COLORS`], and over it the group of the level
/// inside as `element` makes it (it is given that group and k). The innermost group's upper element
/// is a square at 50% opacity.
fn nested_knockout(levels: usize, mut element: impl FnMut(&mut Document, Node, usize) -> Node) -> Document {
    let mut d = Document::new(120.0, 120.0);
    let mut upper = rect(&mut d, middle(5.0), [250, 250, 0]);
    upper.opacity = 0.5;
    for level in 1..=levels {
        if level > 1 {
            upper = element(&mut d, upper, level);
        }
        let lower = rect(&mut d, middle(10.0 * level as f64), LEVEL_COLORS[level % 3]);
        upper = Node::group(d.alloc_id(), vec![lower.into(), upper.into()]);
        upper.knockout = vectorcraft_doc::Knockout::On;
    }
    add(&mut d, upper);
    d
}

/// Each id in `svg` is unique, and each link and mask reference finds its element.
fn assert_sound_ids(svg: &str) {
    let xml = roxmltree::Document::parse_with_options(svg, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).unwrap();
    let mut ids = std::collections::HashSet::new();
    for id in xml.descendants().filter_map(|n| n.attribute("id")) {
        assert!(ids.insert(id), "{id} is there twice in {svg}");
    }
    for n in xml.descendants().filter(|n| n.is_element()) {
        let link = n.attribute(("http://www.w3.org/1999/xlink", "href")).and_then(|h| h.strip_prefix('#'));
        let mask = n.attribute("mask").and_then(|m| m.strip_prefix("url(#")).and_then(|m| m.strip_suffix(')'));
        for id in link.into_iter().chain(mask) {
            assert!(ids.contains(id), "nothing has the id {id} in {svg}");
        }
    }
}

/// Knockout groups nested in each other have one mask and one knockout shape per group, however
/// deep they are and whatever each group is inside of: a knockout shape shows the art in it through
/// the masks its element has. Each opacity mask on the way is defined once too.
#[test]
fn nested_knockout_groups_define_each_mask_once() {
    #[derive(Debug, Clone, Copy)]
    enum Case {
        Plain,
        Translucent,
        KnockoutShape,
        Masked,
        MaskedKnockoutShape,
        InMaskArt,
        InClipGroup,
        InSymbol,
        InPinnedSymbol,
    }
    use Case::*;
    for case in [Plain, Translucent, KnockoutShape, Masked, MaskedKnockoutShape, InMaskArt, InClipGroup, InSymbol, InPinnedSymbol] {
        for levels in [1, 2, 3, 6] {
            let element = |d: &mut Document, mut group: Node, level: usize| match case {
                Plain => group,
                Translucent | KnockoutShape => {
                    (group.opacity, group.knockout_shape) = (0.5, matches!(case, KnockoutShape));
                    group
                }
                Masked | MaskedKnockoutShape => {
                    let art = rect(d, middle(80.0), [255; 3]);
                    group.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
                    group.knockout_shape = matches!(case, MaskedKnockoutShape);
                    group
                }
                InMaskArt => {
                    let mut object = rect(d, middle(10.0 * level as f64 - 5.0), [90, 90, 90]);
                    object.extras_mut().mask = Some(Box::new(OpacityMask::new(group, true)));
                    object.knockout_shape = true;
                    object
                }
                InClipGroup => {
                    let mut clip = rect(d, middle(80.0), [0; 3]);
                    if let NodeKind::Path { clipping, .. } = &mut clip.kind {
                        *clipping = true;
                    }
                    Node::new(d.alloc_id(), NodeKind::Group { children: vec![clip.into(), group.into()], clip: true })
                }
                InSymbol | InPinnedSymbol => {
                    let mut children = vec![group.into()];
                    if matches!(case, InPinnedSymbol) {
                        // A pattern fill stays on the page, so each instance is written as its own art.
                        let mut tiled = rect(d, middle(2.0), [0; 3]);
                        tiled.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Dots"));
                        children.push(std::sync::Arc::new(tiled));
                    }
                    let art = Node::group(d.alloc_id(), children);
                    let symbol = format!("Level {level}");
                    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: symbol.clone(), art: art.into() });
                    Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol, xf: craft_geom::Affine::translate((1.0, 0.0)) })
                }
            };
            let mut d = nested_knockout(levels, |d, group, level| {
                let element = element(d, group, level);
                if matches!(case, Translucent | Masked) {
                    return element;
                }
                // The others paint as their knockout shapes: a group at half opacity needs a mask.
                let mut over = Node::group(d.alloc_id(), vec![element.into()]);
                (over.opacity, over.knockout) = (0.5, vectorcraft_doc::Knockout::Off);
                over
            });
            let dot = rect(&mut d, Rect::new(0.0, 0.0, 1.0, 1.0), [0; 3]);
            let mut dots = vectorcraft_doc::PatternDef::new("Dots", vec![dot.into()]);
            dots.tile = Rect::new(0.0, 0.0, 2.0, 2.0);
            d.patterns.push(dots);
            let svg = export(&d, &ExportOptions::default());
            assert_sound_ids(&svg);
            let opacity_masks = if matches!(case, Masked | MaskedKnockoutShape | InMaskArt) { levels - 1 } else { 0 };
            assert_eq!(svg.matches("<mask ").count(), levels + opacity_masks, "{case:?}, {levels} levels:\n{svg}");
            assert_eq!(svg.matches("<g id=\"knockout-art-").count(), levels, "{case:?}, {levels} levels:\n{svg}");
        }
    }
}

/// The masks inside a symbol definition or a pattern tile belong to that definition: a knockout
/// group beside an instance of the symbol, or beside an object with the pattern, keeps one mask
/// and one knockout shape. The knockout shape around them draws the definition again without
/// writing it, so it comes to the masks of the group first.
#[test]
fn masks_in_a_shared_definition_are_not_those_of_the_art_beside_it() {
    fn knockout_group(d: &mut Document, lower: Node, upper: Rect) -> Node {
        let mut top = rect(d, upper, [250, 250, 0]);
        top.opacity = 0.5;
        let mut group = Node::group(d.alloc_id(), vec![lower.into(), top.into()]);
        group.knockout = vectorcraft_doc::Knockout::On;
        group
    }
    for definition in ["<symbol ", "<pattern "] {
        let mut d = Document::new(120.0, 120.0);
        let lower = rect(&mut d, Rect::new(2.0, 2.0, 18.0, 18.0), [200, 0, 0]);
        let shared = knockout_group(&mut d, lower, Rect::new(6.0, 6.0, 14.0, 14.0));
        let first = if definition == "<symbol " {
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Badge".into(), art: shared.into() });
            Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: craft_geom::Affine::translate((30.0, 30.0)) })
        } else {
            // One copy of the art covers the tile.
            let mut tiles = vectorcraft_doc::PatternDef::new("Tiles", vec![shared.into()]);
            tiles.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
            d.patterns.push(tiles);
            let mut tiled = rect(&mut d, middle(30.0), [0; 3]);
            tiled.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Tiles"));
            tiled
        };
        let lower = rect(&mut d, middle(10.0), [0, 160, 0]);
        let beside = knockout_group(&mut d, lower, middle(5.0));
        let mut upper = Node::group(d.alloc_id(), vec![first.into(), beside.into()]);
        (upper.opacity, upper.knockout) = (0.5, vectorcraft_doc::Knockout::Off);
        let square = rect(&mut d, middle(40.0), [0, 0, 200]);
        let mut outer = Node::group(d.alloc_id(), vec![square.into(), upper.into()]);
        outer.knockout = vectorcraft_doc::Knockout::On;
        add(&mut d, outer);
        let svg = export(&d, &ExportOptions::default());
        assert_sound_ids(&svg);
        assert_eq!(svg.matches(definition).count(), 1, "{svg}");
        // One each for the definition's group, the group beside it and the outer group.
        assert_eq!(svg.matches("<mask ").count(), 3, "{definition}:\n{svg}");
        assert_eq!(svg.matches("<g id=\"knockout-art-").count(), 3, "{definition}:\n{svg}");
    }
}

/// A 60×60 page whose top half is an object painted with a pattern, in a knockout group. The tile,
/// repeated from the top and from half way down, holds a plain group: a translucent red square with
/// a translucent blue one over its right half.
fn knockout_over_a_pattern() -> Document {
    let mut d = Document::new(60.0, 60.0);
    let translucent = |d: &mut Document, r: Rect, rgb: [u8; 3]| {
        let mut n = rect(d, r, rgb);
        n.opacity = 0.5;
        std::sync::Arc::new(n)
    };
    let squares =
        vec![translucent(&mut d, Rect::new(10.0, 5.0, 40.0, 25.0), [255, 0, 0]), translucent(&mut d, Rect::new(25.0, 5.0, 55.0, 25.0), [0, 0, 255])];
    let squares = Node::group(d.alloc_id(), squares);
    let tile = Rect::new(0.0, 0.0, 60.0, 30.0);
    d.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Squares", vec![squares.into()]) });
    let tiled = patterned(&mut d, tile);
    let mut group = Node::group(d.alloc_id(), vec![tiled.into()]);
    group.knockout = vectorcraft_doc::Knockout::On;
    add(&mut d, group);
    d
}

fn patterned(d: &mut Document, r: Rect) -> Node {
    let mut n = rect(d, r, [0; 3]);
    n.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Squares"));
    n
}

/// Where the squares of [`knockout_over_a_pattern`]'s tile overlap at `y`, the blue one shows the
/// red one, in the SVG as on the canvas.
#[track_caller]
fn assert_squares_show_through(d: &Document, y: u32) {
    let svg = export(d, &ExportOptions::default());
    let (file, canvas) = (resvg_render(&svg, 60, 60), render_artboard(d));
    assert!(!within(canvas.over_white(32, y), canvas.over_white(48, y), 40), "the canvas shows the red square through the blue one");
    for x in [17, 32, 48] {
        assert!(
            within(file.over_white(x, y), canvas.over_white(x, y), 3),
            "at ({x}, {y}): {:?} vs {:?}\n{svg}",
            file.over_white(x, y),
            canvas.over_white(x, y)
        );
    }
}

/// The art of an envelope or a repeat never knocks itself out: with Knockout Group On, or neutral in
/// a knockout group, translucent squares that overlap in it show through each other in the SVG, as
/// on the canvas.
#[test]
fn an_envelope_or_a_repeat_with_a_knockout_group_shows_its_overlaps() {
    use std::sync::Arc;
    use vectorcraft_doc::live::{EnvelopeKind, grid_points};
    use vectorcraft_doc::{Knockout, RepeatSpec};

    for what in ["envelope", "repeat"] {
        for grouped in [false, true] {
            let mut d = Document::new(60.0, 60.0);
            let squares: Vec<Arc<Node>> = [([5.0, 5.0], [230, 30, 30]), ([15.0, 15.0], [30, 30, 230])]
                .into_iter()
                .map(|([x, y], rgb)| {
                    let mut square = rect(&mut d, Rect::new(x, y, x + 20.0, y + 20.0), rgb);
                    square.opacity = 0.5;
                    Arc::new(square)
                })
                .collect();
            let kind = if what == "repeat" {
                NodeKind::Repeat(RepeatSpec::grid(squares, 40.0, 40.0))
            } else {
                let points = grid_points(Rect::new(5.0, 5.0, 35.0, 35.0), 1, 1);
                NodeKind::Envelope {
                    content: squares,
                    kind: Box::new(EnvelopeKind::Mesh { rows: 1, cols: 1, points, handles: vec![] }),
                    frame: Box::new(craft_geom::Affine::IDENTITY),
                    options: Default::default(),
                    fidelity: 50.0,
                    editing: false,
                }
            };
            let mut n = Node::new(d.alloc_id(), kind);
            if grouped {
                n = Node::group(d.alloc_id(), vec![Arc::new(n)]);
            }
            n.knockout = Knockout::On;
            add(&mut d, n);

            let svg = export(&d, &ExportOptions::default());
            let (file, canvas) = (resvg_render(&svg, 60, 60), render_artboard(&d));
            assert!(!within(canvas.over_white(20, 20), canvas.over_white(30, 30), 40), "{what}, grouped {grouped}: the canvas shows the overlap");
            for at in [10, 20, 30] {
                let (got, want) = (file.over_white(at, at), canvas.over_white(at, at));
                assert!(within(got, want, 3), "{what}, grouped {grouped}, at {at}: {got:?}, want {want:?}\n{svg}");
            }
        }
    }
}

/// The art of a repeat with Knockout Group On is not written as a knockout group, so a blend mode in
/// it gives no warning about one, also in a group that SVG isolates. A group with the setting does.
#[test]
fn a_repeat_with_a_knockout_group_is_not_reported_as_one() {
    let warning = "blend modes inside some knockout groups do not blend with the art below the group";
    let r = Rect::new(0.0, 0.0, 20.0, 20.0);
    for repeat in [false, true] {
        let mut d = Document::new(60.0, 60.0);
        let (yellow, red, mut top) = (rect(&mut d, r, YELLOW), rect(&mut d, r, [200, 0, 0]), rect(&mut d, r, [0, 255, 255]));
        top.blend = BlendMode::Multiply;
        let members = vec![red.into(), top.into()];
        let id = d.alloc_id();
        let mut n =
            if repeat { Node::new(id, NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(members, 40.0, 40.0))) } else { Node::group(id, members) };
        n.knockout = vectorcraft_doc::Knockout::On;
        let mut around = Node::group(d.alloc_id(), vec![n.into()]);
        around.opacity = 0.5;
        add(&mut d, yellow);
        add(&mut d, around);
        let (warnings, svg) = lost_blends(&d);
        assert_eq!(warnings.iter().any(|w| w == warning), !repeat, "repeat {repeat}: {warnings:?}\n{svg}");
    }
}

/// A pattern's tile is a picture of its own: a knockout group around the object that it paints
/// doesn't knock out the art of a plain group in the tile.
#[test]
fn a_knockout_group_leaves_the_groups_in_a_pattern_tile_alone() {
    assert_squares_show_through(&knockout_over_a_pattern(), 15);
}

/// The pattern is written once, for the object in the knockout group, and shared with one outside.
#[test]
fn a_pattern_shared_with_a_knockout_group_draws_whole_outside_it() {
    let mut d = knockout_over_a_pattern();
    let outside = patterned(&mut d, Rect::new(0.0, 30.0, 60.0, 60.0));
    add(&mut d, outside);
    assert_eq!(export(&d, &ExportOptions::default()).matches("<pattern ").count(), 1, "the objects share the pattern");
    assert_squares_show_through(&d, 45);
}

/// A knockout clip group of `members`, clipped by a red square named Clip that is 5 in from the edges
/// of a 40 × 40 page.
fn red_clip_group(d: &mut Document, members: Vec<Node>) -> Node {
    let mut clip = rect(d, Rect::new(5.0, 5.0, 35.0, 35.0), [200, 0, 0]);
    clip.name = Some("Clip".into());
    let children = std::iter::once(clip).chain(members).map(std::sync::Arc::new).collect();
    let mut group = Node::group(d.alloc_id(), children);
    group.set_clips(true);
    group.knockout = vectorcraft_doc::Knockout::On;
    group
}

/// A blue rectangle over the left half of [`red_clip_group`]'s page.
fn blue_member(d: &mut Document, opacity: f32) -> Node {
    let mut member = rect(d, Rect::new(0.0, 0.0, 20.0, 40.0), [0, 0, 200]);
    member.opacity = opacity;
    member
}

/// The fill of a clipping path is the lowest element of the knockout group in the clip: a member that
/// is translucent or blends replaces it, on the canvas, in the file and in the file opened again.
#[test]
fn members_of_a_knockout_clip_group_knock_out_the_fill_of_the_clipping_path() {
    // The color under the member, that of the fill beside it, and the masks in the file.
    for (case, member, fill, masks) in [
        // Half white, half blue.
        ("plain", [128, 128, 228], [200, 0, 0], 1),
        ("isolated", [128, 128, 228], [200, 0, 0], 1),
        ("stroked", [128, 128, 228], [200, 0, 0], 1),
        ("page", [128, 128, 228], [200, 0, 0], 1),
        // Half of the yellow below the clip group, half blue.
        ("nested", [115, 100, 125], [200, 0, 0], 1),
        // The whole group at half opacity.
        ("faded", [191, 191, 241], [228, 128, 128], 1),
        // Multiply with the white page.
        ("blending", [0, 0, 200], [200, 0, 0], 1),
    ] {
        let mut d = Document::new(40.0, 40.0);
        let mut blue = blue_member(&mut d, if case == "blending" { 1.0 } else { 0.5 });
        if case == "blending" {
            blue.blend = BlendMode::Multiply;
        }
        let mut group = red_clip_group(&mut d, vec![blue]);
        match case {
            "isolated" => group.isolate = true,
            "stroked" => {
                let clip = std::sync::Arc::make_mut(&mut group.children_mut().unwrap()[0]);
                clip.appearance = Appearance::basic(Paint::solid(Color::rgb8(200, 0, 0)), Paint::solid(Color::BLACK), 4.0).into();
            }
            "page" => (d.page_knockout, group.knockout) = (true, vectorcraft_doc::Knockout::Neutral),
            "nested" => {
                group.knockout = vectorcraft_doc::Knockout::Neutral;
                let yellow = rect(&mut d, Rect::new(0.0, 0.0, 40.0, 40.0), [230, 200, 50]);
                group = Node::group(d.alloc_id(), vec![yellow.into(), group.into()]);
                group.knockout = vectorcraft_doc::Knockout::On;
            }
            "faded" => group.opacity = 0.5,
            _ => {}
        }
        add(&mut d, group);
        let svg = export(&d, &ExportOptions::default());
        assert_eq!(svg.matches("<mask ").count(), masks, "{case}: {svg}");
        let back = vectorcraft_svg::import(&svg).unwrap();
        for (what, image) in [("canvas", render_artboard(&d)), ("file", resvg_render(&svg, 40, 40)), ("reopened", render_artboard(&back))] {
            for (x, want) in [(13, member), (28, fill)] {
                let got = image.over_white(x, 20);
                assert!(within(got, want, 4), "{case}, {what} at {x}: {got:?}, want {want:?}\n{svg}");
            }
            // The stroke stays over the clipped art.
            if case == "stroked" {
                assert_eq!(image.over_white(5, 20), [0; 3], "{what}: {svg}");
            }
        }
    }
}

/// Opaque members that don't blend cover what they knock out of the fill, so the group is written as
/// one without Knockout Group.
#[test]
fn a_knockout_clip_group_of_opaque_members_keeps_its_fill_without_masks() {
    let file = |knockout: vectorcraft_doc::Knockout| {
        let mut d = Document::new(40.0, 40.0);
        let blue = blue_member(&mut d, 1.0);
        let mut group = red_clip_group(&mut d, vec![blue]);
        (group.knockout, group.isolate) = (knockout, true);
        add(&mut d, group);
        export(&d, &ExportOptions::default())
    };
    let svg = file(vectorcraft_doc::Knockout::On);
    assert!(!svg.contains("<mask"), "{svg}");
    assert_eq!(svg, file(vectorcraft_doc::Knockout::Off));
}

/// A hidden member between the fill of the clipping path and a translucent member is written between
/// them, outside the mask of the fill.
#[test]
fn a_hidden_member_stays_over_the_fill_of_the_clipping_path() {
    let mut d = Document::new(40.0, 40.0);
    let mut hidden = blue_member(&mut d, 1.0);
    (hidden.name, hidden.visible) = (Some("Mid".into()), false);
    let mut top = blue_member(&mut d, 0.5);
    top.name = Some("Top".into());
    let group = red_clip_group(&mut d, vec![hidden, top]);
    add(&mut d, group);
    let svg = export(&d, &ExportOptions { hidden_layers: true, ..Default::default() });
    let xml = roxmltree::Document::parse_with_options(&svg, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).unwrap();
    let mut found: Vec<(usize, &str, usize)> = ["Clip", "Mid", "Top"]
        .into_iter()
        .filter_map(|name| {
            let member = xml.descendants().find(|n| n.attribute("id") == Some(name))?;
            Some((member.range().start, name, member.ancestors().filter(|a| a.has_attribute("mask")).count()))
        })
        .collect();
    found.sort_unstable();
    assert_eq!(found.into_iter().map(|(_, name, masks)| (name, masks)).collect::<Vec<_>>(), [("Clip", 1), ("Mid", 0), ("Top", 0)], "{svg}");
}

/// The fill and the stroke of a clipping path with an opacity mask still share one copy of that mask
/// when the fill is in a knockout mask too.
#[test]
fn a_knocked_out_fill_shares_the_opacity_mask_of_its_clipping_path() {
    let mut d = Document::new(40.0, 40.0);
    let blue = blue_member(&mut d, 0.5);
    let art = rect(&mut d, Rect::new(0.0, 0.0, 40.0, 20.0), [255; 3]);
    let mut group = red_clip_group(&mut d, vec![blue]);
    let clip = std::sync::Arc::make_mut(&mut group.children_mut().unwrap()[0]);
    clip.appearance = Appearance::basic(Paint::solid(Color::rgb8(200, 0, 0)), Paint::solid(Color::BLACK), 4.0).into();
    clip.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
    add(&mut d, group);
    let svg = export(&d, &ExportOptions::default());
    assert_sound_ids(&svg);
    // The opacity mask, and the knockout mask of the fill.
    assert_eq!(svg.matches("<mask ").count(), 2, "{svg}");
    let (file, canvas) = (resvg_render(&svg, 40, 40), render_artboard(&d));
    for (x, y, want) in [(13, 12, [128, 128, 228]), (28, 12, [200, 0, 0]), (13, 28, [128, 128, 228]), (28, 28, [255; 3])] {
        for (what, image) in [("file", &file), ("canvas", &canvas)] {
            let got = image.over_white(x, y);
            assert!(within(got, want, 4), "{what} at {x},{y}: {got:?}, want {want:?}\n{svg}");
        }
    }
}

/// When the masks have no room for the fill of the clipping path, the members still knock each other
/// out, and the export says that the fill shows through them.
#[test]
fn a_fill_that_the_knockout_masks_have_no_room_for_is_written_below_them() {
    // The masks of 362 squares that all overlap hold 65,341 shapes, and that of the fill 362 more.
    let mut d = knockout_squares(362, false);
    let clip = rect(&mut d, Rect::new(0.0, 0.0, 200.0, 200.0), [200, 0, 0]);
    let group = d.layers[0].children().and_then(|c| c.last()).unwrap().id;
    let group = d.node_mut(group).unwrap();
    group.children_mut().unwrap().insert(0, clip.into());
    group.set_clips(true);
    let (svg, warnings) = vectorcraft_svg::export_with_report(&d, &ExportOptions::default());
    assert_eq!(warnings, ["the fill of a clipping path shows through a knockout group with too many overlapping elements to mask"]);
    assert_eq!(svg.matches("<mask ").count(), 361);
}

/// The knockout shape of a nested knockout group covers what the group paints: where the outer
/// squares pass under it, only the group itself shows, at its own opacity, as on the canvas.
#[test]
fn nested_knockout_groups_draw_as_on_the_canvas() {
    for levels in [3, 4] {
        let d = nested_knockout(levels, |_, mut group, _| {
            group.opacity = 0.5;
            group
        });
        let svg = export(&d, &ExportOptions::default());
        let (file, canvas) = (resvg_render(&svg, 120, 120), render_artboard(&d));
        let outer = LEVEL_COLORS[levels % 3];
        let inner = LEVEL_COLORS[(levels - 1) % 3].map(|c| ((u16::from(c) + 255) / 2) as u8);
        let edge = 60 + 10 * levels as u32;
        for (x, want) in [(edge - 5, outer), (edge - 15, inner), (edge + 5, [255; 3])] {
            for (what, image) in [("file", &file), ("canvas", &canvas)] {
                let got = image.over_white(x, 60);
                assert!(within(got, want, 3), "{levels} levels, {what} at {x}: {got:?}, want {want:?}\n{svg}");
            }
        }
    }
}
