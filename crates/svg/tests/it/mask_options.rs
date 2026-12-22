//! Opacity-mask options survive SVG (M3.87): exported masks list the options that differ from the
//! defaults in `data-vectorcraft-mask`, and import restores them and the original mask art (without
//! the backdrop rectangle and inverting filter that draw the options in SVG).

use std::sync::Arc;

use craft_geom::{Affine, Rect, shapes};
use craft_svg::tree::draw::resvg;
use vectorcraft_color::{Color, Gradient, GradientPaint, Paint};
use vectorcraft_doc::{Appearance, Document, Guide, ImageBlob, ImageObject, Knockout, LayerColor, Node, NodeKind, OpacityMask, StrokeAlign, Symbol};
use vectorcraft_svg::{ExportOptions, ObjectIds, Styling, editing, export, export_full, import_with_report};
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

/// The options an SVG image inside the file gives its masks are its own: a mask of the outer file
/// with the same id says nothing about them.
#[test]
fn a_mask_in_an_svg_image_keeps_its_own_options() {
    let inner = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
      <mask id="m" maskUnits="userSpaceOnUse" x="0" y="0" width="100" height="100"><rect width="100" height="100" fill="white"/><rect width="50" height="100" fill="black"/></mask>
      <g mask="url(#m)"><rect width="100" height="100" fill="red"/></g></svg>"#;
    let data = vectorcraft_svg::base64_encode(inner.as_bytes());
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
      <mask id="m" maskUnits="userSpaceOnUse" x="0" y="0" width="100" height="100" data-vectorcraft-mask="noclip"><rect width="100" height="100" fill="white"/></mask>
      <image href="data:image/svg+xml;base64,{data}" width="100" height="100"/></svg>"#
    );
    let (d, _) = import_with_report(&svg).unwrap();
    let [m] = &masks(&d)[..] else { panic!("one mask") };
    assert!(m.clip && !m.invert);
    assert_eq!(m.art.children().map(|c| c.len()), Some(2));
}

/// A translucent rectangle, `inset` in from the edges of (10, 10)–(90, 90).
fn glass(d: &mut Document, inset: f64, rgb: [u8; 3]) -> Node {
    let r = Rect::new(10.0 + inset, 10.0 + inset, 90.0 - inset, 90.0 - inset);
    let look = Appearance::basic(Paint::solid(Color::rgb8(rgb[0], rgb[1], rgb[2])), Paint::None, 0.0);
    let mut n = Node::path(d.alloc_id(), shapes::rectangle(r), look);
    n.opacity = 0.5;
    n
}

fn knockout_group(d: &mut Document, children: Vec<Node>) -> Node {
    let mut g = Node::group(d.alloc_id(), children.into_iter().map(Into::into).collect());
    g.knockout = Knockout::On;
    g
}

/// A page with an opaque yellow backdrop and `art` over it.
fn page(mut d: Document, art: Node) -> Document {
    let mut backdrop = glass(&mut d, -10.0, [230, 200, 50]);
    backdrop.opacity = 1.0;
    let l = d.layers[0].id;
    d.insert(Some(l), 0, backdrop).unwrap();
    d.insert(Some(l), usize::MAX, art).unwrap();
    d
}

/// The groups and objects in `n`: `On[…]` a knockout group, `Off[…]` or `Neutral[…]` another
/// group, `o` anything else, with `m` in front of what has an opacity mask.
fn outline(n: &Node) -> String {
    let m = if n.extras().mask.is_some() { "m" } else { "" };
    match n.children() {
        Some(ch) => format!("{m}{:?}[{}]", n.knockout, ch.iter().map(|c| outline(c)).collect::<Vec<_>>().join(" ")),
        None => format!("{m}o"),
    }
}

/// `d` exported and imported again: the file and the document.
fn round_trip(d: &Document) -> (String, Document) {
    let svg = export(d, &ExportOptions::default());
    let (back, warnings) = import_with_report(&svg).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    (svg, back)
}

fn assert_same_picture(d: &Document, back: &Document, svg: &str) {
    let (want, got) = (render_artboard(d), render_artboard(back));
    for (x, y) in [(5, 5), (12, 50), (17, 50), (22, 50), (27, 50), (32, 50), (50, 50)] {
        let (w, g) = (want.over_white(x, y), got.over_white(x, y));
        assert!(w.iter().zip(g).all(|(w, g)| w.abs_diff(g) <= 3), "({x},{y}): {g:?}, want {w:?}: {svg}");
    }
}

/// A knockout group exported through masks comes back as a knockout group without them, also
/// inside others: the import has as many objects as the document, where a mask converted for each
/// element holds the art above it, and that of the masks in it, again at every level.
#[test]
fn nested_knockout_groups_come_back_without_masks() {
    for levels in [1, 2, 6] {
        let mut d = Document::new(100.0, 100.0);
        let (below, above) = (glass(&mut d, 0.0, [255, 0, 0]), glass(&mut d, 15.0, [0, 0, 255]));
        let mut group = knockout_group(&mut d, vec![below, above]);
        for level in 1..levels {
            let below = glass(&mut d, 0.0, [0, 200, 0]);
            let above = glass(&mut d, 15.0 + f64::from(level), [255, 0, 255]);
            group = knockout_group(&mut d, vec![below, group, above]);
        }
        let d = page(d, group);
        let (svg, back) = round_trip(&d);
        assert!(svg.contains("data-vectorcraft-mask=\"knockout\""), "{svg}");
        assert_eq!(outline(&back.layers[0]), outline(&d.layers[0]));
        assert_eq!(back.node_count(), d.node_count());
        assert_same_picture(&d, &back, &svg);
    }
}

/// A group among the elements of a knockout group is one element: its members, written without
/// masks of each other, don't knock out when it comes back.
#[test]
fn a_group_in_a_knockout_group_comes_back_as_one_element() {
    let mut d = Document::new(100.0, 100.0);
    let below = glass(&mut d, 0.0, [255, 0, 0]);
    let mut members = [glass(&mut d, 5.0, [0, 200, 0]), glass(&mut d, 15.0, [0, 0, 255])];
    members.iter_mut().for_each(|m| m.opacity = 1.0);
    let mut pair = Node::group(d.alloc_id(), members.into_iter().map(Into::into).collect());
    pair.opacity = 0.5;
    let group = knockout_group(&mut d, vec![below, pair]);
    let d = page(d, group);
    let (svg, back) = round_trip(&d);
    assert_eq!(outline(&back.layers[0]), "Neutral[o On[o Off[o o]]]", "{svg}");
    assert_same_picture(&d, &back, &svg);
}

/// A knockout group that is a clip group or a symbol's art comes back as one too.
#[test]
fn knockout_groups_come_back_in_clip_groups_and_symbols() {
    let pair = |d: &mut Document| vec![glass(d, 0.0, [255, 0, 0]), glass(d, 15.0, [0, 0, 255])];

    // The stroke of a clipping path is written over the clipped group, outside it.
    for (stroke, want) in [(Paint::None, "Neutral[o On[o o o]]"), (Paint::solid(Color::rgb8(0, 0, 0)), "Neutral[o Neutral[On[o o o] o]]")] {
        let mut d = Document::new(100.0, 100.0);
        let mut children = pair(&mut d);
        let mut clip = glass(&mut d, 8.0, [0, 0, 0]);
        clip.opacity = 1.0;
        clip.appearance = Appearance::basic(Paint::None, stroke, 2.0).into();
        children.insert(0, clip);
        let mut clipped = knockout_group(&mut d, children);
        clipped.set_clips(true);
        let d = page(d, clipped);
        let (svg, back) = round_trip(&d);
        assert_eq!(outline(&back.layers[0]), want, "{svg}");
        assert_same_picture(&d, &back, &svg);
    }

    let mut d = Document::new(100.0, 100.0);
    let children = pair(&mut d);
    let art = knockout_group(&mut d, children);
    d.symbols.push(Symbol { dynamic: false, name: "Pair".into(), art: art.into() });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Pair".into(), xf: Affine::IDENTITY });
    let d = page(d, instance);
    let (svg, back) = round_trip(&d);
    assert_eq!(outline(&back.layers[0]), "Neutral[o o]", "{svg}");
    assert_eq!(back.symbols.iter().map(|s| outline(&s.art)).collect::<Vec<_>>(), ["On[o o]"], "{svg}");
    assert_same_picture(&d, &back, &svg);
}

/// A knockout layer comes back as one. The objects of a page knockout group come back in one
/// knockout group.
#[test]
fn knockout_layers_and_page_knockout_groups_come_back() {
    for (page_knockout, want) in [(false, "On[o o]"), (true, "Neutral[On[o o]]")] {
        let mut d = Document::new(100.0, 100.0);
        let l = d.layers[0].id;
        for n in [glass(&mut d, 0.0, [255, 0, 0]), glass(&mut d, 15.0, [0, 0, 255])] {
            d.insert(Some(l), usize::MAX, n).unwrap();
        }
        d.page_knockout = page_knockout;
        if !page_knockout {
            Arc::make_mut(&mut d.layers[0]).knockout = Knockout::On;
        }
        let (svg, back) = round_trip(&d);
        assert_eq!(back.layers.iter().map(|l| outline(l)).collect::<Vec<_>>(), [want], "{svg}");
        assert_same_picture(&d, &back, &svg);
    }
}

/// A translucent sublayer is an element of the knockout layer around it; with its own knockout
/// off, its members come back as they are. A guide paints nothing, and comes back in the sublayer
/// that holds it alone.
#[test]
fn guides_in_a_knockout_layer_come_back_in_their_sublayer() {
    let mut d = Document::new(100.0, 100.0);
    let l = d.layers[0].id;
    let mut sublayer = Node::layer(d.alloc_id(), "Glass", LayerColor::Preset(0));
    sublayer.opacity = 0.5;
    sublayer.knockout = Knockout::Off;
    let sublayer = d.insert(Some(l), usize::MAX, sublayer).unwrap();
    let mut below = glass(&mut d, 0.0, [255, 0, 0]);
    below.opacity = 1.0;
    d.insert(Some(sublayer), usize::MAX, below).unwrap();
    let guides = Node::layer(d.alloc_id(), "Guides", LayerColor::Preset(0));
    let guides = d.insert(Some(sublayer), usize::MAX, guides).unwrap();
    let above = glass(&mut d, 15.0, [0, 0, 255]);
    d.insert(Some(l), usize::MAX, above).unwrap();
    d.add_ruler_guide(&Guide { layer: Some(guides), ..Guide::new(true, 20.0) });
    Arc::make_mut(&mut d.layers[0]).knockout = Knockout::On;

    let svg = export(&d, &ExportOptions { preserve_editing: true, ..Default::default() });
    let (back, _) = import_with_report(&svg).unwrap();
    assert_eq!(outline(&back.layers[0]), "On[Off[o Neutral[o]] o]", "{svg}");
    let [guide] = &back.ruler_guides()[..] else { panic!("one guide: {svg}") };
    let holder = guide.layer.and_then(|id| back.node(id)).unwrap();
    assert_eq!(holder.name.as_deref(), Some("Guides"), "{svg}");
    assert_same_picture(&d, &back, &svg);
}

/// Where the elements alone don't say what they knock out, the masks come back as opacity masks:
/// an element whose opacity defines its knockout shape, one with an opacity mask of its own, a
/// generated stroke mask, filled clipping path, inner opacity that can fold into an object, and
/// a file another app changed.
#[test]
fn knockout_masks_stay_where_the_elements_are_not_enough() {
    let on = |d: &Document| {
        let mut on = 0;
        d.walk(|n| on += usize::from(n.knockout == Knockout::On));
        on
    };
    let marked = "data-vectorcraft-mask=\"knockout\"";
    for (what, count) in [
        ("knockout shape", 1),
        ("invisible element", 1),
        ("nearly invisible element", 1),
        ("opacity mask", 2),
        ("filled clipping path", 1),
        ("single translucent member", 1),
        ("too narrow member", 1),
        ("SVG image", 1),
        ("translucent rasterized fill", 1),
        ("outside stroke", 2),
    ] {
        let mut d = Document::new(100.0, 100.0);
        let mut children = vec![glass(&mut d, 0.0, [255, 0, 0]), glass(&mut d, 15.0, [0, 0, 255])];
        match what {
            "knockout shape" => children[1].knockout_shape = true,
            "invisible element" => children[1].opacity = 0.0,
            "nearly invisible element" => children[1].opacity = 0.0001,
            "opacity mask" => {
                let mut art = glass(&mut d, 5.0, [255, 255, 255]);
                art.opacity = 1.0;
                children[0].extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
            }
            "single translucent member" | "too narrow member" => {
                let member = children.pop().unwrap();
                let mut members = vec![member.into()];
                if what == "too narrow member" {
                    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
                    let narrow = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(25.0, 25.0, 25.0001, 75.0)), look);
                    members.push(narrow.into());
                }
                let mut group = Node::group(d.alloc_id(), members);
                group.isolate = true;
                children.push(group);
            }
            "SVG image" => {
                let inner = r#"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="50">
                  <rect width="50" height="50" opacity=".5"/></svg>"#;
                d.images.insert("svg".into(), ImageBlob::new("image/svg+xml", inner.as_bytes().to_vec()));
                let im = ImageObject {
                    key: "svg".into(),
                    width: 50,
                    height: 50,
                    xf: Affine::translate((25.0, 25.0)),
                    link: None,
                    placement: Default::default(),
                    pixels: None,
                };
                children[1] = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
                children[1].opacity = 0.5;
            }
            "translucent rasterized fill" => {
                let gradient = Gradient { dither: true, ..Gradient::default() };
                let fill = children[1].appearance.fill_mut().unwrap();
                fill.paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
                fill.opacity = 0.5;
                children[1].opacity = 1.0;
            }
            "outside stroke" => {
                // Import keeps the lower element's knockout mask and the upper element's stroke mask.
                children[1].appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0).into();
                children[1].appearance.stroke_mut().unwrap().align = StrokeAlign::Outside;
            }
            _ => {
                let mut clip = glass(&mut d, 8.0, [0, 200, 0]);
                clip.opacity = 1.0;
                children.insert(0, clip);
            }
        }
        let clips = children.len() == 3;
        let mut group = knockout_group(&mut d, children);
        group.set_clips(clips);
        let (svg, back) = round_trip(&page(d, group));
        assert!(!svg.contains(marked), "{what}: {svg}");
        assert_eq!((on(&back), masks(&back).len()), (0, count), "{what}: {svg}");
    }

    let mut d = Document::new(100.0, 100.0);
    let children = vec![glass(&mut d, 0.0, [255, 0, 0]), glass(&mut d, 15.0, [0, 0, 255])];
    let group = knockout_group(&mut d, children);
    let (svg, back) = round_trip(&page(d, group));
    assert_eq!((on(&back), masks(&back).len()), (1, 0), "{svg}");
    // Other line endings are no change; one more element is.
    let (back, _) = import_with_report(&svg.replace('\n', "\r\n")).unwrap();
    assert_eq!((on(&back), masks(&back).len()), (1, 0), "{svg}");
    let edited = svg.replace("</svg>", "<rect width=\"9\" height=\"9\"/></svg>");
    assert!(edited != svg && edited.contains(marked), "{svg}");
    let (back, _) = import_with_report(&edited).unwrap();
    assert_eq!((on(&back), masks(&back).len()), (0, 1), "{edited}");
}

#[test]
fn object_knockout_data_attribute_survives_export() {
    let mut d = Document::new(100.0, 100.0);
    let mut n = glass(&mut d, 0.0, [255, 0, 0]);
    n.edit_attrs(|a| a.data.push(("vectorcraft-knockouts".into(), "mine".into())));
    let d = page(d, n);
    let svg = export(&d, &ExportOptions::default());
    assert!(svg.contains(r#"data-vectorcraft-knockouts="mine""#), "{svg}");
}

/// The hash that tells an unchanged file apart covers the ids and the markup as they are written
/// last, and the hash of the editing data covers it in turn.
#[test]
fn knockout_groups_come_back_with_unique_ids_and_editing_data() {
    let mut d = Document::new(100.0, 100.0);
    let children = vec![glass(&mut d, 0.0, [255, 0, 0]), glass(&mut d, 15.0, [0, 0, 255])];
    let group = knockout_group(&mut d, children);
    let d = page(d, group);
    for object_ids in [ObjectIds::Unique, ObjectIds::default()] {
        for styling in [Styling::PresentationAttributes, Styling::InlineStyle, Styling::StyleEntities, Styling::InternalCss] {
            let opts = ExportOptions { object_ids, styling, metadata: true, preserve_editing: true, ..Default::default() };
            let svg = export_full(&d, &opts, Some(b"native")).svg;
            assert!(editing(&svg).is_some_and(|e| e.intact), "{svg}");
            let (back, _) = import_with_report(&svg).unwrap();
            assert_eq!(outline(&back.layers[0]), "Neutral[o On[o o]]", "{svg}");
        }
    }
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
