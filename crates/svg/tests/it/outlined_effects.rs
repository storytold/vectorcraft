//! An Inner Glow and a Feather start at the outline of the path, not at the outside of its stroke, in
//! the exported SVG as on the canvas, and reopen live.

use craft_geom::{Affine, PathData, Point, Rect, SubPath, shapes};
use craft_svg::tree::draw::resvg;
use serde_json::json;
use std::sync::Arc;
use vectorcraft_color::{BlendMode, Color, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::{
    Appearance, CharStyle, Document, Effect, ImageBlob, ImageObject, InlineArt, Node, NodeId, NodeKind, PatternDef, RubySpan, StrokeAlign,
    StrokeLayer, Symbol, TextKind, TextObject, TextRun, WidthProfile,
};
use vectorcraft_effects::{PixelFx, RasterFx};
use vectorcraft_svg::{ExportOptions, ObjectIds, Styling, base64_encode, editing, export, export_full, import_with_report};
use vectorcraft_testkit::raster::{Image, assert_rgb, assert_similar, render_artboard, render_region};

/// Pixels to a point in the pictures that are compared.
const SCALE: u32 = 4;
/// The attribute on the group of an effect that starts at an outline.
const OUTLINED: &str = "data-vc-outlined";
/// [`OUTLINED`] as an effect has it that reopens with its mask and filters.
const KEPT: &str = "data-vc-outlined=\"kept\"";

/// An SVG that shows `svg` as an image.
fn as_image(svg: &str) -> String {
    let data = base64_encode(svg.as_bytes());
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="120"><image width="200" height="120" href="data:image/svg+xml;base64,{data}"/></svg>"#
    )
}

fn feather(radius: f64) -> Effect {
    Effect { id: "stylize.feather".into(), params: json!({ "radius": radius }), visible: true }
}

fn wide_feather(radius: f64) -> Effect {
    Effect { id: "stylize.feather".into(), params: json!({"radius": radius, "wide": true}), visible: true }
}

fn glow(blur: f64, source: &str, mode: &str) -> Effect {
    let params = json!({"blur": blur, "color": "#ffff00", "opacity": 100.0, "mode": mode, "source": source});
    Effect { id: "stylize.innerGlow".into(), params, visible: true }
}

fn shadow() -> Effect {
    let params = json!({"x": 6.0, "y": 6.0, "blur": 2.0, "color": "#ff0000", "opacity": 100.0, "mode": "normal"});
    Effect { id: "stylize.dropShadow".into(), params, visible: true }
}

/// A green square from 60 to 140 across and 20 to 100 down, with a blue stroke 12 points wide.
fn square(align: StrokeAlign, effects: Vec<Effect>) -> Node {
    let look = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.6, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 12.0);
    let mut n = Node::path(NodeId(100), shapes::rectangle(Rect::new(60.0, 20.0, 140.0, 100.0)), look);
    n.appearance.stroke_mut().unwrap().align = align;
    n.appearance.effects = effects;
    n
}

/// A 200 × 120 point document with `n`.
fn doc(n: Node) -> Document {
    let mut d = Document::new(200.0, 120.0);
    let n = Node { id: d.alloc_id(), ..n };
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    d
}

/// `svg` as resvg draws it on white.
fn drawn(svg: &str) -> Image {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).expect("parse");
    let mut pm = resvg::tiny_skia::Pixmap::new(200 * SCALE, 120 * SCALE).unwrap();
    pm.fill(resvg::tiny_skia::Color::WHITE);
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(SCALE as f32, SCALE as f32), &mut pm.as_mut());
    Image { width: 200 * SCALE, height: 120 * SCALE, rgba: pm.data().to_vec() }
}

/// The export `svg` of a [`square`], to be scaled by `scale(1 0.5)`, with the stroke that import gives it:
/// a stroke in the document has one width, so an uneven scale gives it the mean of the two scales, and a
/// warning says so. What is left to compare is how the effects are scaled.
fn evenly_stroked(svg: &str) -> String {
    let square = r##"<rect x="60" y="20" width="80" height="80" fill="#009900" stroke="#0000ff" stroke-width="12" stroke-miterlimit="10"/>"##;
    assert_eq!(svg.matches(square).count(), 1, "{svg}");
    let width = 12.0 * 0.5_f64.sqrt();
    let even = format!(
        r##"<g transform="scale(1 2)"><rect x="60" y="10" width="80" height="40" fill="#009900" stroke="#0000ff" stroke-width="{width}" stroke-miterlimit="10"/></g>"##
    );
    svg.replace(square, &even)
}

/// The largest difference between two colors in one channel.
fn apart(a: [u8; 3], b: [u8; 3]) -> u8 {
    (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap()
}

/// The canvas and the exported file, after checking that they look alike.
#[track_caller]
fn alike(what: &str, d: &Document, opts: &ExportOptions) -> (Image, Image, String) {
    let svg = export(d, opts);
    let (canvas, file) = (render_region(d, d.artboards[0].rect, f64::from(SCALE)), drawn(&svg));
    let at = |x: u32| {
        let (c, f) = (canvas.over_white(x, 60 * SCALE), file.over_white(x, 60 * SCALE));
        (apart(c, f), x, c, f)
    };
    let (most, x, c, f) = (0..200 * SCALE).map(at).max_by_key(|(most, ..)| *most).unwrap();
    assert!(most <= 40, "{what}, {} pt: canvas {c:?}, file {f:?}\n{svg}", f64::from(x) / f64::from(SCALE));
    assert_similar(&canvas, &file, 40.0, 0.02);
    (canvas, file, svg)
}

/// Every raster effect in `d`, outer objects last.
fn live(d: &Document) -> Vec<vectorcraft_effects::RasterFx> {
    let mut nodes = vec![];
    d.walk(|n| nodes.push(n.clone()));
    nodes.iter().rev().flat_map(|n| vectorcraft_effects::raster_effects(&n.appearance.effects)).collect()
}

/// The part of a stroke past the path fades out with a Feather and keeps its color beside an Inner Glow.
#[test]
fn glows_and_feathers_start_at_the_path_of_a_stroke() {
    for align in [StrokeAlign::Center, StrokeAlign::Inside, StrokeAlign::Outside] {
        for effect in [feather(12.0), wide_feather(12.0), glow(12.0, "edge", "normal"), glow(12.0, "center", "normal"), glow(12.0, "edge", "screen")]
        {
            let what = format!("{align:?}, {} {}", effect.id, effect.params);
            let d = doc(square(align, vec![effect.clone()]));
            let (canvas, file, svg) = alike(&what, &d, &ExportOptions::default());
            assert_eq!(svg.contains(OUTLINED), align != StrokeAlign::Inside, "{what}: {svg}");
            if align == StrokeAlign::Inside {
                continue;
            }
            // 3 points outside the path.
            let past = if effect.id == "stylize.feather" { [255; 3] } else { [0, 0, 255] };
            for (which, image) in [("canvas", &canvas), ("file", &file)] {
                let c = image.over_white(57 * SCALE, 60 * SCALE);
                assert!(apart(c, past) <= 3, "{what}: the {which} has {c:?} outside the path");
            }
        }
    }
}

/// The stroke of a filled open path is centered even with Inside alignment.
#[test]
fn a_feather_starts_at_the_path_of_an_open_triangle_with_an_inside_stroke() {
    let triangle = PathData::single(SubPath::polyline(&[Point::new(60.0, 20.0), Point::new(60.0, 100.0), Point::new(140.0, 60.0)], false));
    let n = square(StrokeAlign::Inside, vec![feather(12.0)]);
    let d = doc(Node::path(n.id, triangle, (*n.appearance).clone()));
    let svg = export(&d, &ExportOptions::default());
    assert!(svg.contains(OUTLINED), "{svg}");
    let (canvas, file) = (render_region(&d, d.artboards[0].rect, f64::from(SCALE)), drawn(&svg));
    // Three points into the stroke outside the path, the feather has faded it out.
    for image in [&canvas, &file] {
        assert_rgb(image, 57 * SCALE, 60 * SCALE, [255; 3], 3);
    }
    assert_similar(&canvas, &file, 40.0, 0.02);
}

/// The glow written from an outline has the color that the inks of a CMYK document show.
#[test]
fn a_glow_from_an_outline_in_a_cmyk_document_has_the_color_of_its_inks() {
    let mut d = doc(square(StrokeAlign::Center, vec![glow(12.0, "edge", "normal")]));
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let yellow = Color::rgb(1.0, 1.0, 0.0);
    let shown = vectorcraft_doc::inks::shown_solid(&d, &yellow).to_hex();
    assert_ne!(shown, yellow.to_hex(), "the inks show another color");
    let svg = export(&d, &ExportOptions::default());
    assert!(svg.contains(OUTLINED) && svg.contains(&format!("flood-color=\"{shown}\"")), "{svg}");
}

/// A path without a fill has the effect in the clear part inside its stroke too, and so do a group and
/// type whose members or characters have a stroke.
#[test]
fn groups_type_and_unfilled_paths_have_effects_from_their_outline() {
    let mut unfilled = square(StrokeAlign::Inside, vec![]);
    unfilled.appearance.items.remove(0);
    let group = Node::group(NodeId(99), vec![Arc::new(square(StrokeAlign::Center, vec![]))]);
    let style = CharStyle {
        size: 120.0,
        fill: Paint::solid(Color::rgb(0.0, 0.6, 0.0)),
        stroke: Paint::solid(Color::rgb(0.0, 0.0, 1.0)),
        stroke_width: 6.0,
        ..CharStyle::default()
    };
    // The sides of the letter lie where the canvas and the filter round the start of the fade to the same pixel.
    let type_ = Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(60.125, 100.0), "I", style))));
    for (what, n) in [("an unfilled path", unfilled), ("a group", group), ("type", type_)] {
        for effect in [feather(4.0), glow(4.0, "edge", "normal")] {
            let mut n = n.clone();
            n.appearance.effects.push(effect);
            let opts = ExportOptions { outline_text: true, ..Default::default() };
            let (_, _, svg) = alike(what, &doc(n), &opts);
            // The strokes of outlined characters can be written as filled outlines, which other outlines
            // reopen with.
            assert!(svg.contains(OUTLINED), "{what}: {svg}");
            assert_eq!(svg.contains(KEPT), what == "type", "{what}: {svg}");
        }
    }
}

/// A stroke with a width profile is written as its filled outline, so the object that reopens has another
/// outline: its effects stay as the file draws them, in an SVG shown as an image too.
#[test]
fn effects_on_a_stroke_written_as_an_outline_look_the_same_reopened() {
    for effect in [feather(12.0), glow(12.0, "edge", "normal")] {
        let mut n = square(StrokeAlign::Center, vec![effect.clone()]);
        n.appearance.stroke_mut().unwrap().profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5, 0.6, 0.6), (1.0, 1.0, 1.0)] });
        let d = doc(n);
        let (canvas, _, svg) = alike(&effect.id, &d, &ExportOptions::default());
        assert!(svg.contains(KEPT), "{}: {svg}", effect.id);
        for source in [&svg, &as_image(&svg)] {
            let (back, _) = import_with_report(source).unwrap();
            assert_similar(&canvas, &render_region(&back, back.artboards[0].rect, f64::from(SCALE)), 40.0, 0.02);
        }
    }
}

/// The effects reopen live, in an SVG shown as an image too, with the opacity and the blend mode of
/// their object, and the file of the reopened document is written the same way.
#[test]
fn effects_written_from_an_outline_reopen_live() {
    let cases = [
        vec![feather(12.0)],
        vec![feather(0.03)],
        vec![glow(12.0, "edge", "normal")],
        vec![glow(12.0, "center", "multiply")],
        vec![glow(12.0, "edge", "screen"), feather(8.0)],
        vec![feather(8.0), glow(12.0, "edge", "screen")],
        vec![glow(6.0, "edge", "normal"), glow(12.0, "center", "normal")],
        vec![glow(12.0, "edge", "normal"), shadow()],
    ];
    for effects in cases {
        let mut n = square(StrokeAlign::Center, effects.clone());
        (n.opacity, n.blend) = (0.5, BlendMode::Multiply);
        let svg = export(&doc(n), &ExportOptions::default());
        assert!(svg.contains(OUTLINED), "{effects:?}: {svg}");
        assert_eq!(svg.matches(" opacity=\"0.5\"").count(), 1, "{effects:?}: {svg}");
        let want = vectorcraft_effects::raster_effects(&effects);
        let (back, warnings) = import_with_report(&svg).unwrap();
        assert!(warnings.is_empty(), "{effects:?}: {warnings:?}");
        assert_eq!(live(&back), want, "{svg}");
        let mut looks = vec![];
        back.walk(|n| {
            if !n.is_layer() {
                looks.push((n.opacity, n.blend));
            }
        });
        assert_eq!(looks, [(0.5, BlendMode::Multiply)], "{effects:?}: {svg}");
        assert!(export(&back, &ExportOptions::default()).contains(OUTLINED), "{effects:?}");
        let (back, warnings) = import_with_report(&as_image(&svg)).unwrap();
        assert!(warnings.is_empty(), "{effects:?}: {warnings:?}");
        assert_eq!(live(&back), want, "in an image: {svg}");
    }
}

/// Uneven scaling preserves the exported silhouette of each effect, including in an SVG image.
#[test]
fn outlined_effects_keep_their_appearance_under_uneven_scaling() {
    for (effect, outside) in [(feather(12.0), [255; 3]), (glow(12.0, "edge", "normal"), [0, 0, 255])] {
        let svg = export(&doc(square(StrokeAlign::Center, vec![effect])), &ExportOptions::default());
        assert!(svg.contains(OUTLINED), "{svg}");
        for wrapper in [r#"<g transform="scale(1 0.5)">"#, r#"<style>.scaled { transform: scale(1, 0.5) }</style><g class="scaled">"#] {
            let svg = svg.replacen("</defs>", &format!("</defs>{wrapper}"), 1).replace("</svg>", "</g></svg>");
            // At y = 8.5, inside the centered stroke and outside the scaled path.
            let (x, y) = (100 * SCALE, 17 * SCALE / 2);
            assert_rgb(&drawn(&svg), x, y, outside, 3);
            let file = drawn(&evenly_stroked(&svg));
            assert_rgb(&file, x, y, outside, 3);
            for source in [&svg, &as_image(&svg)] {
                let (back, _) = import_with_report(source).unwrap();
                let canvas = render_region(&back, back.artboards[0].rect, f64::from(SCALE));
                assert_rgb(&canvas, x, y, outside, 3);
                assert_similar(&canvas, &file, 40.0, 0.02);
            }
        }
    }
}

/// SVG import reads the mask of a wide fade as an opacity mask, not as the live effect, and the object looks as
/// before.
#[test]
fn a_wide_feather_from_an_outline_reopens_with_its_mask() {
    let d = doc(square(StrokeAlign::Center, vec![wide_feather(8.0)]));
    let svg = export(&d, &ExportOptions::default());
    assert!(svg.contains(KEPT), "{svg}");
    let (back, _) = import_with_report(&svg).unwrap();
    let mut masks = 0;
    back.walk(|n| masks += usize::from(n.extras().mask.is_some()));
    assert_eq!(masks, 1, "{svg}");
    assert_similar(&render_artboard(&d), &render_artboard(&back), 40.0, 0.02);
}

/// The green square without its stroke, half opaque, with `effects`.
fn faint(effects: Vec<Effect>) -> Node {
    let mut n = square(StrokeAlign::Inside, effects);
    n.appearance.items.pop();
    n.appearance.fill_mut().unwrap().opacity = 0.5;
    n
}

/// Effects start at the outline of art with its own filters. They reopen live around a filtered member.
#[test]
fn effects_around_art_with_a_shadow_start_at_its_outline() {
    let halo = Effect { id: "stylize.outerGlow".into(), params: json!({"blur": 6.0, "color": "#ff0000", "mode": "normal"}), visible: true };
    let blur = Effect { id: "blur.gaussian".into(), params: json!({"radius": 6.0}), visible: true };
    let xml = r#"<filter id="soft" x="-0.5" y="-0.5" width="2" height="2" color-interpolation-filters="sRGB"><feGaussianBlur stdDeviation="2 3"/></filter>"#;
    let svg_blur = Effect { id: "svg.filter".into(), params: json!({ "xml": xml }), visible: true };
    for held in [shadow(), halo, blur, feather(4.0), svg_blur] {
        for effect in [glow(12.0, "edge", "normal"), glow(12.0, "center", "normal"), feather(8.0)] {
            let mut member = Node::group(NodeId(99), vec![Arc::new(faint(vec![held.clone()]))]);
            member.appearance.effects.push(effect.clone());
            let mut cases = vec![("a member", member)];
            let svg_filter = held.id == "svg.filter";
            if !svg_filter {
                let mut on_fill = faint(vec![effect.clone()]);
                on_fill.appearance.fill_mut().unwrap().effects.push(held.clone());
                cases.push(("a fill", on_fill));
            }
            let expected = vectorcraft_effects::raster_effects(&[held.clone(), effect.clone()]);
            for (place, n) in cases {
                let what = format!("{} {} on art with {} on {place}", effect.id, effect.params, held.id);
                let d = doc(n);
                let (canvas, file, svg) = alike(&what, &d, &ExportOptions::default());
                assert!(svg.contains(OUTLINED) && !svg.contains(KEPT), "{what}: {svg}");
                let unique = export(&d, &ExportOptions { object_ids: ObjectIds::Unique, ..Default::default() });
                if effect.params["source"] == "edge" {
                    // The glow reaches 18 points in, and leaves the middle as it is.
                    let (c, f) = (canvas.over_white(100 * SCALE, 60 * SCALE), file.over_white(100 * SCALE, 60 * SCALE));
                    assert!(apart(c, f) <= 3, "{what}: canvas {c:?}, file {f:?}");
                }
                // Import preserves custom filters in standalone SVGs.
                let image = (!svg_filter).then(|| as_image(&svg));
                for source in [&svg, &unique].into_iter().chain(image.iter()) {
                    let (back, warnings) = import_with_report(source).unwrap();
                    assert!(warnings.is_empty(), "{what}: {warnings:?}");
                    let reopened = live(&back);
                    if svg_filter {
                        assert!(
                            matches!(reopened.as_slice(), [RasterFx::Pixel(PixelFx::Svg(_)), outer] if Some(outer) == expected.last()),
                            "{what}: {source}"
                        );
                    } else {
                        assert_eq!(reopened, expected, "{what}: {source}");
                    }
                    if place == "a member" {
                        let mut stays_around = false;
                        back.walk(|n| {
                            stays_around |= matches!(&n.kind, NodeKind::Group { children, .. }
                                if matches!(children.as_slice(), [child] if child.appearance.effects.iter().any(|e| e.id == held.id)))
                                && matches!(n.appearance.effects.as_slice(), [outer] if outer.id == effect.id);
                        });
                        assert!(stays_around, "{what}: {source}");
                    }
                    assert_similar(&canvas, &render_region(&back, back.artboards[0].rect, f64::from(SCALE)), 40.0, 0.02);
                }
            }
        }
    }
}

/// An outlined Screen glow reopens with every styling option and with unique IDs.
#[test]
fn a_screen_glow_around_shadowed_art_reopens_with_every_styling() {
    let (held, effect) = (shadow(), glow(12.0, "edge", "screen"));
    let mut group = Node::group(NodeId(99), vec![Arc::new(faint(vec![held.clone()]))]);
    group.appearance.effects.push(effect.clone());
    let d = doc(group);
    let expected = vectorcraft_effects::raster_effects(&[held, effect]);
    for styling in [Styling::PresentationAttributes, Styling::InlineStyle, Styling::StyleEntities, Styling::InternalCss] {
        for object_ids in [ObjectIds::default(), ObjectIds::Unique] {
            let svg = export(&d, &ExportOptions { object_ids, styling, ..Default::default() });
            assert!(svg.contains(OUTLINED) && !svg.contains(KEPT), "{svg}");
            let (back, _) = import_with_report(&svg).unwrap();
            assert_eq!(live(&back), expected, "{styling:?}, {object_ids:?}: {svg}");
            if styling == Styling::InternalCss {
                let tag = svg.lines().find(|line| line.contains("pointer-events=\"none\"")).unwrap();
                let class = tag.split_once(" class=\"").unwrap().1.split_once('"').unwrap().0;
                let changed = svg.replace(tag, &tag.replace(&format!(" class=\"{class}\""), " class=\"unused\""));
                let (back, _) = import_with_report(&changed).unwrap();
                assert!(!live(&back).iter().any(|f| matches!(f, RasterFx::InnerGlow { .. })), "{changed}");
            }
        }
    }
}

/// The hash of the editing data covers the marks of outlined effects as they are in the finished file.
#[test]
fn an_outlined_effect_leaves_the_editing_data_intact() {
    let opts = ExportOptions { metadata: true, preserve_editing: true, ..Default::default() };
    let svg = export_full(&doc(square(StrokeAlign::Center, vec![feather(12.0)])), &opts, Some(b"native")).svg;
    assert!(svg.contains(OUTLINED) && !svg.contains(KEPT), "{svg}");
    assert!(editing(&svg).is_some_and(|e| e.intact), "{svg}");
}

/// Only the written outline flag keeps a live filter around a member with a shadow.
#[test]
fn a_filter_stays_around_shadowed_art_only_with_a_true_outline_flag() {
    let blur = Effect { id: "blur.gaussian".into(), params: json!({ "radius": 6.0 }), visible: true };
    let effects = vec![shadow(), blur];
    let svg = export(&doc(faint(effects.clone())), &ExportOptions::default());
    let expected = vectorcraft_effects::raster_effects(&effects);
    let attr = " color-interpolation-filters=\"sRGB\">";
    for value in [None, Some("false"), Some("true")] {
        let source = value.map_or_else(|| svg.clone(), |value| svg.replacen(attr, &format!(" data-vc-from-outline=\"{value}\"{attr}"), 1));
        let (back, _) = import_with_report(&source).unwrap();
        assert_eq!(live(&back), expected, "{source}");
        let mut path_effects = Vec::new();
        back.walk(|n| {
            if matches!(n.kind, NodeKind::Path { .. }) {
                path_effects.push(n.appearance.effects.len());
            }
        });
        assert_eq!(path_effects, [if value == Some("true") { 1 } else { 2 }], "{source}");
    }
}

/// An Inner Glow keeps geometry that import drops. An unpainted clipping path survives import.
#[test]
fn an_inner_glow_keeps_unpainted_geometry_that_does_not_reopen() {
    let effect = glow(12.0, "edge", "normal");
    let grouped = |path, clips| {
        let mut group = Node::group(NodeId(99), vec![Arc::new(path), Arc::new(faint(vec![shadow()]))]);
        group.set_clips(clips);
        group.appearance.effects.push(effect.clone());
        doc(group)
    };
    let unpainted = |rect| Node::path(NodeId(101), shapes::rectangle(rect), Appearance::default());
    let rect = Rect::new(30.0, 44.0, 52.0, 76.0);
    let d = grouped(unpainted(rect), false);
    let opts = ExportOptions::default();
    let (canvas, _, svg) = alike("glow with an unpainted member", &d, &opts);
    assert!(svg.contains(KEPT), "{svg}");
    let (back, _) = import_with_report(&svg).unwrap();
    let reopened = render_region(&back, back.artboards[0].rect, f64::from(SCALE));
    assert_similar(&canvas, &reopened, 40.0, 0.02);

    let mut transparent = unpainted(rect);
    transparent.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    transparent.appearance.fill_mut().unwrap().opacity = 0.0;
    let svg = export(&grouped(transparent, false), &opts);
    assert!(svg.contains(OUTLINED) && !svg.contains(KEPT), "{svg}");

    let stops = [GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::BLACK)].map(|stop| GradientStop { opacity: 0.0, ..stop });
    let gradient = |kind| Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(kind, stops.to_vec()))));
    let missing = Paint::Pattern { pattern: "Missing".into(), xf: Affine::IDENTITY };
    for (fill, kept) in [(gradient(GradientKind::Linear), false), (gradient(GradientKind::Contour), true), (missing, true)] {
        let path = Node::path(NodeId(101), shapes::rectangle(rect), Appearance::basic(fill, Paint::None, 0.0));
        let svg = export(&grouped(path, false), &opts);
        assert!(svg.contains(OUTLINED), "{svg}");
        assert_eq!(svg.contains(KEPT), kept, "{svg}");
    }

    let pattern = Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY };
    let tile = Arc::new(Node::path(NodeId(102), shapes::rectangle(Rect::new(0.0, 0.0, 8.0, 8.0)), Appearance::default_art()));
    for (art, kept) in [(vec![], true), (vec![tile], false)] {
        let path = Node::path(NodeId(101), shapes::rectangle(rect), Appearance::basic(pattern.clone(), Paint::None, 0.0));
        let mut d = grouped(path, false);
        d.patterns.push(PatternDef::new("Tile", art));
        let svg = export(&d, &opts);
        assert!(svg.contains(OUTLINED), "{svg}");
        assert_eq!(svg.contains(KEPT), kept, "{svg}");
    }

    let mut thin = Node::path(NodeId(101), shapes::rectangle(rect), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.1));
    thin.appearance.stroke_mut().unwrap().opacity = 0.0;
    let d = grouped(thin, false);
    for (decimals, kept) in [(0, true), (1, false)] {
        let svg = export(&d, &ExportOptions { decimals, ..Default::default() });
        assert!(svg.contains(OUTLINED), "{svg}");
        assert_eq!(svg.contains(KEPT), kept, "{svg}");
    }

    let xf = Affine::translate(rect.origin().to_vec2()) * Affine::scale_non_uniform(rect.width(), rect.height());
    let frame = ImageObject { key: "green".into(), width: 1, height: 1, xf, link: None, placement: Default::default(), pixels: None };
    let mut d = grouped(Node::new(NodeId(101), NodeKind::Image(Box::new(frame))), false);
    let svg = export(&d, &opts);
    assert!(svg.contains(KEPT), "{svg}");
    d.images.insert("green".into(), ImageBlob::new("image/png", green_pixel()));
    let svg = export(&d, &opts);
    assert!(svg.contains(OUTLINED) && !svg.contains(KEPT), "{svg}");

    let triangle = PathData::single(SubPath::polyline(&[Point::new(30.0, 44.0), Point::new(30.0, 76.0), Point::new(52.0, 60.0)], false));
    let path = Node::path(NodeId(101), triangle, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let mut d = grouped(path, false);
    d.setup.dont_fill_open_paths = true;
    let svg = export(&d, &opts);
    assert!(svg.contains("data-vc-unpainted=\"true\"") && svg.contains(KEPT), "{svg}");

    let d = grouped(unpainted(Rect::new(54.0, 14.0, 155.0, 115.0)), true);
    let svg = export(&d, &opts);
    assert!(svg.contains(OUTLINED) && !svg.contains(KEPT), "{svg}");
    let (back, _) = import_with_report(&svg).unwrap();
    assert_eq!(live(&back), vectorcraft_effects::raster_effects(&[shadow(), effect]), "{svg}");
}

/// The outline of type has its characters where they are drawn, past an inline graphic wider than an em.
#[test]
fn effects_on_type_start_at_the_characters_after_a_wide_inline_graphic() {
    // The stem is wider than both fades: a Feather in the file is lighter where they meet.
    let style = CharStyle { size: 120.0, fill: Paint::solid(Color::rgb(0.0, 0.6, 0.0)), ..CharStyle::default() };
    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let mut wide = Node::path(NodeId(500), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 10.0)), look);
    wide.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 2.0}), visible: true });
    for effect in [feather(3.0), glow(3.0, "edge", "normal")] {
        let mut text = TextObject::point(Point::new(20.0, 80.0), "I", style.clone());
        text.runs.push(TextRun::inline(InlineArt::new("Wide"), style.clone()));
        text.runs.push(TextRun::new("I", style.clone()));
        let mut n = Node::new(NodeId(0), NodeKind::Text(Box::new(text)));
        n.appearance.effects.push(effect.clone());
        let mut d = doc(n);
        d.symbols.push(Symbol { dynamic: false, name: "Wide".into(), art: Arc::new(wide.clone()) });
        let (canvas, _, svg) = alike(&effect.id, &d, &ExportOptions { outline_text: true, ..Default::default() });
        // The graphic is no part of the outline, and would be in a live effect on what reopens.
        assert!(svg.contains(KEPT), "{}: {svg}", effect.id);
        let (back, _) = import_with_report(&svg).unwrap();
        assert_similar(&canvas, &render_region(&back, back.artboards[0].rect, f64::from(SCALE)), 40.0, 0.02);
    }
}

/// Type effects keep their silhouette when the file draws extra art around the characters.
#[test]
fn an_effect_on_type_with_extra_art_keeps_the_outline_of_the_characters() {
    for what in ["plain", "underline", "strikethrough", "ruby", "painted type path"] {
        let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
        let style = CharStyle {
            size: 60.0,
            stroke: blue,
            stroke_width: 2.0,
            underline: what == "underline",
            strikethrough: what == "strikethrough",
            ..CharStyle::default()
        };
        let mut text = TextObject::point(Point::new(20.0, 80.0), "I", style);
        if what == "ruby" {
            text.ruby.push(RubySpan::new(0, 1, "i"));
        }
        if what == "painted type path" {
            text.xf = Affine::translate((20.0, 10.0));
            text.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 160.0, 100.0)) };
            text.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0)));
        }
        let mut n = Node::new(NodeId(0), NodeKind::Text(Box::new(text)));
        n.appearance.effects.push(feather(3.0));
        let svg = export(&doc(n), &ExportOptions::default());
        assert!(svg.contains(OUTLINED), "{what}: {svg}");
        assert_eq!(svg.contains(KEPT), what != "plain", "{what}: {svg}");
    }
}

/// An Inner Glow listed after a shadow or an Outer Glow of the same object follows all that they painted,
/// so it tints the middle of a translucent fill, in the file as on the canvas.
#[test]
fn an_inner_glow_after_a_shadow_of_the_object_follows_what_it_paints() {
    let halo = Effect { id: "stylize.outerGlow".into(), params: json!({"blur": 6.0, "color": "#ff0000", "mode": "normal"}), visible: true };
    for before in [shadow(), halo] {
        let d = doc(faint(vec![before.clone(), glow(12.0, "edge", "normal")]));
        let (_, _, svg) = alike(&before.id, &d, &ExportOptions::default());
        assert!(!svg.contains(OUTLINED), "{}: {svg}", before.id);
    }
}

/// An effect after one that paints past the art or fades it follows what that one painted.
#[test]
fn effects_after_a_shadow_follow_the_shadow() {
    for effect in [feather(8.0), glow(8.0, "edge", "normal")] {
        let svg = export(&doc(square(StrokeAlign::Center, vec![shadow(), effect.clone()])), &ExportOptions::default());
        assert!(!svg.contains(OUTLINED), "{}: {svg}", effect.id);
        let svg = export(&doc(square(StrokeAlign::Center, vec![effect.clone(), shadow()])), &ExportOptions::default());
        assert_eq!(svg.matches(OUTLINED).count(), 1, "{}: {svg}", effect.id);
    }
}

/// An effect of the stroke itself follows the stroke, and one that changes nothing or whose art has no
/// area gets no outline.
#[test]
fn other_effects_have_no_outline() {
    let mut on_stroke = square(StrokeAlign::Center, vec![]);
    on_stroke.appearance.stroke_mut().unwrap().effects.push(feather(4.0));
    let mut clear = glow(8.0, "edge", "normal");
    clear.params["opacity"] = json!(0.0);
    let mut straight = square(StrokeAlign::Center, vec![feather(4.0)]);
    straight.kind = Node::path(NodeId(0), shapes::rectangle(Rect::new(60.0, 60.0, 140.0, 60.0)), Appearance::default()).kind;
    let mut unstroked = square(StrokeAlign::Center, vec![feather(4.0)]);
    unstroked.appearance.stroke_mut().unwrap().paint = Paint::None;
    let halftone = Effect { id: vectorcraft_effects::addons::halftone::HALFTONE.into(), params: json!({}), visible: true };
    for (what, n) in [
        ("an effect of the stroke", on_stroke),
        ("a radius of 0", square(StrokeAlign::Center, vec![feather(0.0)])),
        ("a clear glow", square(StrokeAlign::Center, vec![clear])),
        ("a straight path", straight),
        ("a stroke without paint", unstroked),
        ("a halftone", square(StrokeAlign::Center, vec![feather(4.0), halftone])),
    ] {
        let svg = export(&doc(n), &ExportOptions::default());
        assert!(!svg.contains(OUTLINED), "{what}: {svg}");
    }
}

/// Crop Marks are written beside the object, whose effects start at its outline as without them.
#[test]
fn effects_of_an_object_with_crop_marks_start_at_its_outline() {
    for effect in [feather(4.0), glow(4.0, "edge", "normal")] {
        let marks = Effect { id: vectorcraft_effects::CROP_MARKS.into(), params: json!({}), visible: true };
        let (_, _, svg) = alike(&effect.id, &doc(square(StrokeAlign::Center, vec![effect.clone(), marks])), &ExportOptions::default());
        assert_eq!(svg.matches(OUTLINED).count(), 1, "{}: {svg}", effect.id);
        assert_eq!(svg.matches("<g id=\"Trim_Marks\"").count(), 1, "{}: {svg}", effect.id);
        // The marks are in a group of their own after the group of the effect, and the object is in that one.
        let xml = craft_svg::tree::usvg::roxmltree::Document::parse(&svg).unwrap();
        let marks = xml.descendants().find(|n| n.attribute("id") == Some("Trim_Marks")).unwrap();
        let before = marks.prev_sibling_element().unwrap();
        assert!(before.has_attribute(OUTLINED), "{}: {svg}", effect.id);
        assert!(before.descendants().any(|n| n.tag_name().name() == "rect"), "{}: {svg}", effect.id);
        assert_eq!(marks.children().filter(|n| n.tag_name().name() == "line").count(), 8, "{}: {svg}", effect.id);
    }
}

/// A group that another program changed stays as it is, and what is left of the effect still draws.
#[test]
fn a_changed_outlined_group_is_not_reopened() {
    let from = |effect: Effect| export(&doc(square(StrokeAlign::Center, vec![effect])), &ExportOptions::default());
    let (glowing, feathered) = (from(glow(12.0, "edge", "normal")), from(feather(12.0)));
    /// The end of the definitions, with one more filter.
    const BLUR: &str = r#"<filter id="more" color-interpolation-filters="sRGB"><feGaussianBlur stdDeviation="1"/></filter></defs>"#;
    let marked = format!("<g {OUTLINED}=");
    let glow_filter = glowing.split("<filter id=\"").nth(1).and_then(|rest| rest.split('"').next()).unwrap();
    let shared = format!(r#"<rect width="4" height="4" filter="url(&#35;{glow_filter})"/>"#);
    let rect = r#"<rect width="4" height="4"/>"#;
    let at_end = |svg: &str| svg.replacen("</g>", &format!("{rect}</g>"), 1);
    let start = glowing.find(&format!("<g {OUTLINED}")).unwrap();
    let group = &glowing[start..start + glowing[start..].find("</g>").unwrap() + "</g>".len()];
    let silhouette = group.rfind("<path ").unwrap();
    let outline = silhouette + "<path d=\"".len();
    let mask = feathered.split("<mask id=\"").nth(1).and_then(|rest| rest.split('"').next()).unwrap();
    let mask_tag = feathered.split_once("<mask ").unwrap().1.split_once('>').unwrap().0;
    let mask_width = mask_tag.split_once(" width=\"").unwrap().1.split_once('"').unwrap().0;
    let moved = format!("{}<path transform=\"translate(9)\" {}", &group[..silhouette], &group[silhouette + "<path ".len()..]);
    let blended = format!("{}<path style=\"mix-blend-mode:screen\" {}", &group[..silhouette], &group[silhouette + "<path ".len()..]);
    // The art, and the layer it is on.
    let art = r##"<rect x="60" y="20" width="80" height="80" fill="#009900" stroke="#0000ff" stroke-width="12" stroke-miterlimit="10"/>"##;
    let layer = "<g id=\"Layer_1\"";
    for (what, svg, changed) in [
        ("wider art in a glow", &glowing, glowing.replace(art, &art.replace("width=\"80\"", "width=\"100\""))),
        ("moved art under a feather", &feathered, feathered.replace(art, &art.replace("x=\"60\"", "x=\"70\""))),
        ("art that a style sheet changes", &glowing, glowing.replace("</defs>", "</defs><style>rect { stroke-width: 24 }</style>")),
        ("round corners from around the group", &feathered, feathered.replace(layer, &format!("{layer} stroke-linejoin=\"round\""))),
        ("half opacity from around the mask", &feathered, feathered.replace("<defs>", "<defs fill-opacity=\"0.5\">")),
        ("art that links to itself", &glowing, glowing.replace(art, &format!(r##"<g id="loop">{art}<use href="#loop"/></g>"##))),
        ("a moved glow", &glowing, glowing.replace(group, &moved)),
        ("a different glow blend", &glowing, glowing.replace(group, &blended)),
        ("a CSS transform", &glowing, glowing.replace(&format!("<g {OUTLINED}="), &format!("<g style=\"transform : scale(1, 0.5)\" {OUTLINED}="))),
        ("two groups with one filter", &glowing, glowing.replace(group, &group.repeat(2))),
        ("art over the glow", &glowing, at_end(&glowing)),
        ("another outline", &glowing, glowing.replace(group, &format!("{}<path d=\"M0 0 {}", &group[..silhouette], &group[outline..]))),
        ("another kind", &glowing, glowing.replace(&format!("{OUTLINED}=\"glow "), &format!("{OUTLINED}=\"other "))),
        ("a mask on more art", &feathered, feathered.replace("</svg>", &format!("<g mask=\"url(#{mask})\">{rect}</g></svg>"))),
        ("another result", &glowing, glowing.replace("result=\"paint\"", "result=\"other\"")),
        ("more in the mask", &feathered, feathered.replace("</mask>", &format!("{rect}</mask>"))),
        ("a narrower mask", &feathered, feathered.replace(mask_tag, &mask_tag.replace(&format!(" width=\"{mask_width}\""), " width=\"50\""))),
        ("a missing mask", &feathered, feathered.replace("<mask id=\"", "<mask id=\"x")),
        ("another blur", &feathered, feathered.replace("<feGaussianBlur in=\"SourceGraphic\"", "<feOffset in=\"SourceGraphic\"")),
        ("another operator", &feathered, feathered.replace(r#"in2="fade" operator="in""#, r#"in2="fade" operator="out""#)),
        ("other mask units", &feathered, feathered.replace("<mask ", r#"<mask maskContentUnits="objectBoundingBox" "#)),
        ("a style on the silhouette", &glowing, glowing.replace("</defs>", "</defs><style>path[pointer-events] { fill: none }</style>")),
        ("a rule for groups with a filter", &glowing, glowing.replace("</defs>", "</defs><style>g[filter] { opacity: 0 }</style>")),
        ("one filter linked by a character reference", &glowing, glowing.replace("</svg>", &format!("{shared}</svg>"))),
        ("a filter on the group", &glowing, glowing.replace("</defs>", BLUR).replace(&marked, &format!("<g filter=\"url(#more)\" {OUTLINED}="))),
    ] {
        assert_ne!(svg, &changed, "{what}: the file is changed");
        let file = if what == "a CSS transform" { evenly_stroked(&changed) } else { changed.clone() };
        for source in [&changed, &as_image(&changed)] {
            let (back, _) = import_with_report(source).unwrap();
            let live = live(&back);
            assert!(!live.iter().any(|f| matches!(f, RasterFx::InnerGlow { .. } | RasterFx::Feather { .. })), "{what}: {live:?}");
            // Without its mask, the group is drawn in other ways.
            if what != "a missing mask" {
                assert_similar(&render_region(&back, back.artboards[0].rect, f64::from(SCALE)), &drawn(&file), 40.0, 0.02);
            }
        }
    }
}

/// The filter of a changed Inner Glow in an SVG image is kept with the image it holds, as in the drawing.
#[test]
fn a_changed_outlined_filter_keeps_its_image_in_an_svg_image() {
    /// A picture of one pixel.
    const PIXEL: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==";
    let glowing = export(&doc(square(StrokeAlign::Center, vec![glow(12.0, "edge", "normal")])), &ExportOptions::default());
    let first = "<feComponentTransfer in=\"SourceAlpha\"";
    let changed = glowing.replacen(first, &format!("<feImage href=\"{PIXEL}\" result=\"unused\"/>{first}"), 1);
    assert_ne!(glowing, changed, "the filter starts otherwise: {glowing}");
    for (what, source) in [("the drawing", changed.clone()), ("an SVG image", as_image(&changed))] {
        let (back, warnings) = import_with_report(&source).unwrap();
        assert!(!warnings.iter().any(|w| w.contains("filter")), "{what}: {warnings:?}");
        let holds_pixel = |fx: &RasterFx| matches!(fx, RasterFx::Pixel(PixelFx::Svg(f)) if f.xml().contains(PIXEL));
        assert!(live(&back).iter().any(holds_pixel), "{what}: {:?}", live(&back));
        assert_similar(&render_region(&back, back.artboards[0].rect, f64::from(SCALE)), &drawn(&changed), 40.0, 0.02);
    }
}

/// The effect of a symbol instance reopens live while the symbol has the art it was written with.
#[test]
fn a_changed_symbol_keeps_the_outlined_effect_of_its_instance() {
    for effect in [feather(12.0), glow(12.0, "edge", "normal")] {
        let mut n = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
        n.appearance.effects.push(effect.clone());
        let mut d = doc(n);
        d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(square(StrokeAlign::Center, vec![])) });
        let svg = export(&d, &ExportOptions::default());
        assert!(svg.contains(OUTLINED) && !svg.contains(KEPT), "{svg}");
        let (_, symbol) = svg.split_once("<symbol ").unwrap();
        let (symbol, _) = symbol.split_once("</symbol>").unwrap();
        assert_eq!(symbol.matches("width=\"80\"").count(), 1, "{svg}");
        let changed = svg.replace(symbol, &symbol.replace("width=\"80\"", "width=\"60\""));
        for (file, reopens) in [(&svg, true), (&changed, false)] {
            let (back, _) = import_with_report(file).unwrap();
            assert_eq!(has_live_effect(&back), reopens, "{}: {file}", effect.id);
            assert_similar(&render_region(&back, back.artboards[0].rect, f64::from(SCALE)), &drawn(file), 40.0, 0.02);
        }
    }
}

/// A comment in a style sheet does not keep an effect from reopening live, whatever it holds. An attribute selector
/// beside it does.
#[test]
fn a_style_sheet_comment_does_not_keep_an_outlined_effect_from_reopening() {
    for effect in [feather(12.0), glow(12.0, "edge", "normal")] {
        let svg = export(&doc(square(StrokeAlign::Center, vec![effect.clone()])), &ExportOptions::default());
        for (sheet, reopens) in [
            ("/* [ */", true),
            ("/* g[id] */ .other { fill: none }", true),
            ("/* [ */ .other[id] { fill: none }", false),
            (".other { fill: url(#a/*) } .other[id] { fill: none }", false),
        ] {
            let (back, _) = import_with_report(&svg.replace("</defs>", &format!("</defs><style>{sheet}</style>"))).unwrap();
            assert_eq!(has_live_effect(&back), reopens, "{}: {sheet}", effect.id);
        }
    }
}

/// A transform or a filter on other art in the file does not keep an effect from reopening live.
#[test]
fn other_art_does_not_keep_an_outlined_effect_from_reopening() {
    for effect in [feather(12.0), glow(12.0, "edge", "normal")] {
        let svg = export(&doc(square(StrokeAlign::Center, vec![effect.clone()])), &ExportOptions::default());
        let other = r#"<style>.other { transform: scale(1, 0.5) }</style><rect class="other" width="4" height="4"/><g transform="scale(1 0.5)"><rect width="4" height="4"/></g>"#;
        let (back, _) = import_with_report(&svg.replace("</svg>", &format!("{other}</svg>"))).unwrap();
        assert_eq!(live(&back), vectorcraft_effects::raster_effects(&[effect]), "{svg}");
    }
}

/// Is an Inner Glow or a Feather of `d` live?
fn has_live_effect(d: &Document) -> bool {
    live(d).iter().any(|f| matches!(f, RasterFx::InnerGlow { .. } | RasterFx::Feather { .. }))
}

/// A `<use>` that stretches an outlined effect keeps its silhouette, also through another `<use>`. One that
/// scales it evenly does not.
#[test]
fn a_stretched_use_of_an_outlined_effect_keeps_its_silhouette() {
    for effect in [feather(12.0), glow(12.0, "edge", "normal")] {
        let svg = export(&doc(square(StrokeAlign::Center, vec![effect.clone()])), &ExportOptions::default());
        assert_eq!(svg.matches("<g id=\"Layer_1\"").count(), 1, "{svg}");
        let copied = |svg: &str, copy: &str| {
            let svg = svg.replace("<g id=\"Layer_1\"", "<defs><g id=\"again\"><use href=\"#Layer_1\"/></g><g id=\"Layer_1\"");
            svg.replace("</svg>", &format!("</defs>{copy}</svg>"))
        };
        for (copy, reopens) in [
            (r##"<use href="#Layer_1" transform="scale(0.5)"/>"##, true),
            (r##"<use href="#Layer_1" transform="scale(1 0.5)"/>"##, false),
            (r##"<use href="#again" transform="scale(1 0.5)"/>"##, false),
        ] {
            let (back, _) = import_with_report(&copied(&svg, copy)).unwrap();
            assert_eq!(has_live_effect(&back), reopens, "{copy}: {:?}", live(&back));
            let file = if reopens { copied(&svg, copy) } else { copied(&evenly_stroked(&svg), copy) };
            assert_similar(&render_region(&back, back.artboards[0].rect, f64::from(SCALE)), &drawn(&file), 40.0, 0.02);
        }
    }
}

/// An SVG image with stretched art of its own does not keep the effects in the image after it from
/// reopening live.
#[test]
fn a_stretched_image_does_not_keep_the_next_one_from_reopening() {
    let stretched =
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><g transform="scale(1 0.5)"><rect width="4" height="4"/></g></svg>"#;
    let first = format!(r#"<image width="4" height="4" href="data:image/svg+xml;base64,{}"/><image "#, base64_encode(stretched.as_bytes()));
    for effect in [feather(12.0), glow(12.0, "edge", "normal")] {
        let svg = export(&doc(square(StrokeAlign::Center, vec![effect.clone()])), &ExportOptions::default());
        let (back, _) = import_with_report(&as_image(&svg).replace("<image ", &first)).unwrap();
        assert_eq!(live(&back), vectorcraft_effects::raster_effects(&[effect]), "{svg}");
    }
}

/// An image element that stretches an SVG scales its effects unevenly, so they keep their silhouette.
#[test]
fn outlined_effects_keep_their_appearance_in_a_stretched_image() {
    for effect in [feather(12.0), glow(12.0, "edge", "normal")] {
        let svg = export(&doc(square(StrokeAlign::Center, vec![effect.clone()])), &ExportOptions::default());
        let stretched = |svg: &str| {
            as_image(svg).replace("<image width=\"200\" height=\"120\"", "<image preserveAspectRatio=\"none\" width=\"200\" height=\"60\"")
        };
        let scaled = |svg: &str| as_image(svg).replace("<image ", "<image transform=\"scale(1 0.5)\" ");
        let even = evenly_stroked(&svg);
        for (source, file) in [(stretched(&svg), stretched(&even)), (scaled(&svg), scaled(&even))] {
            let (back, _) = import_with_report(&source).unwrap();
            assert!(!live(&back).iter().any(|f| matches!(f, RasterFx::InnerGlow { .. } | RasterFx::Feather { .. })), "{}: {source}", effect.id);
            assert_similar(&render_region(&back, back.artboards[0].rect, f64::from(SCALE)), &drawn(&file), 40.0, 0.02);
        }
    }
}

/// A contour gradient is written as an image of the box of its path, which a live effect would follow.
#[test]
fn effects_on_a_contour_fill_keep_the_outline_of_the_path() {
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::rgb(0.0, 0.5, 1.0))];
    let fill = GradientPaint {
        contour: Some(ContourGradient { distance: 5.0, ..Default::default() }),
        ..GradientPaint::new(Gradient::new(GradientKind::Contour, stops))
    };
    for effect in [feather(12.0), glow(12.0, "edge", "normal")] {
        let look = Appearance::basic(Paint::Gradient(Box::new(fill.clone())), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 12.0);
        let mut n = Node::path(NodeId(100), shapes::ellipse(Rect::new(60.0, 20.0, 140.0, 100.0)), look);
        n.appearance.effects.push(effect.clone());
        let svg = export(&doc(n), &ExportOptions::default());
        assert!(svg.contains(KEPT), "{}: {svg}", effect.id);
        let (back, _) = import_with_report(&svg).unwrap();
        assert_similar(&render_region(&back, back.artboards[0].rect, f64::from(SCALE)), &drawn(&svg), 40.0, 0.02);
    }
}

/// An opaque green pixel encoded as PNG.
fn green_pixel() -> Vec<u8> {
    let mut png = Vec::new();
    let green = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(1, 1, image::Rgba([0, 128, 0, 255])));
    green.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    png
}

/// The glow of an image comes from its pixels, which a silhouette of the frame is not: the file keeps the
/// filter of the image with its stroke, and a warning says where that differs from the canvas.
#[test]
fn an_inner_glow_on_a_stroked_image_is_reported() {
    let png = green_pixel();
    for stroked in [false, true] {
        let mut d = Document::new(200.0, 120.0);
        d.images.insert("green".into(), ImageBlob::new("image/png", png.clone()));
        let xf = Affine::translate((60.0, 20.0)) * Affine::scale(80.0);
        let frame = ImageObject { key: "green".into(), width: 1, height: 1, xf, link: None, placement: Default::default(), pixels: None };
        let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(frame)));
        if stroked {
            n.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 12.0)));
        }
        n.appearance.effects.push(glow(8.0, "edge", "normal"));
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        let out = export_full(&d, &ExportOptions::default(), None);
        assert!(!out.svg.contains(OUTLINED), "{}", out.svg);
        assert_eq!(out.warnings.len(), usize::from(stroked), "{:?}", out.warnings);
    }
}

/// Two objects blend in a glowing group as they do on the canvas, as nothing isolates the group.
#[test]
fn a_glowing_group_still_blends_with_the_art_below() {
    let mut d = doc(square(StrokeAlign::Center, vec![]));
    let mut over = square(StrokeAlign::Center, vec![]);
    over.blend = BlendMode::Multiply;
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(over)]);
    group.appearance.effects.push(glow(4.0, "edge", "normal"));
    d.insert(Some(d.layers[0].id), 1, group).unwrap();
    let svg = export(&d, &ExportOptions::default());
    assert!(svg.contains(OUTLINED), "{svg}");
    let (canvas, file) = (render_artboard(&d), drawn(&svg));
    let (c, f) = (canvas.over_white(100, 60), file.over_white(100 * SCALE, 60 * SCALE));
    assert!(apart(c, f) <= 3, "canvas {c:?}, file {f:?}\n{svg}");
}

/// The glow of an isolated object does not blend with the art below it: yellow multiplied by blue would
/// be black.
#[test]
fn the_glow_of_an_isolated_object_blends_in_the_object_alone() {
    let blue = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
    let mut d = doc(Node::path(NodeId(100), shapes::rectangle(Rect::new(40.0, 10.0, 160.0, 110.0)), blue));
    let mut frame = square(StrokeAlign::Inside, vec![glow(40.0, "edge", "multiply")]);
    frame.appearance.items.remove(0);
    frame.appearance.stroke_mut().unwrap().width = 4.0;
    (frame.id, frame.isolate) = (d.alloc_id(), true);
    d.insert(Some(d.layers[0].id), 1, frame).unwrap();
    let svg = export(&d, &ExportOptions::default());
    assert!(svg.contains(OUTLINED), "{svg}");
    let (canvas, file) = (render_artboard(&d), drawn(&svg));
    // 7 points inside the path, where the object has no paint but the glow.
    let (c, f) = (canvas.over_white(67, 60), file.over_white(67 * SCALE, 60 * SCALE));
    assert!(f[0] > 60, "the glow is yellow over the blue: {f:?}\n{svg}");
    assert!(apart(c, f) <= 40, "canvas {c:?}, file {f:?}\n{svg}");
}
