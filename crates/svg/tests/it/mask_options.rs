//! Opacity-mask options survive SVG (M3.87): exported masks list the options that differ from the
//! defaults in `data-vectorcraft-mask`, and import restores them and the original mask art (without
//! the backdrop rectangle, inverting filter and isolated group that draw the options in SVG).

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use craft_svg::tree::draw::resvg;
use craft_svg::tree::usvg::roxmltree;
use vectorcraft_color::{BlendMode, Color, Gradient, GradientPaint, Paint};
use vectorcraft_doc::{
    Appearance, AppearanceItem, CharStyle, Document, Effect, ForeignAttribute, Guide, ImageBlob, ImageObject, Knockout, LayerColor, Node, NodeId,
    NodeKind, ObjectAttributes, OpacityMask, PatternDef, StrokeAlign, Symbol, TextKind, TextObject,
};
use vectorcraft_svg::{ExportOptions, ObjectIds, Profile, Styling, editing, export, export_full, export_with_report, import_with_report};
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

/// The tiles of a pattern that paints a clipping path have a `<mask>` of their own for the mask of
/// that path: the region of the shared one covers the path's parts, not the art of the tiles.
#[test]
fn a_tile_does_not_use_the_mask_shared_by_the_clipping_path_it_paints() {
    let mut d = Document::new(200.0, 200.0);
    let white = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
    let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), white.clone());
    let mask = OpacityMask::new(art, true);
    let tile = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 190.0, 190.0)), red);
    // The tile lies at the origin, so its art is written in the same space as the clipping path.
    d.patterns.push(PatternDef::new("Masked", vec![tile.with_mask(Some(Box::new(mask.clone()))).into()]));
    let paint = Paint::Pattern { pattern: "Masked".into(), xf: Affine::IDENTITY };
    let painted = Appearance::basic(paint, Paint::solid(Color::BLACK), 10.0);
    let clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), painted).with_mask(Some(Box::new(mask)));
    let content = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), white);
    let mut group = Node::group(d.alloc_id(), vec![clip.into(), content.into()]);
    group.set_clips(true);
    let l = d.layers[0].id;
    d.insert(Some(l), 0, group).unwrap();
    let s = export(&d, &ExportOptions::default());
    let xml = roxmltree::Document::parse_with_options(&s, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).unwrap();
    let (in_tiles, around): (Vec<_>, Vec<_>) =
        xml.descendants().filter(|n| n.has_attribute("mask")).partition(|n| n.ancestors().any(|a| a.has_tag_name("pattern")));
    assert!(!in_tiles.is_empty() && around.len() == 2, "{s}");
    for tile in in_tiles {
        assert!(around.iter().all(|n| n.attribute("mask") != tile.attribute("mask")), "{s}");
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

/// A group among the elements of a knockout group is one element: its members don't knock out when
/// it comes back, unless they did because it took the setting of the group around it.
#[test]
fn a_group_in_a_knockout_group_comes_back_as_one_element() {
    for (knockout, want) in [(Knockout::Off, "Neutral[o On[o Off[o o]]]"), (Knockout::Neutral, "Neutral[o On[o On[o o]]]")] {
        let mut d = Document::new(100.0, 100.0);
        let below = glass(&mut d, 0.0, [255, 0, 0]);
        let mut members = [glass(&mut d, 5.0, [0, 200, 0]), glass(&mut d, 15.0, [0, 0, 255])];
        members.iter_mut().for_each(|m| m.opacity = 1.0);
        let mut pair = Node::group(d.alloc_id(), members.into_iter().map(Into::into).collect());
        pair.opacity = 0.5;
        pair.knockout = knockout;
        let group = knockout_group(&mut d, vec![below, pair]);
        let d = page(d, group);
        let (svg, back) = round_trip(&d);
        assert_eq!(outline(&back.layers[0]), want, "{svg}");
        assert_same_picture(&d, &back, &svg);
    }
}

/// A knockout group whose elements all paint as their knockout shapes is written without masks,
/// and comes back as one, also with a single element. On the page, layers that aren't in masks
/// come back as layers instead, unless one blends and is written in an isolated group.
#[test]
fn a_knockout_group_without_masks_comes_back() {
    for (elements, want) in [(2, "Neutral[o On[o o]]"), (1, "Neutral[o On[o]]")] {
        let mut d = Document::new(100.0, 100.0);
        let mut children = vec![glass(&mut d, 0.0, [255, 0, 0]), glass(&mut d, 15.0, [0, 0, 255])];
        children[1].opacity = 1.0;
        children.truncate(elements);
        let group = knockout_group(&mut d, children);
        let d = page(d, group);
        let (svg, back) = round_trip(&d);
        assert!(!svg.contains("<mask"), "{svg}");
        assert_eq!(outline(&back.layers[0]), want, "{svg}");
        assert_same_picture(&d, &back, &svg);
    }

    for (blend, want) in [(BlendMode::Normal, &["Neutral[o]", "Neutral[o]"][..]), (BlendMode::Multiply, &["Neutral[On[Off[o] Off[o]]]"])] {
        let mut d = Document::new(100.0, 100.0);
        d.page_knockout = true;
        let above = Node::layer(d.alloc_id(), "Above", LayerColor::Preset(1));
        d.insert(None, usize::MAX, above).unwrap();
        for (i, rgb) in [(0, [255, 0, 0]), (1, [0, 200, 200])] {
            let mut n = glass(&mut d, 15.0 * i as f64, rgb);
            n.opacity = 1.0;
            if i == 1 {
                n.blend = blend;
            }
            let l = d.layers[i].id;
            d.insert(Some(l), 0, n).unwrap();
            Arc::make_mut(&mut d.layers[i]).knockout = Knockout::Off;
        }
        let (svg, back) = round_trip(&d);
        assert!(!svg.contains("<mask"), "{svg}");
        assert_eq!(back.layers.iter().map(|l| outline(l)).collect::<Vec<_>>(), want, "{svg}");
        let names = [Some("Layer 1"), Some("Above")];
        assert_eq!(back.layers.iter().map(|l| l.name.as_deref()).collect::<Vec<_>>(), names[..want.len()], "{svg}");
        assert_same_picture(&d, &back, &svg);
    }
}

/// Translucent elements that don't overlap need no masks either: the mark alone tells import that
/// their group is a knockout group.
#[test]
fn a_knockout_group_of_separate_translucent_elements_comes_back() {
    let mut d = Document::new(100.0, 100.0);
    let children = [(10.0, 0.5), (55.0, 0.6)].map(|(x, opacity)| {
        let mut n = glass(&mut d, 0.0, [255, 0, 0]);
        if let NodeKind::Path { path, .. } = &mut n.kind {
            *path = shapes::rectangle(Rect::new(x, 10.0, x + 35.0, 90.0));
        }
        n.opacity = opacity;
        n
    });
    let group = knockout_group(&mut d, children.into());
    let d = page(d, group);
    let (svg, back) = round_trip(&d);
    assert!(!svg.contains("<mask"), "{svg}");
    assert_eq!(outline(&back.layers[0]), "Neutral[o On[o o]]", "{svg}");
    assert_same_picture(&d, &back, &svg);
}

/// Hidden translucent art that the file keeps inside the elements comes back in them, hidden. The
/// elements come back with the setting they had, or took from the group around them.
#[test]
fn a_knockout_group_whose_elements_hold_hidden_art_comes_back() {
    for (knockout, want) in [(Knockout::Off, "Neutral[o On[o Off[o o] Off[o o]]]"), (Knockout::Neutral, "Neutral[o On[o On[o o] On[o o]]]")] {
        let mut d = Document::new(100.0, 100.0);
        let mut children = vec![glass(&mut d, 0.0, [255, 0, 0])];
        for (inset, opacity) in [(10.0, 0.6), (20.0, 0.4)] {
            let mut shown = glass(&mut d, inset, [0, 0, 255]);
            shown.opacity = 1.0;
            let mut hidden = glass(&mut d, inset, [0, 200, 0]);
            hidden.visible = false;
            let mut element = Node::group(d.alloc_id(), vec![shown.into(), hidden.into()]);
            element.opacity = opacity;
            element.knockout = knockout;
            children.push(element);
        }
        let group = knockout_group(&mut d, children);
        let d = page(d, group);
        let svg = export(&d, &ExportOptions { hidden_layers: true, ..Default::default() });
        let (back, _) = import_with_report(&svg).unwrap();
        assert!(svg.contains("<mask"), "{svg}");
        assert_eq!(outline(&back.layers[0]), want, "{svg}");
        let group = back.layers[0].children().and_then(|c| c.last()).unwrap();
        for element in &group.children().unwrap()[1..] {
            assert_eq!(element.children().unwrap().iter().map(|n| n.visible).collect::<Vec<_>>(), [true, false], "{svg}");
        }
        assert_same_picture(&d, &back, &svg);
    }
}

/// A mask around several lower elements at once leaves no group and no opacity mask behind.
/// Hidden members among them come back hidden, in their place.
#[test]
fn elements_that_share_a_mask_come_back_in_one_knockout_group() {
    for hidden in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        let mut children = vec![glass(&mut d, 0.0, [255, 0, 0]), glass(&mut d, 10.0, [0, 200, 0]), glass(&mut d, 20.0, [0, 0, 255])];
        // Partly transparent shapes drawn at two opacities: the top one gets a mask of its own
        // around both of the others.
        for (n, opacity) in children.iter_mut().skip(1).zip([0.6, 0.4]) {
            n.opacity = opacity;
            n.appearance.fill_mut().unwrap().opacity = 0.5;
        }
        if hidden {
            for at in [2, 1] {
                let mut n = glass(&mut d, 5.0, [0, 0, 0]);
                n.visible = false;
                children.insert(at, n);
            }
        }
        let shown: Vec<bool> = children.iter().map(|n| n.visible).collect();
        let group = knockout_group(&mut d, children);
        let d = page(d, group);
        let svg = export(&d, &ExportOptions { hidden_layers: true, ..Default::default() });
        let (back, _) = import_with_report(&svg).unwrap();
        let xml = roxmltree::Document::parse(&svg).unwrap();
        let shared = xml.descendants().filter(|n| n.has_attribute("mask")).any(|n| n.children().filter(|c| c.is_element()).count() > 1);
        assert!(shared, "{svg}");
        let group = back.layers[0].children().and_then(|c| c.last()).unwrap();
        assert_eq!((group.knockout, masks(&back).len()), (Knockout::On, 0), "{svg}");
        assert_eq!(group.children().unwrap().iter().map(|n| n.visible).collect::<Vec<_>>(), shown, "{svg}");
        assert_same_picture(&d, &back, &svg);
    }
}

/// Two elements, the upper one opaque and set to Multiply.
fn blending_pair(d: &mut Document) -> Vec<Node> {
    let mut children = vec![glass(d, 0.0, [255, 0, 0]), glass(d, 15.0, [0, 200, 200])];
    children[1].opacity = 1.0;
    children[1].blend = BlendMode::Multiply;
    children
}

/// An element that blends hides those under it through a mask, or is written in an isolated group
/// when the knockout group is isolated: either is gone when it comes back. The knockout group comes
/// back with its own setting to isolate blending, which says whether the element blends with the art
/// below the group.
#[test]
fn a_blending_element_of_a_knockout_group_comes_back_as_itself() {
    for isolate in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        let children = blending_pair(&mut d);
        let mut group = knockout_group(&mut d, children);
        group.isolate = isolate;
        let d = page(d, group);
        let (svg, back) = round_trip(&d);
        assert_eq!(outline(&back.layers[0]), "Neutral[o On[o o]]", "{svg}");
        let group = back.layers[0].children().and_then(|c| c.last()).unwrap();
        assert_eq!(group.isolate, isolate, "{svg}");
        let above = group.children().and_then(|c| c.last()).unwrap();
        assert_eq!((above.blend, above.isolate), (BlendMode::Multiply, false), "{svg}");
        assert_same_picture(&d, &back, &svg);
    }
}

/// An element that blends under another one that does is in a mask of its own, whose group has its
/// blend mode in the file: the element has it again when it comes back.
#[test]
fn a_blending_element_under_another_comes_back_with_its_blend_mode() {
    let mut d = Document::new(100.0, 100.0);
    let mut children = blending_pair(&mut d);
    let mut top = glass(&mut d, 30.0, [200, 0, 200]);
    (top.opacity, top.blend) = (1.0, BlendMode::Multiply);
    children.push(top);
    let group = knockout_group(&mut d, children);
    let d = page(d, group);
    let (svg, back) = round_trip(&d);
    assert_eq!(outline(&back.layers[0]), "Neutral[o On[o o o]]", "{svg}");
    let group = back.layers[0].children().and_then(|c| c.last()).unwrap();
    let blends: Vec<BlendMode> = group.children().unwrap().iter().map(|n| n.blend).collect();
    assert_eq!(blends, [BlendMode::Normal, BlendMode::Multiply, BlendMode::Multiply], "{svg}");
    assert_same_picture(&d, &back, &svg);
}

/// Members of a group in a knockout group that blend with each other still do when the file is opened:
/// they don't become elements that knock each other out. Only an isolated knockout group is isolated
/// in the file.
#[test]
fn members_that_blend_in_an_element_still_blend_when_it_comes_back() {
    for isolate in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        let below = glass(&mut d, 0.0, [0, 200, 0]);
        let mut members = blending_pair(&mut d);
        members[0].opacity = 1.0;
        let mut pair = Node::group(d.alloc_id(), members.into_iter().map(Into::into).collect());
        pair.knockout = Knockout::Off;
        let mut group = knockout_group(&mut d, vec![below, pair]);
        group.isolate = isolate;
        let d = page(d, group);
        let (svg, back) = round_trip(&d);
        assert_eq!(svg.contains("isolation"), isolate, "{svg}");
        assert_eq!(outline(&back.layers[0]), "Neutral[o On[o Off[o o]]]", "{svg}");
        assert_same_picture(&d, &back, &svg);
    }
}

/// A group with a blend mode around one member with another keeps both when its mask is gone.
#[test]
fn a_blending_group_of_one_blending_member_keeps_both_blend_modes() {
    let mut d = Document::new(100.0, 100.0);
    let mut children = blending_pair(&mut d);
    let mut member = glass(&mut d, 5.0, [0, 0, 200]);
    (member.opacity, member.blend) = (1.0, BlendMode::Screen);
    let mut middle = Node::group(d.alloc_id(), vec![member.into()]);
    (middle.blend, middle.knockout) = (BlendMode::Multiply, Knockout::Off);
    children.insert(1, middle);
    let group = knockout_group(&mut d, children);
    let d = page(d, group);
    let (svg, back) = round_trip(&d);
    assert_eq!(outline(&back.layers[0]), "Neutral[o On[o Off[o] o]]", "{svg}");
    let group = back.layers[0].children().and_then(|c| c.last()).unwrap();
    let middle = &group.children().unwrap()[1];
    assert_eq!((middle.blend, middle.children().unwrap()[0].blend), (BlendMode::Multiply, BlendMode::Screen), "{svg}");
    assert_same_picture(&d, &back, &svg);
}

/// SVG isolates a translucent knockout group, and a translucent group around it, for their opacity
/// too. The lowest element, which is in no group of its own, blends with what is below the groups:
/// each comes back with the setting it had.
#[test]
fn a_translucent_knockout_group_keeps_its_isolation_setting() {
    for (inner, outer) in [(false, false), (true, false), (false, true)] {
        let mut d = Document::new(100.0, 100.0);
        let mut children = blending_pair(&mut d);
        children[0].blend = BlendMode::Multiply;
        let mut group = knockout_group(&mut d, children);
        (group.opacity, group.isolate) = (0.8, inner);
        let beside = glass(&mut d, 30.0, [0, 200, 0]);
        let mut around = Node::group(d.alloc_id(), vec![group.into(), beside.into()]);
        (around.opacity, around.isolate) = (0.9, outer);
        let d = page(d, around);
        let (svg, back) = round_trip(&d);
        assert_eq!(outline(&back.layers[0]), "Neutral[o Neutral[On[o o] o]]", "{svg}");
        let around = back.layers[0].children().and_then(|c| c.last()).unwrap();
        let group = around.children().and_then(|c| c.first()).unwrap();
        assert_eq!((group.isolate, around.isolate), (inner, outer), "{svg}");
        assert_same_picture(&d, &back, &svg);
    }
}

/// The mask and the effects of a knockout group are written on groups around it, which SVG isolates
/// too: nothing comes back isolated unless the group was.
#[test]
fn a_masked_or_shadowed_knockout_group_keeps_its_isolation_setting() {
    fn settings(n: &Node, out: &mut Vec<(Knockout, bool)>) {
        let Some(children) = n.children() else { return };
        out.push((n.knockout, n.isolate));
        children.iter().for_each(|c| settings(c, out));
    }
    for (masked, isolate) in [(true, false), (true, true), (false, false), (false, true)] {
        let mut d = Document::new(100.0, 100.0);
        let mut children = blending_pair(&mut d);
        children[0].blend = BlendMode::Multiply;
        let mut group = knockout_group(&mut d, children);
        group.isolate = isolate;
        if masked {
            let art = glass(&mut d, 5.0, [255, 255, 255]);
            group.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
        } else {
            group.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: Default::default(), visible: true });
        }
        let svg = export(&page(d, group), &ExportOptions::default());
        let (back, _) = import_with_report(&svg).unwrap();
        let mut found = vec![];
        settings(back.layers[0].children().and_then(|c| c.last()).unwrap(), &mut found);
        assert!(found.contains(&(Knockout::On, isolate)), "masked {masked}: {found:?} {svg}");
        assert!(isolate || found.iter().all(|(_, isolate)| !isolate), "masked {masked}: {found:?} {svg}");
    }
}

/// What an opaque Multiply element in cyan shows over the yellow backdrop of [`page`].
const CYAN_OVER_BACKDROP: [u8; 3] = [0, 157, 39];

/// A knockout group whose upper element blends and has an outside stroke, which keeps import from making
/// the knockout group again from its marks.
fn unmarked_blending_group(d: &mut Document) -> Node {
    let mut children = blending_pair(d);
    let look = Appearance::basic(Paint::solid(Color::rgb8(0, 200, 200)), Paint::solid(Color::BLACK), 4.0);
    children[1].appearance = look.into();
    children[1].appearance.stroke_mut().unwrap().align = StrokeAlign::Outside;
    knockout_group(d, children)
}

/// Makes `group` a clipping group, with a clipping path as large as the page that has `fill`.
fn clip_to_page(d: &mut Document, group: &mut Node, fill: Paint) {
    let area = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
    let clip = Node::path(d.alloc_id(), area, Appearance::basic(fill, Paint::None, 0.0));
    group.children_mut().unwrap().insert(0, clip.into());
    group.set_clips(true);
}

/// `group` as the kind of object that `what` names.
fn held_as(d: &mut Document, mut group: Node, what: &str) -> Node {
    match what {
        "group" => {}
        "clipping group" => clip_to_page(d, &mut group, Paint::None),
        "clipping group with a fill" => clip_to_page(d, &mut group, Paint::solid(Color::rgb8(0, 0, 200))),
        "group around it" => group = Node::group(d.alloc_id(), vec![group.into()]),
        "clipping group around it" => {
            group = Node::group(d.alloc_id(), vec![group.into()]);
            clip_to_page(d, &mut group, Paint::None);
        }
        "symbol" | "enlarged symbol" => {
            let scale = if what == "symbol" { 1.0 } else { 2.0 };
            group.transform(Affine::scale(1.0 / scale), false);
            d.symbols.push(Symbol { dynamic: false, name: "Pair".into(), art: group.into() });
            group = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Pair".into(), xf: Affine::scale(scale) });
        }
        _ => panic!("{what}"),
    }
    group
}

fn mask_with_white(d: &mut Document, n: &mut Node) {
    let mut art = glass(d, 0.0, [255; 3]);
    art.opacity = 1.0;
    n.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
}

/// Checks the color in the middle of the page.
fn assert_middle(d: &Document, want: [u8; 3], what: &str) {
    let got = render_artboard(d).over_white(50, 50);
    let near = got.iter().zip(want).filter(|(got, want)| got.abs_diff(*want) <= 3).count();
    assert_eq!(near, 3, "{what}: {got:?}, want {want:?}");
}

/// The elements of a knockout group blend with the group's shadow, also in a group set to isolate
/// blending, and those of a masked or clipping one with the art below the group. They still do when the
/// file is opened again and import can't make the knockout group again from its marks.
#[test]
fn a_knockout_group_that_stays_in_masks_blends_with_its_shadow_as_on_the_canvas() {
    let alone = [0, 200, 200];
    for (effect, what, isolate, overlap) in [
        ("shadow", "group", false, [0; 3]),
        ("shadow", "group", true, [0; 3]),
        ("shadow", "group around it", false, [0; 3]),
        ("shadow", "clipping group around it", false, [0; 3]),
        ("shadow", "clipping group", false, [0; 3]),
        ("shadow", "clipping group", true, [0; 3]),
        ("shadow", "clipping group with a fill", false, [0; 3]),
        ("shadow", "symbol", false, [0; 3]),
        ("shadow", "enlarged symbol", false, [0; 3]),
        ("mask", "group", false, CYAN_OVER_BACKDROP),
        ("mask", "group", true, alone),
        ("mask", "clipping group", false, CYAN_OVER_BACKDROP),
        ("mask", "clipping group", true, alone),
        ("none", "clipping group", false, CYAN_OVER_BACKDROP),
        ("none", "clipping group", true, alone),
        ("none", "clipping group with a fill", false, CYAN_OVER_BACKDROP),
    ] {
        let mut d = Document::new(100.0, 100.0);
        let mut group = unmarked_blending_group(&mut d);
        group.isolate = isolate;
        let mut group = held_as(&mut d, group, what);
        match effect {
            "shadow" => {
                let params = serde_json::json!({"x": 15, "y": 15, "blur": 0, "opacity": 100});
                group.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params, visible: true });
            }
            "mask" => mask_with_white(&mut d, &mut group),
            _ => {}
        }
        let d = page(d, group);
        assert_middle(&d, overlap, &format!("{effect}, {what}, isolate {isolate}"));
        let svg = export(&d, &ExportOptions::default());
        let (back, _) = import_with_report(&svg).unwrap();
        assert_same_picture(&d, &back, &svg);
    }
}

/// A pixel effect, which SVG leaves out, changes nothing about how the elements of a masked knockout group
/// blend when the file is opened again.
#[test]
fn a_masked_knockout_group_without_its_pixel_effect_blends_with_the_art_below() {
    let reopened = |crystallized: bool| {
        let mut d = Document::new(100.0, 100.0);
        let mut group = unmarked_blending_group(&mut d);
        mask_with_white(&mut d, &mut group);
        if crystallized {
            let params = serde_json::json!({"cellSize": 10});
            group.appearance.effects.push(Effect { id: "pixelate.crystallize".into(), params, visible: true });
        }
        let svg = export(&page(d, group), &ExportOptions::default());
        (import_with_report(&svg).unwrap().0, svg)
    };
    let ((plain, _), (left_out, svg)) = (reopened(false), reopened(true));
    assert_middle(&plain, CYAN_OVER_BACKDROP, "without the effect");
    assert_same_picture(&plain, &left_out, &svg);
}

/// A path that paints nothing keeps its blend mode in the file, where import looks for blend modes: a
/// translucent or masked group with one comes back with its own setting to isolate blending, and a
/// knockout group with one is isolated in the file only when it has that setting.
#[test]
fn a_group_with_an_unpainted_blending_path_keeps_its_isolation_setting() {
    fn isolates(n: &Node) -> bool {
        n.isolate || n.children().into_iter().flatten().any(|c| isolates(c))
    }
    for case in ["masked", "translucent", "knockout"] {
        for isolate in [false, true] {
            let mut d = Document::new(100.0, 100.0);
            let mut unpainted = glass(&mut d, 20.0, [0; 3]);
            (unpainted.opacity, unpainted.blend) = (1.0, BlendMode::Multiply);
            // A stroke of zero width.
            unpainted.appearance = Appearance::basic(Paint::None, Paint::solid(Color::rgb8(0, 0, 0)), 0.0).into();
            let (mut below, mut above) = (glass(&mut d, 0.0, [200, 0, 0]), glass(&mut d, 10.0, [0, 0, 200]));
            (below.opacity, above.opacity) = (1.0, 1.0);
            let mut group = Node::group(d.alloc_id(), vec![unpainted.into(), below.into(), above.into()]);
            group.isolate = isolate;
            match case {
                "masked" => {
                    let art = glass(&mut d, 5.0, [255, 255, 255]);
                    group.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
                }
                "translucent" => group.opacity = 0.5,
                _ => group.knockout = Knockout::On,
            }
            let (svg, warnings) = export_with_report(&page(d, group), &ExportOptions::default());
            assert!(svg.contains("mix-blend-mode:multiply"), "{case}, isolate {isolate}: {svg}");
            assert_eq!(svg.contains("isolation:isolate"), isolate, "{case}, isolate {isolate}: {svg}");
            assert!(!warnings.iter().any(|w| w.contains("do not blend")), "{case}, isolate {isolate}: {warnings:?}");
            let (back, _) = import_with_report(&svg).unwrap();
            let group = back.layers[0].children().and_then(|c| c.last()).unwrap();
            assert_eq!(isolates(group), isolate, "{case}, isolate {isolate}: {svg}");
        }
    }
}

/// The same for a clip group whose clipping path has a stroke, which is written in two groups, and
/// for the art of a symbol.
#[test]
fn blending_elements_come_back_in_clip_groups_and_symbols() {
    for isolate in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        let mut children = blending_pair(&mut d);
        let mut clip = glass(&mut d, 8.0, [0, 0, 0]);
        clip.opacity = 1.0;
        clip.appearance = Appearance::basic(Paint::None, Paint::solid(Color::rgb8(0, 0, 0)), 2.0).into();
        children.insert(0, clip);
        let mut clipped = knockout_group(&mut d, children);
        clipped.set_clips(true);
        clipped.isolate = isolate;
        let d = page(d, clipped);
        let (svg, back) = round_trip(&d);
        assert_eq!(outline(&back.layers[0]), "Neutral[o Neutral[On[o o o] o]]", "{svg}");
        let wrapper = back.layers[0].children().and_then(|c| c.last()).unwrap();
        assert_eq!(wrapper.isolate, isolate, "{svg}");
        assert_eq!(wrapper.children().unwrap()[0].isolate, isolate, "{svg}");
        assert_same_picture(&d, &back, &svg);

        let mut d = Document::new(100.0, 100.0);
        let children = blending_pair(&mut d);
        let mut art = knockout_group(&mut d, children);
        art.isolate = isolate;
        d.symbols.push(Symbol { dynamic: false, name: "Pair".into(), art: art.into() });
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Pair".into(), xf: Affine::IDENTITY });
        let d = page(d, instance);
        let (svg, back) = round_trip(&d);
        let [symbol] = &back.symbols[..] else { panic!("one symbol: {svg}") };
        assert_eq!((outline(&symbol.art).as_str(), symbol.art.isolate), ("On[o o]", isolate), "{svg}");
        assert_same_picture(&d, &back, &svg);
    }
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

    // With an opaque element on top, the file has no masks. A plain group in the symbol keeps its
    // knockout group too.
    for (opacity, nested, want) in [(0.5, false, "On[o o]"), (1.0, false, "On[o o]"), (0.5, true, "Neutral[o On[o o]]")] {
        let mut d = Document::new(100.0, 100.0);
        let mut children = pair(&mut d);
        children[1].opacity = opacity;
        let mut art = knockout_group(&mut d, children);
        if nested {
            let below = glass(&mut d, 5.0, [0, 200, 0]);
            art = Node::group(d.alloc_id(), vec![below.into(), art.into()]);
        }
        d.symbols.push(Symbol { dynamic: false, name: "Pair".into(), art: art.into() });
        let mut group = Node::group(d.alloc_id(), vec![]);
        for x in [0.0, 5.0] {
            let xf = Affine::translate((x, 0.0));
            let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Pair".into(), xf });
            group.children_mut().unwrap().push(instance.into());
        }
        let d = page(d, group);
        let (svg, back) = round_trip(&d);
        assert_eq!(svg.contains("<mask"), opacity < 1.0, "{svg}");
        assert_eq!(outline(&back.layers[0]), "Neutral[o Neutral[o o]]", "{svg}");
        assert_eq!(back.symbols.iter().map(|s| outline(&s.art)).collect::<Vec<_>>(), [want], "{svg}");
        assert_same_picture(&d, &back, &svg);
    }
}

/// The data, classes, events, SVG id and attributes of other applications of the neutral groups in
/// `n`, in order.
fn neutral_attributes(n: &Node) -> Vec<ObjectAttributes> {
    let mut out = vec![];
    n.walk(&mut |c| {
        if c.children().is_some() && c.knockout == Knockout::Neutral {
            let attrs = c.extras().attrs.as_deref().cloned().unwrap_or_default();
            let ObjectAttributes { data, classes, events, svg_id, foreign, .. } = attrs;
            out.push(ObjectAttributes { data, classes, events, svg_id, foreign, ..Default::default() });
        }
    });
    out
}

/// A neutral group in a knockout group whose members are elements of that group keeps its data,
/// class, event, SVG id and attribute of another application: it is written around its members, with
/// and without masks, and comes back neutral.
#[test]
fn a_neutral_group_in_a_knockout_group_keeps_its_attributes() {
    let pair = |key: &str, value: &str| (key.to_string(), value.to_string());
    let pen = ForeignAttribute { ns: "urn:plotter".into(), prefix: "p".into(), name: "pen".into(), value: "2".into() };
    let cases = [
        ObjectAttributes { data: vec![pair("kind", "pair")], ..Default::default() },
        ObjectAttributes { classes: vec!["shiny".into()], ..Default::default() },
        ObjectAttributes { events: vec![pair("onclick", "pick()")], ..Default::default() },
        ObjectAttributes { svg_id: Some("both".into()), ..Default::default() },
        ObjectAttributes { foreign: vec![pen], ..Default::default() },
    ];
    for attrs in cases {
        for (opacity, hidden) in [(0.5, false), (1.0, false), (0.5, true)] {
            let mut d = Document::new(100.0, 100.0);
            let (below, last) = (glass(&mut d, 0.0, [255, 0, 0]), glass(&mut d, 25.0, [90, 0, 90]));
            let mut members = vec![glass(&mut d, 8.0, [0, 200, 0]), glass(&mut d, 15.0, [0, 0, 255])];
            members.iter_mut().for_each(|n| n.opacity = opacity);
            if hidden {
                let mut n = glass(&mut d, 5.0, [0, 0, 0]);
                n.visible = false;
                members.insert(1, n);
            }
            let mut inner = Node::group(d.alloc_id(), members.into_iter().map(Into::into).collect());
            inner.edit_attrs(|a| *a = attrs.clone());
            let mut children = vec![below, inner];
            if opacity < 1.0 {
                children.push(last);
            }
            let group = knockout_group(&mut d, children);
            let d = page(d, group);
            let svg = export(&d, &ExportOptions { hidden_layers: true, ..Default::default() });
            let (back, _) = import_with_report(&svg).unwrap();
            let want = match (opacity < 1.0, hidden) {
                (false, _) => "Neutral[o On[o Neutral[o o]]]",
                (true, false) => "Neutral[o On[o Neutral[o o] o]]",
                (true, true) => "Neutral[o On[o Neutral[o o o] o]]",
            };
            assert_eq!(outline(&back.layers[0]), want, "{svg}");
            assert_eq!(svg.contains("<mask"), opacity < 1.0, "{svg}");
            let group = back.layers[0].children().and_then(|c| c.last()).unwrap();
            assert_eq!(neutral_attributes(group), std::slice::from_ref(&attrs), "{svg}");
            assert_same_picture(&d, &back, &svg);
        }
    }
}

/// Neutral groups with attributes nest as they did, and come back in the art of a symbol.
#[test]
fn nested_neutral_groups_come_back_in_a_knockout_group_and_a_symbol() {
    for in_symbol in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        let [first, second, third] = [(0.0, [255, 0, 0]), (10.0, [0, 200, 0]), (20.0, [0, 0, 255])].map(|(inset, rgb)| glass(&mut d, inset, rgb));
        let mut inner = Node::group(d.alloc_id(), vec![second.into(), third.into()]);
        inner.edit_attrs(|a| a.data = vec![("level".into(), "2".into())]);
        let mut outer = Node::group(d.alloc_id(), vec![first.into(), inner.into()]);
        outer.edit_attrs(|a| a.data = vec![("level".into(), "1".into())]);
        let group = knockout_group(&mut d, vec![outer]);
        let art = if in_symbol {
            d.symbols.push(Symbol { dynamic: false, name: "Levels".into(), art: group.into() });
            Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Levels".into(), xf: Affine::IDENTITY })
        } else {
            group
        };
        let d = page(d, art);
        let (svg, back) = round_trip(&d);
        let group = if in_symbol { back.symbols[0].art.as_ref() } else { back.layers[0].children().and_then(|c| c.last()).unwrap() };
        assert_eq!(outline(group), "On[Neutral[o Neutral[o o]]]", "in a symbol {in_symbol}: {svg}");
        assert_eq!((svg.matches("data-level=\"1\"").count(), svg.matches("data-level=\"2\"").count()), (1, 1), "{svg}");
        if !in_symbol {
            let levels: Vec<_> = neutral_attributes(group).into_iter().flat_map(|a| a.data).map(|(_, value)| value).collect();
            assert_eq!(levels, ["1", "2"], "{svg}");
        }
        assert_same_picture(&d, &back, &svg);
    }
}

/// With a mask around lower elements together, a neutral group around all of those is written once
/// around the mask, and one that is only partly under it once in it and once above it. A group that
/// is inside one mask goes around a second one inside that mask.
#[test]
fn a_neutral_group_goes_around_or_partly_into_a_shared_mask() {
    // The opacities of the partly transparent shapes above the lowest object. Neighbors with one
    // opacity share the mask around all the objects below them.
    let cases: [(&[f32], std::ops::Range<usize>, &str); _] = [
        (&[0.6, 0.4], 0..2, "Neutral[o On[Neutral[o o] o]]"),
        (&[0.6, 0.4], 1..3, "Neutral[o On[o Neutral[o] Neutral[o]]]"),
        (&[0.6, 0.4, 0.4, 0.8], 0..3, "Neutral[o On[Neutral[o o o] o o]]"),
    ];
    for (opacities, grouped, want) in cases {
        let mut d = Document::new(100.0, 100.0);
        let mut children = vec![glass(&mut d, 0.0, [255, 0, 0])];
        for (inset, &opacity) in [8.0, 16.0, 24.0, 32.0].into_iter().zip(opacities) {
            let mut n = glass(&mut d, inset, [0, 200, if inset > 10.0 { 255 } else { 0 }]);
            n.opacity = opacity;
            n.appearance.fill_mut().unwrap().opacity = 0.5;
            children.push(n);
        }
        let at = grouped.start;
        let members = children.drain(grouped).map(Into::into).collect();
        let mut inner = Node::group(d.alloc_id(), members);
        inner.edit_attrs(|a| a.data = vec![("kind".into(), "pair".into())]);
        children.insert(at, inner);
        let group = knockout_group(&mut d, children);
        let d = page(d, group);
        let (svg, back) = round_trip(&d);
        assert_eq!(outline(&back.layers[0]), want, "{svg}");
        let pieces = back.layers[0].children().and_then(|c| c.last()).map(|group| neutral_attributes(group)).unwrap();
        assert_eq!(pieces.len(), want.matches("Neutral").count() - 1, "{svg}");
        for piece in &pieces {
            assert_eq!(piece.data, [("kind".to_string(), "pair".to_string())], "{svg}");
        }
        assert_same_picture(&d, &back, &svg);

        // The second part gets an SVG id of its own, and a warning tells of the parts with or without ids.
        for (svg_id, ids) in [(None, [None, None]), (Some("both"), [Some("both"), Some("both-2")])] {
            let mut d = d.clone();
            d.edit_nodes_where(|n| n.extras().attrs.is_some(), |n| n.edit_attrs(|a| a.svg_id = svg_id.map(Into::into)));
            let (svg, warnings) = export_with_report(&d, &ExportOptions::default());
            let (back, _) = import_with_report(&svg).unwrap();
            let written = back.layers[0].children().and_then(|c| c.last()).map(|group| neutral_attributes(group)).unwrap();
            let written: Vec<Option<&str>> = written.iter().map(|a| a.svg_id.as_deref()).collect();
            assert_eq!(written, ids[..pieces.len()], "{svg}");
            let split = warnings.iter().filter(|w| w.contains("written in parts")).count();
            assert_eq!(split, pieces.len() - 1, "SVG id {svg_id:?}: {warnings:?}");
        }
    }
}

/// A neutral sublayer with data in a knockout layer comes back as a neutral sublayer.
#[test]
fn a_neutral_sublayer_with_data_comes_back_in_a_knockout_layer() {
    let mut d = Document::new(100.0, 100.0);
    let l = d.layers[0].id;
    let below = glass(&mut d, 0.0, [255, 0, 0]);
    d.insert(Some(l), usize::MAX, below).unwrap();
    let mut sublayer = Node::layer(d.alloc_id(), "Glass", LayerColor::Preset(0));
    sublayer.edit_attrs(|a| a.data = vec![("kind".into(), "pair".into())]);
    let sublayer = d.insert(Some(l), usize::MAX, sublayer).unwrap();
    for (inset, rgb) in [(10.0, [0, 200, 0]), (20.0, [0, 0, 255])] {
        let n = glass(&mut d, inset, rgb);
        d.insert(Some(sublayer), usize::MAX, n).unwrap();
    }
    Arc::make_mut(&mut d.layers[0]).knockout = Knockout::On;
    let (svg, back) = round_trip(&d);
    assert_eq!(outline(&back.layers[0]), "On[o Neutral[o o]]", "{svg}");
    let sublayer = &back.layers[0].children().unwrap()[1];
    assert_eq!((sublayer.is_layer(), sublayer.name.as_deref()), (true, Some("Glass")), "{svg}");
    let data = sublayer.extras().attrs.as_deref().map(|a| a.data.clone()).unwrap_or_default();
    assert_eq!(data, [("kind".to_string(), "pair".to_string())], "{svg}");
    assert_same_picture(&d, &back, &svg);
}

/// A clipping path whose fill is hidden adds no element to a knockout clip group, which comes back
/// without masks, with or without the hidden fill in the file.
#[test]
fn a_hidden_filled_clipping_path_does_not_keep_a_knockout_group_from_coming_back() {
    for hidden_layers in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        let mut clip = glass(&mut d, 8.0, [0, 0, 0]);
        (clip.opacity, clip.visible) = (1.0, false);
        let children = vec![clip, glass(&mut d, 0.0, [255, 0, 0]), glass(&mut d, 15.0, [0, 0, 255])];
        let mut clipped = knockout_group(&mut d, children);
        clipped.set_clips(true);
        let d = page(d, clipped);
        let svg = export(&d, &ExportOptions { hidden_layers, ..Default::default() });
        let (back, _) = import_with_report(&svg).unwrap();
        assert_eq!(masks(&back).len(), 0, "hidden layers {hidden_layers}: {svg}");
        let group = back.layers[0].children().and_then(|c| c.last()).unwrap();
        assert_eq!((group.knockout, group.clips()), (Knockout::On, true), "{svg}");
        let shown = group.children().unwrap().iter().skip(1).filter(|n| n.visible).count();
        assert_eq!(shown, 2, "{svg}");
        assert_same_picture(&d, &back, &svg);
    }
}

/// A clip group whose hidden, translucent clipping path has a stroke, or is type with a painted frame, is an
/// element of a knockout group that comes back. The file keeps the paint outside the clip, not displayed.
#[test]
fn a_knockout_group_comes_back_with_the_hidden_paint_of_a_clipping_path() {
    for framed in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        let paint = Color::rgb8(12, 34, 56);
        let mut clip = glass(&mut d, 8.0, [0, 0, 0]);
        clip.appearance = Appearance::basic(Paint::None, Paint::solid(paint), 2.0).into();
        if framed {
            let mut type_ = TextObject::point(Point::ZERO, "HI", CharStyle { fill: Paint::None, ..Default::default() });
            type_.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(18.0, 18.0, 82.0, 82.0)) };
            type_.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(paint), Paint::None, 0.0)));
            clip = Node::new(d.alloc_id(), NodeKind::Text(Box::new(type_)));
            clip.opacity = 0.5;
        }
        clip.visible = false;
        let mut content = glass(&mut d, 0.0, [0, 0, 255]);
        content.opacity = 1.0;
        let mut element = Node::group(d.alloc_id(), vec![clip.into(), content.into()]);
        element.set_clips(true);
        element.opacity = 0.5;
        element.knockout = Knockout::Off;
        let children = vec![glass(&mut d, 0.0, [255, 0, 0]), element];
        let group = knockout_group(&mut d, children);
        let d = page(d, group);

        let svg = export(&d, &ExportOptions { hidden_layers: true, ..Default::default() });
        assert!(svg.contains("#0c2238"), "framed {framed}: {svg}");
        let (back, _) = import_with_report(&svg).unwrap();
        let group = back.layers[0].children().and_then(|c| c.last()).unwrap();
        assert_eq!((group.knockout, masks(&back).len()), (Knockout::On, 0), "framed {framed}: {svg}");
    }
}

/// A knockout layer comes back as one. The objects of a page knockout group come back in one
/// knockout group.
#[test]
fn knockout_layers_and_page_knockout_groups_come_back() {
    for (page_knockout, isolate, want) in
        [(false, false, "On[o o]"), (false, true, "On[o o]"), (true, false, "Neutral[On[o o]]"), (true, true, "Neutral[On[o o]]")]
    {
        let mut d = Document::new(100.0, 100.0);
        let l = d.layers[0].id;
        for n in [glass(&mut d, 0.0, [255, 0, 0]), glass(&mut d, 15.0, [0, 0, 255])] {
            d.insert(Some(l), usize::MAX, n).unwrap();
        }
        d.page_knockout = page_knockout;
        if page_knockout {
            d.page_isolate = isolate;
        } else {
            let l = Arc::make_mut(&mut d.layers[0]);
            (l.knockout, l.isolate) = (Knockout::On, isolate);
        }
        let (svg, back) = round_trip(&d);
        assert_eq!(back.layers.iter().map(|l| outline(l)).collect::<Vec<_>>(), [want], "{svg}");
        let mut group = back.layers[0].as_ref();
        if page_knockout {
            group = &group.children().unwrap()[0];
        }
        assert_eq!(group.isolate, isolate, "{svg}");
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
        ("knockout shape on top", 0),
        ("invisible element", 1),
        ("nearly invisible element", 1),
        ("opacity mask", 2),
        // The mask of the lower element and that of the fill.
        ("filled clipping path", 2),
        ("single translucent member", 1),
        ("too narrow member", 1),
        ("separate translucent members", 2),
        ("SVG image", 1),
        ("translucent rasterized fill", 1),
        ("outside stroke", 2),
    ] {
        let mut d = Document::new(100.0, 100.0);
        let mut children = vec![glass(&mut d, 0.0, [255, 0, 0]), glass(&mut d, 15.0, [0, 0, 255])];
        match what {
            "knockout shape" => children[0].knockout_shape = true,
            "knockout shape on top" => children[1].knockout_shape = true,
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
                group.opacity = 0.5;
                children.push(group);
            }
            "separate translucent members" => {
                // The group takes the setting of the group around it, which its members, side by
                // side, need no masks for. The mask of the lower element keeps that one from coming back.
                let mut art = glass(&mut d, 5.0, [255, 255, 255]);
                art.opacity = 1.0;
                children[0].extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
                let members = [25.0, 55.0].map(|x| {
                    let mut n = glass(&mut d, 0.0, [0, 0, 255]);
                    if let NodeKind::Path { path, .. } = &mut n.kind {
                        *path = shapes::rectangle(Rect::new(x, 25.0, x + 20.0, 75.0));
                    }
                    n.into()
                });
                children[1] = Node::group(d.alloc_id(), members.into());
                (children[1].isolate, children[1].opacity) = (true, 0.5);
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
        assert!(!svg.contains(marked) && !svg.contains("data-vc-knockout"), "{what}: {svg}");
        assert_eq!((on(&back), masks(&back).len()), (0, count), "{what}: {svg}");
    }

    let mut d = Document::new(100.0, 100.0);
    let children = vec![glass(&mut d, 0.0, [255, 0, 0]), glass(&mut d, 15.0, [0, 0, 255])];
    let group = knockout_group(&mut d, children);
    let (svg, back) = round_trip(&page(d, group));
    assert_eq!((on(&back), masks(&back).len()), (1, 0), "{svg}");
    // Other line endings are no change; one more element is.
    for ending in ["\r\n", "\r"] {
        let (back, _) = import_with_report(&svg.replace('\n', ending)).unwrap();
        assert_eq!((on(&back), masks(&back).len()), (1, 0), "{ending:?}: {svg}");
    }
    let edited = svg.replace("</svg>", "<rect width=\"9\" height=\"9\"/></svg>");
    assert!(edited != svg && edited.contains(marked), "{svg}");
    let (back, _) = import_with_report(&edited).unwrap();
    assert_eq!((on(&back), masks(&back).len()), (0, 1), "{edited}");
    // Metadata is no change either, however its element is written; a style sheet there applies to
    // the art, so it is one, and so is art between comments that hold metadata tags.
    for (added, want) in [
        ("<metadata><note>Proofed</note></metadata>", (1, 0)),
        ("<metadata id=\"proof\"><note>Proofed</note></metadata>", (1, 0)),
        ("<metadata><![CDATA[</metadata>]]><note>Proofed</note></metadata>", (1, 0)),
        ("<metadata/><metadata>Proofed</metadata>", (1, 0)),
        ("<metadata><style>.proof{opacity:1}</style></metadata>", (0, 1)),
        ("<!--<metadata>--><rect width=\"9\" height=\"9\"/><!--</metadata>-->", (0, 1)),
    ] {
        let edited = svg.replace("</svg>", &format!("{added}</svg>"));
        assert!(edited != svg && edited.contains(marked), "{svg}");
        let (back, _) = import_with_report(&edited).unwrap();
        assert_eq!((on(&back), masks(&back).len()), want, "{edited}");
    }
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

/// The canvas draws the root of a mask's art even when it is hidden, so the file does too, whether it
/// keeps hidden layers or not.
#[test]
fn the_hidden_root_of_a_mask_is_written() {
    let mut d = masked(true, false);
    let host = d.layers[0].children().unwrap()[0].id;
    let mut extras = d.node_mut(host).unwrap().extras_mut();
    let mask = extras.mask.as_mut().unwrap();
    mask.art = Node { visible: false, ..Node::clone(&mask.art) }.into();
    drop(extras);
    let canvas = render_artboard(&d);
    for hidden_layers in [false, true] {
        let svg = export(&d, &ExportOptions { hidden_layers, ..Default::default() });
        let file = resvg_render(&svg, 200, 200);
        for (x, color) in [(30, [255, 0, 0]), (70, [255, 255, 255])] {
            assert_eq!(canvas.over_white(x, 50), color, "canvas at {x}");
            assert_eq!(file.over_white(x, 50), color, "file at {x}: {svg}");
        }
    }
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
fn blend_outline(n: &Node) -> String {
    let inside = match n.children() {
        Some(ch) => format!("[{}]", ch.iter().map(|c| blend_outline(c)).collect::<Vec<_>>().join(", ")),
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
                    let art = blend_outline(&masks(&d)[0].art);
                    assert_eq!(isolated_groups(&export(&page(BlendMode::Normal), &options)), 0, "{what}");
                    for round in 1..=2 {
                        let svg = export(&d, &options);
                        let what = format!("{what}, round {round}");
                        assert_eq!(isolated_groups(&svg), 1, "{what}: {svg}");
                        assert_drawn_alike(&d, &svg, &what);
                        let (back, warnings) = import_with_report(&svg).unwrap();
                        assert!(warnings.is_empty(), "{what}: {warnings:?}");
                        let [m] = &masks(&back)[..] else { panic!("one mask, {what}: {svg}") };
                        assert_eq!((m.clip, m.invert, blend_outline(&m.art)), (clip, invert, art.clone()), "{what}: {svg}");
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
        let art = blend_outline(&masks(&d)[0].art);
        for round in 1..=2 {
            let svg = export(&d, &ExportOptions::default());
            assert_eq!(isolated_groups(&svg), isolated, "{blend:?}, round {round}: {svg}");
            d = import_with_report(&svg).unwrap().0;
            let [m] = &masks(&d)[..] else { panic!("one mask: {svg}") };
            assert_eq!((m.clip, blend_outline(&m.art)), (false, art.clone()), "{blend:?}, round {round}: {svg}");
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

/// The isolated group that the mask's flags name stays when another app wrote attributes on it that
/// import keeps, and has them with their names and values.
#[test]
fn an_isolated_group_in_a_mask_keeps_the_attributes_of_other_apps() {
    let pen = ForeignAttribute { ns: "urn:plotter".into(), prefix: "p".into(), name: "pen".into(), value: "2".into() };
    for (attribute, want) in [
        (r#"data-owner="plan""#, ObjectAttributes { data: vec![("owner".into(), "plan".into())], ..Default::default() }),
        (r#"class="plan""#, ObjectAttributes { classes: vec!["plan".into()], ..Default::default() }),
        (r#"onclick="plan()""#, ObjectAttributes { events: vec![("onclick".into(), "plan()".into())], ..Default::default() }),
        (r#"xmlns:p="urn:plotter" p:pen="2""#, ObjectAttributes { foreign: vec![pen], ..Default::default() }),
    ] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40">
              <mask id="m" maskUnits="userSpaceOnUse" x="0" y="0" width="40" height="40" data-vectorcraft-mask="noclip isolated">
              <rect width="40" height="40" fill="white"/><g {attribute} style="isolation:isolate">
              <rect x="10" width="20" height="40" fill="gray" style="mix-blend-mode:screen"/></g></mask>
              <g mask="url(#m)"><rect width="40" height="40" fill="red"/></g></svg>"#
        );
        let (d, _) = import_with_report(&svg).unwrap();
        let [m] = &masks(&d)[..] else { panic!("one mask: {svg}") };
        assert!(m.art.isolate, "{svg}");
        let kept = m.art.extras().attrs.as_deref().unwrap_or_else(|| panic!("attributes: {svg}"));
        assert_eq!((&kept.data, &kept.classes, &kept.events, &kept.foreign), (&want.data, &want.classes, &want.events, &want.foreign), "{svg}");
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
