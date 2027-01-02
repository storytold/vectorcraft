//! Group, layer, type and image appearance through commands: their own fills, strokes and effects,
//! the Contents (Characters) slot, `target: "contents"`, Target Contents and effects on layers.

use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Node, NodeKind};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

/// A selected group of two 40×40 squares at (20, 20) and (100, 20) → (group, [members]).
fn group(s: &mut Session) -> (NodeId, [NodeId; 2]) {
    let a = id_of(&run(s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 40, "height": 40})));
    let b = id_of(&run(s, "shape.rectangle", json!({"x": 100, "y": 20, "width": 40, "height": 40})));
    run(s, "select.set", json!({"ids": [a.0, b.0]}));
    run(s, "paint.setFill", json!({"color": "#ff0000"}));
    (id_of(&run(s, "object.group", json!({}))), [a, b])
}

fn pixel(s: &Session, x: u32, y: u32) -> [u8; 4] {
    let doc = s.doc().unwrap().doc.clone();
    let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    vectorcraft_render::Renderer::new().render(&doc, 200, 200, craft_geom::Affine::IDENTITY, &opts).pixel(x, y)
}

const GREEN: [u8; 4] = [0, 255, 0, 255];
const RED: [u8; 4] = [255, 0, 0, 255];

#[test]
fn a_group_fill_paints_both_members_and_the_contents_slot_moves() {
    let mut s = session();
    let (g, [a, _]) = group(&mut s);
    run(&mut s, "appearance.addFill", json!({}));
    run(&mut s, "paint.setFill", json!({"color": "#00ff00", "item": 0}));
    let n = node(&s, g);
    assert_eq!((n.appearance.items.len(), n.appearance.contents_at()), (1, 0));
    // The members keep their own fill; the group's paints over both of them.
    assert_eq!(node(&s, a).appearance.fill_paint(), Paint::solid(Color::from_hex("#ff0000").unwrap()));
    assert_eq!((pixel(&s, 40, 40), pixel(&s, 120, 40), pixel(&s, 80, 40)), (GREEN, GREEN, [255; 4]));
    // Contents above the fill: the members show again; one undo step brings it back.
    assert_eq!(run(&mut s, "appearance.moveItem", json!({"from": "contents", "to": 1}))["contents"], 1);
    assert_eq!((node(&s, g).appearance.contents_index, pixel(&s, 40, 40)), (Some(1), RED));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(pixel(&s, 40, 40), GREEN);
    // A stroke dragged under the contents in one step with `contents`.
    run(&mut s, "appearance.addStroke", json!({}));
    run(&mut s, "appearance.moveItem", json!({"from": 1, "to": 0, "contents": 1}));
    let ap = node(&s, g).appearance;
    assert!(!ap.items[0].is_fill() && ap.contents_at() == 1, "{ap:?}");
    // Paths have no Contents row.
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    assert!(s.execute("appearance.moveItem", &json!({"from": "contents", "to": 1})).is_err());
}

#[test]
fn ungroup_leaves_the_groups_opacity_with_the_group() {
    let mut s = session();
    let red = id_of(&run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 60, "height": 40})));
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    let blue = id_of(&run(&mut s, "shape.rectangle", json!({"x": 100, "y": 20, "width": 60, "height": 40})));
    run(&mut s, "paint.setFill", json!({"color": "#0000ff"}));
    run(&mut s, "object.setProps", json!({"ids": [blue.0], "opacity": 40}));
    run(&mut s, "select.set", json!({"ids": [red.0, blue.0]}));
    let g = id_of(&run(&mut s, "object.group", json!({})));
    run(&mut s, "object.setProps", json!({"ids": [g.0], "opacity": 50}));
    run(&mut s, "object.ungroup", json!({}));
    // Each member keeps its own opacity: the red square is opaque again and the blue one stays at 40%.
    assert!((node(&s, red).opacity - 1.0).abs() < 1e-6, "{}", node(&s, red).opacity);
    assert!((node(&s, blue).opacity - 0.4).abs() < 1e-6, "{}", node(&s, blue).opacity);
    assert_eq!(pixel(&s, 40, 40), RED);
    // One undo step brings the group back at 50%.
    run(&mut s, "edit.undo", json!({}));
    assert!((node(&s, g).opacity - 0.5).abs() < 1e-6);
    assert!((node(&s, red).opacity - 1.0).abs() < 1e-6);
}

#[test]
fn appearance_commands_target_the_object_or_its_contents() {
    let mut s = session();
    let (g, [a, b]) = group(&mut s);
    let before = node(&s, a).appearance.items.len();
    run(&mut s, "appearance.addStroke", json!({"target": "contents"}));
    assert_eq!((node(&s, a).appearance.items.len(), node(&s, b).appearance.items.len()), (before + 1, before + 1));
    assert!(node(&s, g).appearance.items.is_empty());
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "target": "contents"}));
    assert_eq!((node(&s, a).appearance.effects.len(), node(&s, g).appearance.effects.len()), (1, 0));
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow"}));
    assert_eq!(node(&s, g).appearance.effects.len(), 1);
    assert!(s.execute("appearance.addFill", &json!({"target": "inside"})).is_err());
    // Target Contents selects the members (what double-clicking the Contents row does).
    assert_eq!(run(&mut s, "appearance.targetContents", json!({}))["ids"], json!([a.0, b.0]));
    assert_eq!(s.doc().unwrap().selection.objects, vec![a, b]);
    assert!(s.execute("appearance.targetContents", &json!({})).is_err(), "paths have no members");
}

/// `transparency.set {target: "contents"}` changes the members of a selected or given group, without a row or
/// with one, and the group keeps its own values. `target: "object"` changes the group. One Undo takes each back.
#[test]
fn transparency_goes_to_the_group_or_its_contents() {
    for given in [false, true] {
        for (item, target) in [(None, "contents"), (Some(Value::Null), "contents"), (Some(json!(0)), "contents"), (None, "object")] {
            let mut s = session();
            let (g, [a, b]) = group(&mut s);
            let mut p = json!({"target": target, "opacity": 40, "isolate": true});
            if let Some(item) = &item {
                p["item"] = item.clone();
            }
            if given {
                run(&mut s, "select.none", json!({}));
                p["ids"] = json!([g.0]);
            }
            let before = s.doc().unwrap().doc.clone();
            let steps = s.doc().unwrap().history.undo.len();
            run(&mut s, "transparency.set", p.clone());
            let values = |id| {
                let n = node(&s, id);
                (n.opacity, n.appearance.items.first().map_or(1.0, |it| it.opacity()), n.isolate)
            };
            let kept = (1.0, 1.0, false);
            let set = if item == Some(json!(0)) { (1.0, 0.4, true) } else { (0.4, 1.0, true) };
            let (group, members) = if target == "contents" { (kept, set) } else { (set, kept) };
            assert_eq!([values(g), values(a), values(b)], [group, members, members], "{p}");
            assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{p}");
            run(&mut s, "edit.undo", json!({}));
            assert!(s.doc().unwrap().doc == before, "{p}");
        }
    }
}

/// While the opacity mask of a group is edited, `transparency.set {target: "contents"}` without `ids` changes the
/// members of the masked group, not the group and not the mask's art. A bad `target` is refused then too.
#[test]
fn transparency_of_contents_goes_into_the_masked_group() {
    let mut s = session();
    let (g, [a, b]) = group(&mut s);
    assert_eq!(run(&mut s, "transparency.makeOpacityMask", json!({}))["editing"], true);
    let art = id_of(&run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 40, "height": 40})));
    run(&mut s, "transparency.set", json!({"target": "contents", "opacity": 40}));
    assert_eq!([g, a, b, art].map(|id| node(&s, id).opacity), [1.0, 0.4, 0.4, 1.0]);
    let before = s.doc().unwrap().doc.clone();
    assert!(s.execute("transparency.set", &json!({"target": "inside", "opacity": 30})).is_err());
    assert!(s.doc().unwrap().doc == before);
}

/// The contents of a targeted layer are its visible, unlocked objects, also while the layer's opacity mask is
/// edited. A layer given by id changes its locked and hidden objects too.
#[test]
fn transparency_of_a_layers_contents_leaves_locked_objects() {
    for (masked, given, flag, value) in [
        (false, false, "locked", true),
        (false, false, "visible", false),
        (true, false, "locked", true),
        (true, false, "visible", false),
        (false, true, "locked", true),
        (false, true, "visible", false),
        (true, true, "locked", true),
    ] {
        let mut s = session();
        let (_, [a, b]) = group(&mut s);
        run(&mut s, "object.setProps", json!({"ids": [b.0], flag: value}));
        let layer = s.doc().unwrap().doc.layers[0].id;
        run(&mut s, "layer.target", json!({"id": layer.0}));
        if masked {
            assert_eq!(run(&mut s, "transparency.makeOpacityMask", json!({}))["editing"], true);
        }
        let mut p = json!({"target": "contents", "opacity": 40});
        if given {
            p["ids"] = json!([layer.0]);
        }
        run(&mut s, "transparency.set", p);
        let kept = if given { 0.4 } else { 1.0 };
        assert_eq!([layer, a, b].map(|id| node(&s, id).opacity), [1.0, 0.4, kept], "masked: {masked}, given: {given}, {flag}");
    }
}

/// `transparency.set` refuses an id that is not in the document with `target: "contents"` too, and changes nothing.
#[test]
fn transparency_of_contents_refuses_an_unknown_id() {
    let mut s = session();
    let (g, _) = group(&mut s);
    let before = s.doc().unwrap().doc.clone();
    for ids in [json!([g.0, 9999]), json!([9999])] {
        let e = s.execute("transparency.set", &json!({"ids": ids, "target": "contents", "opacity": 40})).unwrap_err();
        assert_eq!(e.to_string(), "invalid parameters for `transparency.set`: no such object id 9999", "{ids}");
        assert!(s.doc().unwrap().doc == before, "{ids}");
    }
}

#[test]
fn effects_and_fills_apply_to_layers_by_id() {
    let mut s = session();
    let (g, _) = group(&mut s);
    let layer = s.doc().unwrap().doc.layers[0].id;
    run(&mut s, "select.none", json!({}));
    let r = run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "ids": [layer.0]}));
    assert_eq!(r["ids"], json!([layer.0]));
    run(&mut s, "appearance.addFill", json!({"ids": [layer.0]}));
    let l = node(&s, layer);
    assert_eq!((l.appearance.effects.len(), l.appearance.items.len()), (1, 1));
    assert!(node(&s, g).appearance.effects.is_empty());
    // Two undo steps take both off again.
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(node(&s, layer).appearance, vectorcraft_doc::Appearance::default());
    // Nothing selected and no ids: an error, not a silent no-op.
    assert!(s.execute("appearance.addFill", &json!({})).is_err());
}

#[test]
fn type_fills_go_above_or_below_the_characters() {
    let mut s = session();
    let t = id_of(&run(&mut s, "text.create", json!({"x": 20, "y": 100, "text": "Hi"})));
    run(&mut s, "select.set", json!({"ids": [t.0]}));
    // A new fill on type copies its characters' fill (it has none of its own).
    run(&mut s, "appearance.addFill", json!({}));
    let n = node(&s, t);
    let NodeKind::Text(tx) = &n.kind else { panic!("type") };
    assert_eq!(n.appearance.fill_paint(), tx.runs[0].style.fill);
    run(&mut s, "appearance.moveItem", json!({"from": "contents", "to": 1}));
    assert_eq!(node(&s, t).appearance.contents_at(), 1);
}

#[test]
fn an_effect_on_the_types_own_stroke_exports_as_the_offset_outline() {
    let mut s = session();
    let t = id_of(&run(&mut s, "text.create", json!({"x": 20, "y": 100, "text": "Hi"})));
    run(&mut s, "select.set", json!({"ids": [t.0]}));
    run(&mut s, "appearance.addStroke", json!({}));
    run(&mut s, "paint.setStroke", json!({"color": "#ff0000", "item": 0}));
    run(&mut s, "appearance.moveItem", json!({"from": "contents", "to": 1}));
    run(&mut s, "effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": 4}, "item": 0}));
    let doc = s.doc().unwrap().doc.clone();
    let svg = vectorcraft_svg::export(&doc, &Default::default());
    // The stroke is one path below the characters, which stay type.
    assert_eq!((svg.matches("<path").count(), svg.matches("<text").count()), (1, 1), "{svg}");
    assert!(svg.find("<path") < svg.find("<text"), "{svg}");
    // The stroke's outline lies 4 pt outside the glyphs on every side.
    let glyphs = vectorcraft_render::effects::outline_text(&node(&s, t)).unwrap().geometric_bounds().unwrap();
    let baked = vectorcraft_render::effects::bake_document(&doc).unwrap();
    let n = baked.node(t).unwrap();
    let [stroke, letters] = n.children().unwrap().as_slice() else { panic!("the stroke and the characters: {n:?}") };
    assert!(matches!(letters.kind, NodeKind::Text(_)), "{letters:?}");
    let b = stroke.geometric_bounds().unwrap();
    let off = [glyphs.x0 - b.x0, glyphs.y0 - b.y0, b.x1 - glyphs.x1, b.y1 - glyphs.y1];
    assert!(off.iter().all(|o| (o - 4.0).abs() < 0.5), "{off:?}");
}

#[test]
fn type_with_an_inline_graphic_stays_type_when_its_own_stroke_has_an_effect() {
    let mut s = session();
    run(&mut s, "shape.ellipse", json!({"x": 150, "y": 150, "width": 10, "height": 10}));
    run(&mut s, "symbol.new", json!({"name": "Dot"}));
    run(&mut s, "edit.clear", json!({}));
    let t = id_of(&run(&mut s, "text.create", json!({"x": 20, "y": 100, "text": "Hi"})));
    run(&mut s, "text.insertInline", json!({"id": t.0, "at": 0, "symbol": "Dot"}));
    run(&mut s, "select.set", json!({"ids": [t.0]}));
    run(&mut s, "appearance.addStroke", json!({}));
    run(&mut s, "paint.setStroke", json!({"color": "#ff0000", "item": 0}));
    run(&mut s, "effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": 4}, "item": 0}));
    // Exports keep it as type, with its inline graphic.
    let baked = vectorcraft_render::effects::bake_document(&s.doc().unwrap().doc).unwrap();
    assert!(matches!(baked.node(t).unwrap().kind, NodeKind::Text(_)));
}

/// A selected 30×30 red image placed with its frame from (50, 50) to (80, 80).
fn image(s: &mut Session) -> NodeId {
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_pixel(30, 30, image::Rgba([255, 0, 0, 255]))).into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    let r = run(s, "file.place", json!({"name": "red.png", "dataBase64": vectorcraft_format::base64_encode(&png), "at": [65, 65]}));
    NodeId(r["ids"][0].as_u64().unwrap())
}

#[test]
fn new_image_fills_and_strokes_go_below_the_image() {
    let mut s = session();
    let im = image(&mut s);
    run(&mut s, "appearance.addStroke", json!({}));
    run(&mut s, "appearance.addFill", json!({}));
    // Each lands right below the Contents row: [stroke, fill | image].
    let ap = node(&s, im).appearance;
    assert!(!ap.items[0].is_fill() && ap.items[1].is_fill() && ap.contents_at() == 2, "{ap:?}");
    assert_eq!(run(&mut s, "appearance.moveItem", json!({"from": "contents", "to": 1}))["contents"], 1);
    assert_eq!(node(&s, im).appearance.contents_at(), 1);
    // The active row above the image stays active when a new item goes in below it.
    run(&mut s, "appearance.setActiveItem", json!({"index": 1}));
    run(&mut s, "appearance.addStroke", json!({}));
    assert_eq!(s.appearance_item(), Some(2));
    assert!(node(&s, im).appearance.items[2].is_fill());
}

#[test]
fn an_images_stroke_with_outline_object_draws_exports_and_expands_along_its_frame() {
    let mut s = session();
    let im = image(&mut s);
    run(&mut s, "appearance.addStroke", json!({}));
    run(&mut s, "appearance.setItem", json!({"index": 0, "weight": 4, "color": "#000000"}));
    // Without an effect the stroke draws nothing, and Use Preview Bounds measures the frame.
    assert_eq!(pixel(&s, 49, 65), [255; 4]);
    s.prefs.use_preview_bounds = true;
    assert_eq!(s.transform_bounds(&[im]), Some(craft_geom::Rect::new(50.0, 50.0, 80.0, 80.0)));
    assert!(s.execute("effect.expandAppearance", &json!({})).is_err());
    run(&mut s, "effect.apply", json!({"effect": "path.outlineObject", "item": 0}));
    // Under the image, the stroke's outer 2 pt shows.
    assert_eq!((pixel(&s, 48, 65), pixel(&s, 49, 65), pixel(&s, 51, 65)), ([0, 0, 0, 255], [0, 0, 0, 255], RED));
    assert_eq!(pixel(&s, 47, 65), [255; 4]);
    // SVG and PDF hold the image and the frame stroked 4 pt.
    let doc = s.doc().unwrap().doc.clone();
    let svg = vectorcraft_svg::export(&doc, &Default::default());
    assert!(svg.contains("<image") && svg.contains("stroke-width=\"4\""), "{svg}");
    let back = vectorcraft_pdf::import(&vectorcraft_pdf::export(&doc, &Default::default()).unwrap()).unwrap();
    let (mut images, mut frames) = (0, 0);
    for l in &back.layers {
        l.walk(&mut |n| {
            images += usize::from(matches!(n.kind, NodeKind::Image(_)));
            let framed = n.geometric_bounds().is_some_and(|b| [b.x0 - 50.0, b.y0 - 50.0, b.x1 - 80.0, b.y1 - 80.0].iter().all(|d| d.abs() < 0.01));
            frames += usize::from(matches!(n.kind, NodeKind::Path { .. }) && framed && (n.appearance.stroke_width() - 4.0).abs() < 0.01);
        });
    }
    assert_eq!((images, frames), (1, 1));
    // Expand Appearance leaves the frame, stroked 4 pt, below the image, in one step (the stroke
    // stays a stroke for Object › Expand to outline, #3089).
    let undo = s.doc().unwrap().history.undo.len();
    run(&mut s, "effect.expandAppearance", json!({}));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    let n = node(&s, im);
    let kids = n.children().unwrap();
    assert_eq!(kids.len(), 2, "{n:?}");
    assert!(matches!(kids[1].kind, NodeKind::Image(_)), "{n:?}");
    let frame = kids[0].visual_bounds().unwrap();
    assert!((frame.x0 - 48.0).abs() < 0.01 && (frame.x1 - 82.0).abs() < 0.01, "{frame:?}");
    assert_eq!(kids[0].appearance.stroke_paint(), Paint::solid(Color::BLACK));
    assert_eq!(kids[0].appearance.stroke_width(), 4.0);
    assert!(kids[0].appearance.fill_paint().is_none());
}

/// A 100×100 PNG, transparent but for an opaque red disc of radius 30 in its middle.
fn disc_png() -> Vec<u8> {
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_fn(100, 100, |x, y| {
            let r = (f64::from(x) + 0.5 - 50.0).hypot(f64::from(y) + 0.5 - 50.0);
            image::Rgba([255, 0, 0, if r <= 30.0 { 255 } else { 0 }])
        }))
        .into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    png
}

#[test]
fn an_images_stroke_with_outline_object_follows_its_opaque_area() {
    let mut s = session();
    // The frame runs from 50 to 150, the disc from 70 to 130.
    let r = run(&mut s, "file.place", json!({"name": "disc.png", "dataBase64": vectorcraft_format::base64_encode(&disc_png()), "at": [100, 100]}));
    let im = NodeId(r["ids"][0].as_u64().unwrap());
    run(&mut s, "appearance.addStroke", json!({}));
    run(&mut s, "appearance.setItem", json!({"index": 0, "weight": 8, "color": "#000000"}));
    run(&mut s, "effect.apply", json!({"effect": "path.outlineObject", "item": 0}));
    // Under the image, the stroke's outer 4 pt shows around the disc, from 66 to 70; nothing runs
    // along the frame.
    let shade = |s: &Session, x: u32, y: u32| match pixel(s, x, y) {
        p if p == RED => "red",
        [r, g, b, _] if r.max(g).max(b) < 40 => "black",
        [r, g, b, _] if r.min(g).min(b) > 215 => "white",
        p => panic!("({x}, {y}) is {p:?}"),
    };
    assert_eq!([shade(&s, 64, 100), shade(&s, 67, 100), shade(&s, 100, 100), shade(&s, 100, 132)], ["white", "black", "red", "black"]);
    assert_eq!([shade(&s, 49, 100), shade(&s, 52, 100)], ["white", "white"]);
    // SVG and PDF hold the disc's outline stroked 8 pt.
    let doc = s.doc().unwrap().doc.clone();
    let disc = |b: craft_geom::Rect| [b.x0 - 70.0, b.y0 - 70.0, b.x1 - 130.0, b.y1 - 130.0].iter().all(|d| d.abs() < 0.5);
    let svg = vectorcraft_svg::export(&doc, &Default::default());
    assert!(svg.contains("<image") && svg.contains("stroke-width=\"8\""), "{svg}");
    let back = vectorcraft_pdf::import(&vectorcraft_pdf::export(&doc, &Default::default()).unwrap()).unwrap();
    let mut outlines = 0;
    for l in &back.layers {
        l.walk(&mut |n| {
            let stroked = (n.appearance.stroke_width() - 8.0).abs() < 0.01;
            outlines += usize::from(matches!(n.kind, NodeKind::Path { .. }) && stroked && n.geometric_bounds().is_some_and(disc));
        });
    }
    assert_eq!(outlines, 1);
    // Expand Appearance leaves the disc's outline below the image.
    run(&mut s, "effect.expandAppearance", json!({}));
    let n = node(&s, im);
    let kids = n.children().unwrap();
    assert!(kids.len() == 2 && matches!(kids[1].kind, NodeKind::Image(_)), "{n:?}");
    assert!(disc(kids[0].geometric_bounds().unwrap()), "{:?}", kids[0].geometric_bounds());
    run(&mut s, "edit.undo", json!({}));
    // An Offset Path of 3 pt after Outline Object moves the stroke 3 pt out: it shows from 63 to 70.
    run(&mut s, "effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": 3}, "item": 0}));
    assert_eq!([shade(&s, 61, 100), shade(&s, 64, 100)], ["white", "black"]);
    // Relinked to an opaque image, the stroke follows the frame 3 pt out: it shows from 43 to 50.
    let dir = vectorcraft_testkit::TempDir::new("outline-object-relink");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("opaque.png");
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_pixel(100, 100, image::Rgba([255, 0, 0, 255]))).into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    std::fs::write(&path, png).unwrap();
    run(&mut s, "links.relink", json!({"ids": [im.0], "path": path}));
    assert_eq!([shade(&s, 41, 100), shade(&s, 45, 100), shade(&s, 64, 100)], ["white", "black", "red"]);
}

#[test]
fn an_images_outline_object_stroke_exports_selects_and_measures_along_its_opaque_area() {
    let mut s = session();
    // The frame runs from 50 to 150, the disc from 70 to 130.
    let r = run(&mut s, "file.place", json!({"name": "disc.png", "dataBase64": vectorcraft_format::base64_encode(&disc_png()), "at": [100, 100]}));
    let im = NodeId(r["ids"][0].as_u64().unwrap());
    run(&mut s, "appearance.addStroke", json!({}));
    run(&mut s, "appearance.setItem", json!({"index": 0, "weight": 20, "color": "#000000"}));
    run(&mut s, "effect.apply", json!({"effect": "path.outlineObject", "item": 0}));
    // EPS and the PDF-compatible .ai draw the disc's outline stroked 20 pt, 20 pt inside the
    // image's frame on each side (EPS moves the art to its bounding box).
    let disc_outlines = |d: &vectorcraft_doc::Document| {
        let mut frame = None;
        d.walk(|c| {
            if matches!(c.kind, NodeKind::Image(_)) {
                frame = c.geometric_bounds();
            }
        });
        let f = frame.unwrap();
        let mut n = 0;
        d.walk(|c| {
            let disc =
                |b: craft_geom::Rect| [b.x0 - f.x0 - 20.0, b.y0 - f.y0 - 20.0, f.x1 - b.x1 - 20.0, f.y1 - b.y1 - 20.0].iter().all(|d| d.abs() < 0.6);
            let stroked = (c.appearance.stroke_width() - 20.0).abs() < 0.01;
            n += usize::from(matches!(c.kind, NodeKind::Path { .. }) && stroked && c.geometric_bounds().is_some_and(disc));
        });
        n
    };
    let saved = |s: &mut Session, p: Value| vectorcraft_format::base64_decode(run(s, "file.saveCopy", p)["dataBase64"].as_str().unwrap()).unwrap();
    let eps = saved(&mut s, json!({"format": "eps", "previewFormat": "none", "thumbnails": false}));
    assert_eq!(disc_outlines(&vectorcraft_eps::import_with(&eps, false).unwrap().document), 1);
    let ai = saved(&mut s, json!({"format": "ai"}));
    assert_eq!(disc_outlines(&crate::cmd::fileio::page_document(&ai, 0, &Default::default()).unwrap().0), 1);
    // An Offset Path of 30 pt after Outline Object: the stroke runs round a circle of radius 60,
    // from 30 to 50 on the left, where along the frame it would run from 10 to 30.
    run(&mut s, "effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": 30}, "item": 0}));
    assert_eq!((pixel(&s, 35, 100), pixel(&s, 15, 100)), ([0, 0, 0, 255], [255; 4]));
    run(&mut s, "select.none", json!({}));
    assert_eq!(click(&mut s, 35.0, 100.0), [im]);
    run(&mut s, "select.none", json!({}));
    assert!(click(&mut s, 15.0, 100.0).is_empty());
    // Use Preview Bounds measures the stroke round the circle.
    s.prefs.use_preview_bounds = true;
    let b = s.transform_bounds(&[im]).unwrap();
    assert!([b.x0 - 30.0, b.y0 - 30.0, b.x1 - 170.0, b.y1 - 170.0].iter().all(|d| d.abs() < 1.0), "{b:?}");
}

/// Click with the Selection tool at (x, y) on a 100% view: what is selected afterwards.
fn click(s: &mut Session, x: f64, y: f64) -> Vec<NodeId> {
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    for k in [vectorcraft_tools::PointerKind::Down, vectorcraft_tools::PointerKind::Up] {
        s.pointer(&vectorcraft_tools::PointerEvent::new(k, x, y), v).unwrap();
    }
    s.active().unwrap().selection.objects.clone()
}

#[test]
fn a_click_on_an_images_stroke_or_fill_outside_its_frame_selects_the_image() {
    let mut s = session();
    let im = image(&mut s);
    // A 4 pt stroke 12 pt outside the frame: it paints from x 36 to 40, the frame starts at 50.
    run(&mut s, "appearance.addStroke", json!({}));
    run(&mut s, "appearance.setItem", json!({"index": 0, "weight": 4, "color": "#000000"}));
    run(&mut s, "effect.apply", json!({"effect": "path.outlineObject", "item": 0}));
    run(&mut s, "effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": 12}, "item": 0}));
    assert_eq!(pixel(&s, 38, 65), [0, 0, 0, 255]);
    run(&mut s, "select.none", json!({}));
    assert_eq!(click(&mut s, 38.0, 65.0), [im]);
    // Between the stroke and the frame, and outside the stroke, nothing paints.
    run(&mut s, "select.none", json!({}));
    assert!(click(&mut s, 45.0, 65.0).is_empty());
    assert!(click(&mut s, 30.0, 65.0).is_empty());
    // A fill that Convert to Shape makes 9 pt larger than the frame on each side.
    run(&mut s, "select.set", json!({"ids": [im.0]}));
    run(&mut s, "appearance.addFill", json!({}));
    run(&mut s, "paint.setFill", json!({"color": "#00ff00", "item": 1}));
    run(&mut s, "effect.apply", json!({"effect": "convertToShape.rectangle", "item": 1}));
    assert_eq!(pixel(&s, 44, 65), GREEN);
    run(&mut s, "select.none", json!({}));
    assert_eq!(click(&mut s, 44.0, 65.0), [im]);
    // In a group, the stroke selects the group.
    let r = id_of(&run(&mut s, "shape.rectangle", json!({"x": 120, "y": 120, "width": 20, "height": 20})));
    run(&mut s, "select.set", json!({"ids": [im.0, r.0]}));
    let g = id_of(&run(&mut s, "object.group", json!({})));
    run(&mut s, "select.none", json!({}));
    assert_eq!(click(&mut s, 38.0, 65.0), [g]);
}

#[test]
fn a_click_on_the_copy_of_an_images_stroke_that_a_transform_effect_makes_selects_the_image() {
    let mut s = session();
    let im = image(&mut s);
    run(&mut s, "appearance.addStroke", json!({}));
    run(&mut s, "appearance.setItem", json!({"index": 0, "weight": 4, "color": "#000000"}));
    run(&mut s, "effect.apply", json!({"effect": "path.outlineObject", "item": 0}));
    // One copy 60 pt to the right: its stroke paints from x 138 to 142 on the right.
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"moveH": 60, "copies": 1}, "item": null}));
    assert_eq!(pixel(&s, 141, 65), [0, 0, 0, 255]);
    run(&mut s, "select.none", json!({}));
    assert_eq!(click(&mut s, 141.0, 65.0), [im]);
    run(&mut s, "select.none", json!({}));
    assert!(click(&mut s, 147.0, 65.0).is_empty());
}

#[test]
fn group_appearance_round_trips_and_expands() {
    let mut s = session();
    let (g, _) = group(&mut s);
    run(&mut s, "appearance.addFill", json!({}));
    run(&mut s, "appearance.addStroke", json!({}));
    run(&mut s, "appearance.moveItem", json!({"from": "contents", "to": 1}));
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"moveV": 50}}));
    let doc = s.doc().unwrap().doc.clone();
    let back = vectorcraft_format::load(&vectorcraft_format::save(&doc, false)).unwrap();
    assert_eq!(back.node(g).unwrap().appearance, doc.node(g).unwrap().appearance);
    assert_eq!(back.node(g).unwrap().appearance.contents_index, Some(1));
    // Expand Appearance: the fill and stroke become paths below and above the moved members.
    run(&mut s, "effect.expandAppearance", json!({}));
    let n = node(&s, g);
    assert!(n.appearance.items.is_empty() && n.appearance.effects.is_empty());
    let ch = n.children().unwrap();
    assert_eq!(ch.len(), 4, "fill, two members, stroke");
    // Each is a group of one path per member (sharing the item's opacity and blend mode); the
    // stroke's paths are stroked by it (#3089).
    let first = |n: &Node| n.children().unwrap()[0].appearance.items[0].is_fill();
    assert!(first(&ch[0]) && !first(&ch[3]) && ch[0].children().unwrap().len() == 2);
    let stroked = ch[3].children().unwrap()[0].visual_bounds().unwrap();
    assert!((stroked.width() - 41.0).abs() < 0.1, "{stroked:?}");
    // Moved down 50 pt; the 1 pt stroke reaches half a point beyond.
    assert!((n.visual_bounds().unwrap().y0 - 69.5).abs() < 1e-6);
}

/// Type in a group with a geometry effect exports and expands with its look.
#[test]
fn type_in_a_group_with_a_geometry_effect_exports_and_expands_with_its_look() {
    let mut s = session();
    let square = id_of(&run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 40, "height": 40})));
    let t = id_of(&run(&mut s, "text.create", json!({"x": 20, "y": 100, "text": "Hi"})));
    run(&mut s, "transparency.set", json!({"ids": [t.0], "opacity": 50}));
    run(&mut s, "select.set", json!({"ids": [square.0, t.0]}));
    let g = id_of(&run(&mut s, "object.group", json!({})));
    run(&mut s, "effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": 0}}));
    // SVG export writes the type's outlines at its opacity, and none of them while it is hidden.
    let svg = |s: &Session| vectorcraft_svg::export(&s.doc().unwrap().doc, &Default::default());
    let shown = svg(&s);
    assert!(!shown.contains("<text") && shown.contains("opacity=\"0.5\""), "{shown}");
    run(&mut s, "select.set", json!({"ids": [t.0]}));
    run(&mut s, "object.hide", json!({}));
    let hidden = svg(&s);
    assert_eq!(vectorcraft_testkit::svg_shapes(&hidden) + 1, vectorcraft_testkit::svg_shapes(&shown), "{hidden}");
    // Expand Appearance keeps the type's opacity and visibility on its outlines.
    run(&mut s, "select.set", json!({"ids": [g.0]}));
    run(&mut s, "effect.expandAppearance", json!({}));
    let n = node(&s, g);
    let outlines = &n.children().unwrap()[1];
    assert!(!matches!(outlines.kind, NodeKind::Text(_)) && (outlines.opacity - 0.5).abs() < 1e-6 && !outlines.visible, "{outlines:?}");
}

/// Hidden type with a geometry effect (Offset Path) is left out of SVG export.
#[test]
fn hidden_type_with_a_geometry_effect_is_left_out_of_svg_export() {
    let mut s = session();
    let t = id_of(&run(&mut s, "text.create", json!({"x": 20, "y": 100, "text": "Hi"})));
    run(&mut s, "effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": 0}, "ids": [t.0]}));
    let svg = |s: &Session| vectorcraft_svg::export(&s.doc().unwrap().doc, &Default::default());
    let shown = svg(&s);
    run(&mut s, "select.set", json!({"ids": [t.0]}));
    run(&mut s, "object.hide", json!({}));
    let hidden = svg(&s);
    assert_eq!((vectorcraft_testkit::svg_shapes(&shown), vectorcraft_testkit::svg_shapes(&hidden)), (1, 0), "{hidden}");
}

/// A selected group whose stack is, in paint order (bottom first), `F0 S1 FA S3` with the Contents
/// row above the bottom two: listed top-down `S3, FA, Contents, S1, F0` (fills red F0 and green FA,
/// strokes 1 and 3 pt).
fn straddling_group(s: &mut Session) -> NodeId {
    let (g, _) = group(s);
    run(s, "appearance.addFill", json!({}));
    run(s, "paint.setFill", json!({"color": "#ff0000", "item": 0}));
    run(s, "appearance.addStroke", json!({}));
    run(s, "stroke.set", json!({"item": 1, "weight": 1}));
    run(s, "appearance.addFill", json!({}));
    run(s, "paint.setFill", json!({"color": "#00ff00", "item": 2}));
    run(s, "appearance.addStroke", json!({}));
    run(s, "stroke.set", json!({"item": 3, "weight": 3}));
    run(s, "appearance.moveItem", json!({"from": "contents", "to": 2}));
    assert_eq!(stack(s, g), (vec!["F0", "S1", "FA", "S3"], 2));
    g
}

/// The group's items in paint order (F0/FA by fill colour, S<weight>) and how many paint below its
/// Contents row.
fn stack(s: &Session, g: NodeId) -> (Vec<&'static str>, usize) {
    let ap = node(s, g).appearance;
    let red = Paint::solid(Color::from_hex("#ff0000").unwrap());
    let names = ap
        .items
        .iter()
        .map(|it| match it {
            vectorcraft_doc::AppearanceItem::Stroke(st) if st.width == 1.0 => "S1",
            vectorcraft_doc::AppearanceItem::Stroke(_) => "S3",
            it if *it.paint() == red => "F0",
            _ => "FA",
        })
        .collect();
    (names, ap.contents_at())
}

/// Fills/strokes moved together land as one block; the Contents row stays among the rows that did not move.
#[test]
fn several_items_move_as_one_block_and_the_contents_row_keeps_its_unmoved_neighbours() {
    let mut s = session();
    let g = straddling_group(&mut s);
    // FA (active) and S1 dropped on S3: listed top-down FA, S1, S3, Contents, F0.
    run(&mut s, "appearance.setActiveItem", json!({"index": 2}));
    let r = run(&mut s, "appearance.moveItem", json!({"indices": [2, 1], "to": 2}));
    assert_eq!(stack(&s, g), (vec!["F0", "S3", "S1", "FA"], 1));
    assert_eq!(r["index"], json!(2), "where the lowest of them landed");
    assert_eq!(s.appearance_item(), Some(3), "the active row moved with its row");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(stack(&s, g), (vec!["F0", "S1", "FA", "S3"], 2), "one undo step");
    // `contents` places the Contents row: under the stack, the block goes to the bottom with
    // Contents above it and F0.
    run(&mut s, "appearance.moveItem", json!({"indices": [1, 2], "to": 0, "contents": 3}));
    assert_eq!(stack(&s, g), (vec!["S1", "FA", "F0", "S3"], 3));
    run(&mut s, "edit.undo", json!({}));
    // Without it, a block landing right at the Contents row keeps its lowest item's side.
    run(&mut s, "appearance.moveItem", json!({"indices": [1, 3], "to": 1}));
    assert_eq!(stack(&s, g), (vec!["F0", "S1", "S3", "FA"], 3));
    run(&mut s, "edit.undo", json!({}));
    // A missing index, or both `from` and `indices`, fail and change nothing.
    assert!(s.execute("appearance.moveItem", &json!({"indices": [1, 9], "to": 0})).is_err());
    assert!(s.execute("appearance.moveItem", &json!({"from": 1, "indices": [1, 2], "to": 0})).is_err());
    assert_eq!(stack(&s, g), (vec!["F0", "S1", "FA", "S3"], 2));
}

/// Fills/strokes copied together land as one block where they are dropped.
#[test]
fn several_items_copy_as_one_block_where_they_are_dropped() {
    let mut s = session();
    let g = straddling_group(&mut s);
    // Alt-dropped on the object row: the copies go on top; Contents stays between the same rows.
    run(&mut s, "appearance.duplicateItem", json!({"indices": [1, 2], "to": 4}));
    assert_eq!(stack(&s, g), (vec!["F0", "S1", "FA", "S3", "S1", "FA"], 2));
    run(&mut s, "edit.undo", json!({}));
    // `contents` puts copies landing right at the Contents row above it.
    run(&mut s, "appearance.duplicateItem", json!({"indices": [1, 2], "to": 2, "contents": 2}));
    assert_eq!(stack(&s, g), (vec!["F0", "S1", "S1", "FA", "FA", "S3"], 2));
    run(&mut s, "edit.undo", json!({}));
    assert!(s.execute("appearance.duplicateItem", &json!({"indices": [1, 7], "to": 0})).is_err());
    assert_eq!(stack(&s, g), (vec!["F0", "S1", "FA", "S3"], 2));
}

/// Several objects with stacks of different lengths: a block moved past the end of the shorter
/// stack lands at a different index on each. The active row follows its row on the first selected
/// object (whose stack it is in), and the result says where the block landed there, not on the
/// last one.
#[test]
fn a_block_move_keeps_the_active_row_on_the_first_objects_stack() {
    let mut s = session();
    let a = id_of(&run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})));
    let b = id_of(&run(&mut s, "shape.rectangle", json!({"x": 20, "y": 0, "width": 10, "height": 10})));
    run(&mut s, "appearance.addFill", json!({"ids": [b.0]}));
    run(&mut s, "appearance.addStroke", json!({"ids": [b.0]}));
    assert_eq!((node(&s, a).appearance.items.len(), node(&s, b).appearance.items.len()), (2, 4));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    // On A the fill lands at 1 (its top), on B at 3.
    let r = run(&mut s, "appearance.moveItem", json!({"indices": [0], "to": 3}));
    assert_eq!(s.appearance_item(), Some(1), "the active row is A's moved fill");
    assert_eq!(r["index"], 1, "where it landed on the first target, whose stack the panel lists");
}

/// An Alt-drop (`appearance.duplicateItem` with `to`) on several objects with stacks of different
/// lengths places the copies at a different index on each: the active row shifts by where they
/// landed on its own object (the first selected one), not on the first target processed.
#[test]
fn a_block_copy_shifts_the_active_row_by_its_own_objects_landing() {
    let mut s = session();
    let a = id_of(&run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})));
    let b = id_of(&run(&mut s, "shape.rectangle", json!({"x": 20, "y": 0, "width": 10, "height": 10})));
    run(&mut s, "appearance.addFill", json!({"ids": [b.0]}));
    run(&mut s, "appearance.addStroke", json!({"ids": [b.0]}));
    // B first: the active row is in B's stack [F, S, F, S].
    run(&mut s, "select.set", json!({"ids": [b.0, a.0]}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 2}));
    // The copies land at 3 on B (above its active fill) and at 2 on A, its top.
    run(&mut s, "appearance.duplicateItem", json!({"indices": [0], "to": 3}));
    assert_eq!(s.appearance_item(), Some(2), "the copy landed above B's active fill: it stays at 2");
}
