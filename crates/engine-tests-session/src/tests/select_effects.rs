//! Clicks, hovers and marquees with the selection tools leave out the area that raster effects
//! (drop shadows, glows, blurs) paint beyond an object: there they reach the object under the
//! effect, or nothing. Clicks and marquees take art where its geometry effects draw it.

use craft_geom::{Point, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::NodeId;
use vectorcraft_tools::{Cursor, Mods, PointerEvent, PointerKind};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

/// A rectangle filled with `color`.
fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64, color: &str) -> NodeId {
    let id = id_of(&run(s, "shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h})));
    run(s, "select.set", json!({"ids": [id.0]}));
    run(s, "paint.setFill", json!({"color": color}));
    id
}

/// A drop shadow on the whole of `id`, `dx` to the right, with no blur.
fn shadow(s: &mut Session, id: NodeId, dx: f64) {
    run(s, "effect.apply", json!({"effect": "stylize.dropShadow", "ids": [id.0], "params": {"x": dx, "y": 0, "blur": 0}, "item": null}));
}

fn pixel(s: &Session, x: u32, y: u32) -> [u8; 4] {
    let doc = s.doc().unwrap().doc.clone();
    let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    vectorcraft_render::Renderer::new().render(&doc, 200, 200, craft_geom::Affine::IDENTITY, &opts).pixel(x, y)
}

fn press(s: &mut Session, tool: &str, from: (f64, f64), to: (f64, f64), mods: Mods) -> Vec<NodeId> {
    let v = ViewInfo::default();
    s.select_tool(tool, v).unwrap();
    for (k, (x, y)) in [(PointerKind::Down, from), (PointerKind::Drag, to), (PointerKind::Up, to)] {
        if k == PointerKind::Drag && from == to {
            continue;
        }
        s.pointer(&PointerEvent::new(k, x, y).with_mods(mods), v).unwrap();
    }
    s.active().unwrap().selection.objects.clone()
}

/// Click with the Selection tool at (x, y) on a 100% view: what is selected afterwards.
fn click(s: &mut Session, x: f64, y: f64) -> Vec<NodeId> {
    press(s, "selection", (x, y), (x, y), Mods::default())
}

fn bounds(s: &Session, id: NodeId) -> Rect {
    s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap()
}

const WHITE: [u8; 4] = [255; 4];
const BLUE: [u8; 4] = [0, 0, 255, 255];

/// Blue B at x 100 to 160, red A over its left edge's side at x 20 to 80, and A's shadow
/// 40 pt to the right, from x 60 to 120: over the canvas from 80 to 100 and over B from 100 to 120.
fn shadow_over_b(s: &mut Session) -> (NodeId, NodeId) {
    let b = rect(s, 100.0, 20.0, 60.0, 60.0, "#0000ff");
    let a = rect(s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
    shadow(s, a, 40.0);
    (a, b)
}

#[test]
fn a_click_on_a_drop_shadow_selects_the_object_under_it() {
    let mut s = session();
    let (a, b) = shadow_over_b(&mut s);
    // The shadow paints over B and over the canvas.
    assert_ne!(pixel(&s, 110, 50), BLUE);
    assert_ne!(pixel(&s, 90, 50), WHITE);
    run(&mut s, "select.none", json!({}));
    assert_eq!(click(&mut s, 110.0, 50.0), [b]);
    assert_eq!(click(&mut s, 50.0, 50.0), [a]);
}

#[test]
fn a_click_on_a_drop_shadow_over_the_canvas_selects_nothing_and_clears_the_selection() {
    let mut s = session();
    let (a, _) = shadow_over_b(&mut s);
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    assert!(click(&mut s, 90.0, 50.0).is_empty());
}

#[test]
fn a_click_on_an_outer_glow_or_a_gaussian_blur_outside_the_path_selects_what_is_under_it() {
    let mut s = session();
    let a = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
    run(&mut s, "effect.apply", json!({"effect": "stylize.outerGlow", "ids": [a.0], "params": {"blur": 20, "mode": "normal"}, "item": null}));
    assert_ne!(pixel(&s, 88, 50), WHITE);
    run(&mut s, "select.none", json!({}));
    assert!(click(&mut s, 88.0, 50.0).is_empty());
    // A red square whose blur reaches over the canvas and over the left edge of a blue one.
    let mut s = session();
    let b = rect(&mut s, 92.0, 20.0, 60.0, 60.0, "#0000ff");
    let a = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
    run(&mut s, "effect.apply", json!({"effect": "blur.gaussian", "ids": [a.0], "params": {"radius": 20}, "item": null}));
    assert_ne!(pixel(&s, 98, 50), BLUE);
    assert_ne!(pixel(&s, 87, 50), WHITE);
    run(&mut s, "select.none", json!({}));
    assert_eq!(click(&mut s, 98.0, 50.0), [b]);
    // (With B deselected, so that the press does not take its bounding box handle.)
    run(&mut s, "select.none", json!({}));
    assert!(click(&mut s, 87.0, 50.0).is_empty());
}

/// The first point of `area` (x0, y0, x1, y1) that the canvas paints, scanning rows.
fn painted_in(s: &Session, (x0, y0, x1, y1): (u32, u32, u32, u32)) -> Option<(f64, f64)> {
    let doc = s.doc().unwrap().doc.clone();
    let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let img = vectorcraft_render::Renderer::new().render(&doc, 200, 200, craft_geom::Affine::IDENTITY, &opts);
    (y0..y1)
        .flat_map(|y| (x0..x1).map(move |x| (x, y)))
        .find(|&(x, y)| img.pixel(x, y) != WHITE)
        .map(|(x, y)| (f64::from(x) + 0.5, f64::from(y) + 0.5))
}

#[test]
fn a_click_on_the_drop_shadow_of_a_group_or_of_point_type_selects_neither() {
    let mut s = session();
    let a = rect(&mut s, 20.0, 20.0, 30.0, 30.0, "#ff0000");
    let b = rect(&mut s, 60.0, 20.0, 30.0, 30.0, "#ff0000");
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let g = id_of(&run(&mut s, "object.group", json!({})));
    shadow(&mut s, g, 80.0);
    // The group's shadow lies from x 100 to 170.
    assert_ne!(pixel(&s, 110, 35), WHITE);
    run(&mut s, "select.none", json!({}));
    assert!(click(&mut s, 110.0, 35.0).is_empty());
    assert_eq!(click(&mut s, 35.0, 35.0), [g]);
    // Type 40 pt high at y 150 with its shadow 90 pt to the right.
    let t = id_of(&run(&mut s, "text.create", json!({"x": 20, "y": 150, "text": "HH", "size": 40})));
    shadow(&mut s, t, 90.0);
    let right = bounds(&s, t).x1;
    assert!(right < 100.0, "{right}");
    let at = painted_in(&s, (right.ceil() as u32 + 10, 110, 199, 160)).expect("the type's shadow paints");
    run(&mut s, "select.none", json!({}));
    assert!(click(&mut s, at.0, at.1).is_empty(), "{at:?}");
}

#[test]
fn a_click_on_the_drop_shadow_of_a_symbols_art_does_not_select_the_instance() {
    let mut s = session();
    let a = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
    shadow(&mut s, a, 40.0);
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    let inst = id_of(&run(&mut s, "symbol.new", json!({"name": "Shadowed"})));
    assert_ne!(pixel(&s, 100, 50), WHITE);
    run(&mut s, "select.none", json!({}));
    assert!(click(&mut s, 100.0, 50.0).is_empty());
    assert_eq!(click(&mut s, 50.0, 50.0), [inst]);
}

#[test]
fn a_click_on_the_drop_shadow_of_an_image_outside_its_frame_does_not_select_it() {
    let mut s = session();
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
    let r = run(&mut s, "file.place", json!({"name": "red.png", "dataBase64": vectorcraft_format::base64_encode(&png), "at": [65, 65]}));
    let im = NodeId(r["ids"][0].as_u64().unwrap());
    // The frame lies from x 50 to 80 and the shadow from 90 to 120.
    shadow(&mut s, im, 40.0);
    assert_ne!(pixel(&s, 105, 65), WHITE);
    run(&mut s, "select.none", json!({}));
    assert!(click(&mut s, 105.0, 65.0).is_empty());
    assert_eq!(click(&mut s, 65.0, 65.0), [im]);
}

#[test]
fn shift_click_direct_selection_and_hover_on_a_drop_shadow_pass_through_it() {
    let mut s = session();
    let (a, b) = shadow_over_b(&mut s);
    // Shift-click on the shadow over B adds B and keeps A.
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    let shift = Mods { shift: true, ..Mods::default() };
    let mut sel = press(&mut s, "selection", (110.0, 50.0), (110.0, 50.0), shift);
    sel.sort_by_key(|n| n.0);
    let mut both = vec![a, b];
    both.sort_by_key(|n| n.0);
    assert_eq!(sel, both);
    // Direct Selection takes B through the shadow, and nothing over the canvas.
    run(&mut s, "select.none", json!({}));
    let sel = press(&mut s, "directSelection", (110.0, 50.0), (110.0, 50.0), Mods::default());
    assert!(sel.contains(&b) && !sel.contains(&a), "{sel:?}");
    run(&mut s, "select.none", json!({}));
    assert!(press(&mut s, "directSelection", (90.0, 50.0), (90.0, 50.0), Mods::default()).is_empty());
    // With A selected, the pointer over its shadow is the plain arrow, and over A the move pointer.
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    assert_eq!(s.cursor(Point::new(50.0, 50.0), Mods::default(), v), Cursor::SelectionMove);
    assert_eq!(s.cursor(Point::new(110.0, 50.0), Mods::default(), v), Cursor::Arrow);
    assert_eq!(s.cursor(Point::new(92.0, 50.0), Mods::default(), v), Cursor::Arrow);
}

#[test]
fn selection_edge_raster_margins_pass_through_but_unpainted_strips_still_shear() {
    for (effect, params) in [
        ("stylize.dropShadow", json!({"x": 40, "y": 0, "blur": 0})),
        ("stylize.outerGlow", json!({"blur": 20, "mode": "normal"})),
        ("blur.gaussian", json!({"radius": 20})),
    ] {
        let mut s = session();
        let a = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
        run(&mut s, "effect.apply", json!({"effect": effect, "ids": [a.0], "params": params, "item": null}));
        let v = ViewInfo::default();
        s.select_tool("selection", v).unwrap();
        let before = s.doc().unwrap().doc.node(a).unwrap().clone();
        assert_ne!(pixel(&s, 92, 40), WHITE, "{effect}");
        assert_eq!(s.cursor(Point::new(92.0, 40.0), Mods::default(), v), Cursor::Arrow, "{effect}");
        assert!(press(&mut s, "selection", (92.0, 40.0), (96.0, 45.0), Mods::default()).is_empty(), "{effect}");
        assert_eq!(s.doc().unwrap().doc.node(a).unwrap(), &before, "{effect}");
        if effect == "stylize.dropShadow" {
            run(&mut s, "select.set", json!({"ids": [a.0]}));
            assert_eq!(pixel(&s, 8, 40), WHITE);
            assert_eq!(s.cursor(Point::new(8.0, 40.0), Mods::default(), v), Cursor::ShearV);
            assert_eq!(press(&mut s, "selection", (8.0, 40.0), (8.0, 50.0), Mods::default()), [a]);
            assert_ne!(s.doc().unwrap().doc.node(a).unwrap(), &before);
        }
    }
}

#[test]
fn selection_edge_stacked_shadows_pass_through_the_accumulated_margin() {
    let mut s = session();
    let a = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
    shadow(&mut s, a, 6.0);
    shadow(&mut s, a, 6.0);
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    let before = s.doc().unwrap().doc.node(a).unwrap().clone();
    assert_ne!(pixel(&s, 90, 40), WHITE, "the second shadow reaches beyond the first");
    assert_eq!(s.cursor(Point::new(90.0, 40.0), Mods::default(), v), Cursor::Arrow);
    assert!(press(&mut s, "selection", (90.0, 40.0), (94.0, 45.0), Mods::default()).is_empty());
    assert_eq!(s.doc().unwrap().doc.node(a).unwrap(), &before);
}

#[test]
fn selection_edge_gap_before_a_displaced_shadow_still_shears() {
    let mut s = session();
    let a = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
    shadow(&mut s, a, 100.0);
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    let before = s.doc().unwrap().doc.node(a).unwrap().clone();
    assert_eq!(pixel(&s, 92, 40), WHITE, "the source and its displaced shadow leave a gap");
    assert_ne!(pixel(&s, 132, 40), WHITE, "the displaced shadow still paints");
    assert_eq!(s.cursor(Point::new(92.0, 40.0), Mods::default(), v), Cursor::ShearV);
    assert_eq!(press(&mut s, "selection", (92.0, 40.0), (92.0, 50.0), Mods::default()), [a]);
    assert_ne!(s.doc().unwrap().doc.node(a).unwrap(), &before);
}

#[test]
fn selection_edge_fill_shadow_does_not_inherit_an_unaffected_strokes_width() {
    let mut s = session();
    let a = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
    run(&mut s, "paint.setStroke", json!({"ids": [a.0], "color": "#000000"}));
    run(&mut s, "stroke.set", json!({"ids": [a.0], "weight": 40}));
    let fill = s.doc().unwrap().doc.node(a).unwrap().appearance.items.iter().position(|i| i.is_fill()).unwrap();
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "ids": [a.0], "params": {"x": 20, "y": 0, "blur": 0}, "item": fill}));
    s.prefs.use_preview_bounds = true;
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    let before = s.doc().unwrap().doc.node(a).unwrap().clone();
    assert_eq!(pixel(&s, 112, 40), WHITE, "the stroke and fill shadow both end at x=100");
    assert_eq!(s.cursor(Point::new(112.0, 40.0), Mods::default(), v), Cursor::ShearV);
    assert_eq!(press(&mut s, "selection", (112.0, 40.0), (112.0, 50.0), Mods::default()), [a]);
    assert_ne!(s.doc().unwrap().doc.node(a).unwrap(), &before);
}

#[test]
fn selection_edge_zero_opacity_effects_leave_the_blank_strip_shearing() {
    for (effect, params) in [
        ("stylize.dropShadow", json!({"x": 40, "y": 0, "blur": 0, "opacity": 0})),
        ("stylize.outerGlow", json!({"blur": 20, "mode": "normal", "opacity": 0})),
    ] {
        let mut s = session();
        let a = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
        run(&mut s, "effect.apply", json!({"effect": effect, "ids": [a.0], "params": params, "item": null}));
        let v = ViewInfo::default();
        s.select_tool("selection", v).unwrap();
        let before = s.doc().unwrap().doc.node(a).unwrap().clone();
        assert_eq!(pixel(&s, 92, 40), WHITE, "{effect}");
        assert_eq!(s.cursor(Point::new(92.0, 40.0), Mods::default(), v), Cursor::ShearV, "{effect}");
        assert_eq!(press(&mut s, "selection", (92.0, 40.0), (92.0, 50.0), Mods::default()), [a], "{effect}");
        assert_ne!(s.doc().unwrap().doc.node(a).unwrap(), &before, "{effect}");
    }
}

#[test]
fn selection_edge_clipped_shadow_does_not_block_shear() {
    let mut s = session();
    let art = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
    shadow(&mut s, art, 40.0);
    let mask = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#000000");
    run(&mut s, "select.set", json!({"ids": [art.0, mask.0]}));
    let group = id_of(&run(&mut s, "object.clippingMask.make", json!({})));
    run(&mut s, "select.set", json!({"ids": [group.0]}));
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    let before = s.doc().unwrap().doc.node(group).unwrap().clone();
    assert_eq!(pixel(&s, 92, 40), WHITE);
    assert_eq!(s.cursor(Point::new(92.0, 40.0), Mods::default(), v), Cursor::ShearV);
    assert_eq!(press(&mut s, "selection", (92.0, 40.0), (92.0, 50.0), Mods::default()), [group]);
    assert_ne!(s.doc().unwrap().doc.node(group).unwrap(), &before);
}

#[test]
fn selection_edge_hidden_subgroup_shadow_does_not_block_shear() {
    selection_edge_unpainted_subgroup_still_shears(true);
}

#[test]
fn selection_edge_transparent_subgroup_shadow_does_not_block_shear() {
    selection_edge_unpainted_subgroup_still_shears(false);
}

fn selection_edge_unpainted_subgroup_still_shears(hidden: bool) {
    let mut s = session();
    let art = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
    let child = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
    shadow(&mut s, child, 40.0);
    let subgroup = id_of(&run(&mut s, "object.group", json!({"ids": [child.0]})));
    let group = id_of(&run(&mut s, "object.group", json!({"ids": [art.0, subgroup.0]})));
    assert_ne!(pixel(&s, 92, 40), WHITE, "the child's shadow reaches the strip before hiding");
    if hidden {
        run(&mut s, "object.hide", json!({"ids": [subgroup.0]}));
    } else {
        run(&mut s, "transparency.set", json!({"ids": [subgroup.0], "opacity": 0}));
    }
    run(&mut s, "select.set", json!({"ids": [group.0]}));
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    let before = s.doc().unwrap().doc.node(group).unwrap().clone();
    assert_ne!(pixel(&s, 50, 40), WHITE, "the sibling artwork remains visible");
    assert_eq!(pixel(&s, 92, 40), WHITE);
    assert_eq!(s.cursor(Point::new(92.0, 40.0), Mods::default(), v), Cursor::ShearV);
    assert_eq!(press(&mut s, "selection", (92.0, 40.0), (92.0, 50.0), Mods::default()), [group]);
    assert_ne!(s.doc().unwrap().doc.node(group).unwrap(), &before);
}

#[test]
fn selection_edge_group_without_own_paint_keeps_child_shadow_margin() {
    use vectorcraft_color::Paint;
    use vectorcraft_doc::Appearance;

    for appearance in [Appearance::default(), Appearance::basic(Paint::None, Paint::None, 0.0)] {
        let mut s = session();
        let child = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
        shadow(&mut s, child, 40.0);
        let group = id_of(&run(&mut s, "object.group", json!({"ids": [child.0]})));
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(group).unwrap().appearance = appearance.into();
        let v = ViewInfo::default();
        s.select_tool("selection", v).unwrap();
        let before = s.doc().unwrap().doc.node(group).unwrap().clone();
        assert_ne!(pixel(&s, 92, 40), WHITE, "the child paints through the group's empty/None appearance");
        assert_eq!(s.cursor(Point::new(92.0, 40.0), Mods::default(), v), Cursor::Arrow);
        assert!(press(&mut s, "selection", (92.0, 40.0), (96.0, 45.0), Mods::default()).is_empty());
        assert_eq!(s.doc().unwrap().doc.node(group).unwrap(), &before);
    }
}

#[test]
fn a_drag_from_the_drop_shadow_of_a_selected_object_does_not_move_it() {
    let mut s = session();
    let (a, b) = shadow_over_b(&mut s);
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    let before = bounds(&s, a);
    // From the shadow over the canvas: a marquee that touches nothing.
    assert!(press(&mut s, "selection", (92.0, 50.0), (96.0, 60.0), Mods::default()).is_empty());
    assert_eq!(bounds(&s, a), before);
    // From the shadow over B: B moves, A stays.
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    let b_before = bounds(&s, b);
    assert_eq!(press(&mut s, "selection", (110.0, 50.0), (110.0, 60.0), Mods::default()), [b]);
    assert_eq!(bounds(&s, a), before);
    assert!((bounds(&s, b).y0 - b_before.y0 - 10.0).abs() < 1e-6, "{:?}", bounds(&s, b));
}

#[test]
fn a_marquee_that_touches_only_a_drop_shadow_does_not_select_its_object() {
    let mut s = session();
    let (_, b) = shadow_over_b(&mut s);
    run(&mut s, "select.none", json!({}));
    assert!(press(&mut s, "selection", (85.0, 40.0), (95.0, 60.0), Mods::default()).is_empty());
    // From above B, over B and the shadow: B only.
    assert_eq!(press(&mut s, "selection", (105.0, 5.0), (115.0, 30.0), Mods::default()), [b]);
}

/// The selection after a drag with `tool` from `from` to `to`.
fn marquee(s: &mut Session, tool: &str, from: (f64, f64), to: (f64, f64)) -> vectorcraft_doc::Selection {
    press(s, tool, from, to, Mods::default());
    s.doc().unwrap().selection.clone()
}

/// The point of anchor `(si, ai)` of path `id`.
fn anchor_point(s: &Session, id: NodeId, (si, ai): vectorcraft_doc::AnchorRef) -> Point {
    let path = s.doc().unwrap().doc.node(id).and_then(|n| n.path_data()).unwrap();
    path.anchors().find(|(s, i, _)| (*s, *i) == (si, ai)).map(|(.., a)| a.p).unwrap()
}

/// The anchors a marquee or a click picked on `id`, as points.
fn picked_points(s: &Session, id: NodeId) -> Vec<Point> {
    let refs: Vec<_> = s.doc().unwrap().selection.partial(id).into_iter().flatten().copied().collect();
    refs.into_iter().map(|r| anchor_point(s, id, r)).collect()
}

/// The anchors the tool marks as hovered.
fn anchor_marks(s: &mut Session) -> Vec<Point> {
    s.overlays(ViewInfo::default())
        .into_iter()
        .filter_map(|o| if let vectorcraft_tools::Overlay::Anchor { p, .. } = o { Some(p) } else { None })
        .collect()
}

fn hover(s: &mut Session, x: f64, y: f64) -> Cursor {
    let v = ViewInfo::default();
    s.pointer(&PointerEvent::new(PointerKind::Move, x, y), v).unwrap();
    s.cursor(Point::new(x, y), Mods::default(), v)
}

#[test]
fn a_direct_selection_marquee_leaves_out_a_drop_shadow() {
    let mut s = session();
    let (a, b) = shadow_over_b(&mut s);
    let (a_before, b_before) = (bounds(&s, a), bounds(&s, b));
    assert_ne!(pixel(&s, 90, 50), WHITE);
    run(&mut s, "select.none", json!({}));
    // Over the shadow alone: no object, no anchor, no segment.
    let sel = marquee(&mut s, "directSelection", (85.0, 40.0), (95.0, 60.0));
    assert!(sel.objects.is_empty() && sel.anchors.is_empty() && sel.segments.is_empty(), "{sel:?}");
    // Over the shadow and B's upper left corner: that anchor of B, and nothing of A.
    let sel = marquee(&mut s, "directSelection", (90.0, 5.0), (105.0, 30.0));
    assert_eq!(sel.objects, [b]);
    assert_eq!(picked_points(&s, b), [Point::new(100.0, 20.0)]);
    // Across B's top edge under the shadow, with neither of its anchors inside: that segment.
    run(&mut s, "select.none", json!({}));
    assert_ne!(pixel(&s, 112, 25), BLUE);
    let sel = marquee(&mut s, "directSelection", (110.0, 5.0), (115.0, 30.0));
    assert_eq!(sel.objects, [b]);
    assert!(sel.segments.contains_key(&b) && !sel.segments.contains_key(&a), "{sel:?}");
    assert_eq!((bounds(&s, a), bounds(&s, b)), (a_before, b_before));
}

#[test]
fn direct_selection_hover_leaves_out_a_drop_shadow_and_marks_the_anchor_under_it() {
    let mut s = session();
    let (_, b) = shadow_over_b(&mut s);
    // B's upper left corner lies under the shadow.
    assert_ne!(pixel(&s, 101, 21), BLUE);
    run(&mut s, "select.none", json!({}));
    s.select_tool("directSelection", ViewInfo::default()).unwrap();
    for (x, y) in [(90.0, 50.0), (110.0, 50.0)] {
        assert_eq!(hover(&mut s, x, y), Cursor::ArrowHollow, "({x}, {y})");
        assert!(anchor_marks(&mut s).is_empty(), "({x}, {y})");
    }
    assert_eq!(hover(&mut s, 101.0, 21.0), Cursor::DirectAnchor);
    assert_eq!(anchor_marks(&mut s), [Point::new(100.0, 20.0)]);
    // A press there picks that anchor of B.
    assert_eq!(press(&mut s, "directSelection", (101.0, 21.0), (101.0, 21.0), Mods::default()), [b]);
    assert_eq!(picked_points(&s, b), [Point::new(100.0, 20.0)]);
}

#[test]
fn a_group_selection_click_on_a_drop_shadow_selects_the_object_under_it() {
    let mut s = session();
    let (a, b) = shadow_over_b(&mut s);
    run(&mut s, "select.none", json!({}));
    assert_eq!(press(&mut s, "groupSelection", (110.0, 50.0), (110.0, 50.0), Mods::default()), [b]);
    assert!(press(&mut s, "groupSelection", (90.0, 50.0), (90.0, 50.0), Mods::default()).is_empty());
    assert_eq!(press(&mut s, "groupSelection", (50.0, 50.0), (50.0, 50.0), Mods::default()), [a]);
}

#[test]
fn group_selection_clicks_on_a_drop_shadow_climb_the_groups_of_the_object_under_it() {
    let mut s = session();
    // B and C in one group, A and D in another above it, and A's shadow over B.
    let b = rect(&mut s, 100.0, 20.0, 60.0, 60.0, "#0000ff");
    let c = rect(&mut s, 170.0, 20.0, 20.0, 20.0, "#0000ff");
    run(&mut s, "select.set", json!({"ids": [b.0, c.0]}));
    let gb = id_of(&run(&mut s, "object.group", json!({})));
    let a = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
    let d = rect(&mut s, 20.0, 120.0, 20.0, 20.0, "#ff0000");
    run(&mut s, "select.set", json!({"ids": [a.0, d.0]}));
    let ga = id_of(&run(&mut s, "object.group", json!({})));
    shadow(&mut s, a, 40.0);
    assert_ne!(pixel(&s, 110, 50), BLUE);
    assert_ne!(pixel(&s, 90, 50), WHITE);
    run(&mut s, "select.none", json!({}));
    let click = |s: &mut Session, x, y| {
        let mut sel = press(s, "groupSelection", (x, y), (x, y), Mods::default());
        sel.sort_by_key(|n| n.0);
        sel
    };
    assert_eq!(click(&mut s, 110.0, 50.0), [b]);
    let mut both = vec![b, gb];
    both.sort_by_key(|n| n.0);
    assert_eq!(click(&mut s, 110.0, 50.0), both);
    // With A selected, a click on its shadow over the canvas does not add A's group.
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    assert!(click(&mut s, 90.0, 50.0).is_empty());
    // On A itself the second click adds it.
    assert_eq!(click(&mut s, 50.0, 50.0), [a]);
    let mut both = vec![a, ga];
    both.sort_by_key(|n| n.0);
    assert_eq!(click(&mut s, 50.0, 50.0), both);
}

#[test]
fn a_group_selection_marquee_leaves_out_a_drop_shadow() {
    let mut s = session();
    let (a, b) = shadow_over_b(&mut s);
    run(&mut s, "select.none", json!({}));
    let sel = marquee(&mut s, "groupSelection", (85.0, 40.0), (95.0, 60.0));
    assert!(sel.objects.is_empty() && sel.anchors.is_empty(), "{sel:?}");
    // Over the shadow and B's upper left corner: B whole, and not A (#8047).
    let sel = marquee(&mut s, "groupSelection", (90.0, 5.0), (105.0, 30.0));
    assert_eq!(sel.objects, [b]);
    assert!(sel.partial(b).is_none(), "{sel:?}");
    // With E, a marquee around B that crosses A's shadow selects B whole, and not A.
    run(&mut s, "select.none", json!({}));
    let v = ViewInfo::default();
    s.select_tool("groupSelection", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 95.0, 10.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 130.0, 50.0), v).unwrap();
    s.tool_key(vectorcraft_tools::ToolKey::Letter('e'), Mods::default(), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 165.0, 90.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 165.0, 90.0), v).unwrap();
    let sel = s.doc().unwrap().selection.clone();
    assert_eq!(sel.objects, [b]);
    assert!(sel.partial(b).is_none() && sel.partial(a).is_none(), "{sel:?}");
}

#[test]
fn group_selection_hover_over_a_drop_shadow_marks_nothing() {
    let mut s = session();
    let (_, b) = shadow_over_b(&mut s);
    run(&mut s, "select.none", json!({}));
    s.select_tool("groupSelection", ViewInfo::default()).unwrap();
    for (x, y) in [(90.0, 50.0), (110.0, 50.0), (101.0, 21.0)] {
        assert_eq!(hover(&mut s, x, y), Cursor::GroupSelection, "({x}, {y})");
        assert!(anchor_marks(&mut s).is_empty(), "({x}, {y})");
    }
    assert_eq!(press(&mut s, "groupSelection", (110.0, 50.0), (110.0, 50.0), Mods::default()), [b]);
}

/// A rectangle that a Transform effect moves 100 pt to the right is selected by a click and by a
/// marquee where it is drawn, and not at its own place, which it no longer paints. The same holds
/// for a group whose own Transform effect moves it.
#[test]
fn a_click_and_a_marquee_select_art_where_its_transform_effect_draws_it() {
    let mut s = session();
    let a = rect(&mut s, 20.0, 20.0, 40.0, 40.0, "#ff0000");
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "ids": [a.0], "params": {"moveH": 100}, "item": null}));
    assert_eq!(pixel(&s, 140, 40), [255, 0, 0, 255], "drawn where it moved");
    assert_eq!(pixel(&s, 40, 40), WHITE, "not drawn at its own place");
    run(&mut s, "select.none", json!({}));
    assert!(click(&mut s, 40.0, 40.0).is_empty());
    assert_eq!(click(&mut s, 140.0, 40.0), [a]);
    assert_eq!(press(&mut s, "selection", (110.0, 10.0), (130.0, 30.0), Mods::default()), [a], "a marquee across its drawn corner");
    run(&mut s, "select.none", json!({}));
    assert!(press(&mut s, "selection", (10.0, 10.0), (30.0, 30.0), Mods::default()).is_empty(), "a marquee across its own corner");

    let mut s = session();
    let b = rect(&mut s, 20.0, 120.0, 40.0, 40.0, "#0000ff");
    run(&mut s, "select.set", json!({"ids": [b.0]}));
    let g = id_of(&run(&mut s, "object.group", json!({})));
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "ids": [g.0], "params": {"moveH": 100}, "item": null}));
    assert_eq!(pixel(&s, 140, 140), BLUE, "the group drawn where it moved");
    run(&mut s, "select.none", json!({}));
    assert!(click(&mut s, 40.0, 140.0).is_empty());
    assert_eq!(click(&mut s, 140.0, 140.0), [g]);
    assert_eq!(press(&mut s, "selection", (110.0, 110.0), (130.0, 130.0), Mods::default()), [g]);
    run(&mut s, "select.none", json!({}));
    assert!(press(&mut s, "selection", (10.0, 110.0), (30.0, 130.0), Mods::default()).is_empty());
}

/// A group's own fill paints its member's shape before the member's own Transform effect moves the
/// member: a click there selects the group, and a click on the moved member selects it too. A
/// Direct Selection marquee takes the group there and the member where it moved.
#[test]
fn a_click_selects_a_group_where_its_own_fill_paints_a_moved_member() {
    let mut s = session();
    let b = rect(&mut s, 20.0, 120.0, 40.0, 40.0, "#0000ff");
    run(&mut s, "select.set", json!({"ids": [b.0]}));
    let g = id_of(&run(&mut s, "object.group", json!({})));
    run(&mut s, "appearance.addFill", json!({}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "ids": [b.0], "params": {"moveH": 100}, "item": null}));
    assert_eq!(pixel(&s, 40, 140), [255, 0, 0, 255], "the group's fill at the member's own place");
    assert_eq!(pixel(&s, 140, 140), BLUE, "the member where it moved");
    run(&mut s, "select.none", json!({}));
    assert_eq!(click(&mut s, 40.0, 140.0), [g]);
    run(&mut s, "select.none", json!({}));
    assert_eq!(click(&mut s, 140.0, 140.0), [g]);
    // A marquee across the edge of the group's fill takes the group, and one across the moved
    // member's edge takes the member.
    let doc = &s.doc().unwrap().doc;
    assert_eq!(vectorcraft_doc::hit::marquee(doc, Rect::new(10.0, 130.0, 30.0, 150.0), None, true), [g]);
    assert_eq!(vectorcraft_doc::hit::marquee(doc, Rect::new(110.0, 130.0, 130.0, 150.0), None, true), [b]);
}

/// An inner group's own fill paints its member's shape before the member's own Transform effect
/// moves the member, and so does an outer group's own fill around it: a Direct Selection marquee
/// across the edge of those fills takes both groups, and one across the moved member takes it.
#[test]
fn a_marquee_takes_an_inner_groups_own_fill_inside_a_painted_group() {
    let mut s = session();
    let b = rect(&mut s, 20.0, 120.0, 40.0, 40.0, "#0000ff");
    run(&mut s, "select.set", json!({"ids": [b.0]}));
    let g = id_of(&run(&mut s, "object.group", json!({})));
    run(&mut s, "appearance.addFill", json!({}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "ids": [b.0], "params": {"moveV": -100}, "item": null}));
    run(&mut s, "select.set", json!({"ids": [g.0]}));
    let o = id_of(&run(&mut s, "object.group", json!({})));
    run(&mut s, "appearance.addFill", json!({}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    run(&mut s, "paint.setFill", json!({"color": "#00ff00"}));
    assert_eq!(pixel(&s, 40, 140), [0, 255, 0, 255], "the outer group's fill at the member's own place");
    assert_eq!(pixel(&s, 40, 40), BLUE, "the member where it moved");
    let doc = &s.doc().unwrap().doc;
    assert_eq!(vectorcraft_doc::hit::marquee(doc, Rect::new(10.0, 130.0, 30.0, 150.0), None, true), [o, g]);
    assert_eq!(vectorcraft_doc::hit::marquee(doc, Rect::new(10.0, 30.0, 30.0, 50.0), None, true), [b]);
}

/// A group's own fill paints its member's shape before the member's own Transform effect moves
/// the member, and so does its layer's own fill around it: a Direct Selection marquee across the
/// edge of the group's fill takes the group, and one across the moved member takes it.
#[test]
fn a_marquee_takes_a_groups_own_fill_inside_a_painted_layer() {
    let mut s = session();
    let b = rect(&mut s, 20.0, 120.0, 40.0, 40.0, "#0000ff");
    run(&mut s, "select.set", json!({"ids": [b.0]}));
    let g = id_of(&run(&mut s, "object.group", json!({})));
    run(&mut s, "appearance.addFill", json!({}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "ids": [b.0], "params": {"moveV": -100}, "item": null}));
    let l = s.doc().unwrap().doc.layers[0].id;
    run(&mut s, "appearance.addFill", json!({"ids": [l.0]}));
    assert!(!s.doc().unwrap().doc.layers[0].appearance.items.is_empty(), "the layer has a fill of its own");
    assert_eq!(pixel(&s, 40, 40), BLUE, "the member where it moved");
    let doc = &s.doc().unwrap().doc;
    assert_eq!(vectorcraft_doc::hit::marquee(doc, Rect::new(10.0, 130.0, 30.0, 150.0), None, true), [g]);
    assert_eq!(vectorcraft_doc::hit::marquee(doc, Rect::new(10.0, 30.0, 30.0, 50.0), None, true), [b]);
}

#[test]
fn selection_edge_diagonal_shadow_leaves_blank_corner_shearing() {
    let mut s = session();
    let a = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "ids": [a.0], "params": {"x": 40, "y": 40, "blur": 0}, "item": null}));
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    let before = s.doc().unwrap().doc.node(a).unwrap().clone();
    assert_eq!(pixel(&s, 92, 40), WHITE, "the diagonal shadow leaves this corner blank");
    assert_ne!(pixel(&s, 92, 70), WHITE, "the overlapping diagonal shadow paints below the corner");
    assert_eq!(s.cursor(Point::new(92.0, 40.0), Mods::default(), v), Cursor::ShearV);
    assert_eq!(press(&mut s, "selection", (92.0, 40.0), (92.0, 50.0), Mods::default()), [a]);
    assert_ne!(s.doc().unwrap().doc.node(a).unwrap(), &before);
}

#[test]
fn selection_edge_group_shadow_casts_from_child_shadow() {
    let mut s = session();
    let child = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
    shadow(&mut s, child, 6.0);
    let group = id_of(&run(&mut s, "object.group", json!({"ids": [child.0]})));
    shadow(&mut s, group, 6.0);
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    let before = s.doc().unwrap().doc.node(group).unwrap().clone();
    assert_ne!(pixel(&s, 90, 40), WHITE, "the group shadow casts from the child shadow through x=92");
    assert_eq!(s.cursor(Point::new(90.0, 40.0), Mods::default(), v), Cursor::Arrow);
    assert!(press(&mut s, "selection", (90.0, 40.0), (94.0, 45.0), Mods::default()).is_empty());
    assert_eq!(s.doc().unwrap().doc.node(group).unwrap(), &before);
}

#[test]
fn selection_edge_group_shadow_does_not_cast_from_clipped_child_shadow() {
    let mut s = session();
    let art = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
    shadow(&mut s, art, 40.0);
    let mask = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#000000");
    run(&mut s, "select.set", json!({"ids": [art.0, mask.0]}));
    let group = id_of(&run(&mut s, "object.clippingMask.make", json!({})));
    shadow(&mut s, group, 6.0);
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    let before = s.doc().unwrap().doc.node(group).unwrap().clone();
    assert_eq!(pixel(&s, 92, 40), WHITE, "the clipped source and group shadow end before the strip");
    assert_ne!(pixel(&s, 83, 40), WHITE, "the group's own shadow still paints past the clip");
    assert_eq!(s.cursor(Point::new(92.0, 40.0), Mods::default(), v), Cursor::ShearV);
    assert_eq!(press(&mut s, "selection", (92.0, 40.0), (92.0, 50.0), Mods::default()), [group]);
    assert_ne!(s.doc().unwrap().doc.node(group).unwrap(), &before);
}

#[test]
fn selection_edge_moved_group_does_not_leave_child_shadow_at_original_position() {
    let mut s = session();
    let child = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
    shadow(&mut s, child, 40.0);
    let group = id_of(&run(&mut s, "object.group", json!({"ids": [child.0]})));
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "ids": [group.0], "params": {"moveH": 100}, "item": null}));
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    let before = s.doc().unwrap().doc.node(group).unwrap().clone();
    assert_eq!(pixel(&s, 92, 40), WHITE, "the group and child shadow moved away from the strip");
    assert_ne!(pixel(&s, 192, 40), WHITE, "the child shadow paints at its moved position");
    assert_eq!(s.cursor(Point::new(92.0, 40.0), Mods::default(), v), Cursor::ShearV);
    assert_eq!(press(&mut s, "selection", (92.0, 40.0), (92.0, 50.0), Mods::default()), [group]);
    assert_ne!(s.doc().unwrap().doc.node(group).unwrap(), &before);
}

#[test]
fn selection_edge_opacity_mask_applies_after_the_outer_shadow() {
    let mut s = session();
    let art = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
    shadow(&mut s, art, 40.0);
    let mask = rect(&mut s, 85.0, 20.0, 35.0, 60.0, "#ffffff");
    run(&mut s, "transparency.makeOpacityMask", json!({"ids": [art.0, mask.0], "clip": true, "invert": false}));
    run(&mut s, "select.set", json!({"ids": [art.0]}));
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    let before = s.doc().unwrap().doc.node(art).unwrap().clone();
    assert_ne!(pixel(&s, 92, 40), WHITE, "the mask reveals the shadow even though it hides all source geometry");
    assert_eq!(s.cursor(Point::new(92.0, 40.0), Mods::default(), v), Cursor::Arrow);
    assert!(press(&mut s, "selection", (92.0, 40.0), (96.0, 45.0), Mods::default()).is_empty());
    assert_eq!(s.doc().unwrap().doc.node(art).unwrap(), &before);
}

#[test]
fn selection_edge_group_shadow_preserves_gaps_between_members() {
    let mut s = session();
    let top = rect(&mut s, 20.0, 20.0, 60.0, 10.0, "#ff0000");
    let bottom = rect(&mut s, 20.0, 70.0, 60.0, 10.0, "#ff0000");
    let group = id_of(&run(&mut s, "object.group", json!({"ids": [top.0, bottom.0]})));
    shadow(&mut s, group, 40.0);
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    let before = s.doc().unwrap().doc.node(group).unwrap().clone();
    assert_eq!(pixel(&s, 92, 40), WHITE, "the group shadow leaves the gap between members blank");
    assert_ne!(pixel(&s, 92, 25), WHITE, "the top member casts the group shadow");
    assert_ne!(pixel(&s, 92, 75), WHITE, "the bottom member casts the group shadow");
    assert_eq!(s.cursor(Point::new(92.0, 40.0), Mods::default(), v), Cursor::ShearV);
    assert_eq!(press(&mut s, "selection", (92.0, 40.0), (92.0, 50.0), Mods::default()), [group]);
    assert_ne!(s.doc().unwrap().doc.node(group).unwrap(), &before);
}

#[test]
fn selection_edge_pending_shear_drops_after_external_translation() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 200.0, 160.0, "#ff0000");
    let original = s.doc().unwrap().doc.node(a).unwrap().clone();
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    assert_eq!(s.cursor(Point::new(160.0, 92.0), Mods::default(), v), Cursor::ShearH);
    s.pointer(&PointerEvent::new(PointerKind::Down, 160.0, 92.0), v).unwrap();
    run(&mut s, "object.transform", json!({"matrix": [1, 0, 0, 1, 0, 20], "copy": false}));
    let translated = s.doc().unwrap().doc.node(a).unwrap().clone();
    assert_ne!(translated, original);
    for kind in [PointerKind::Drag, PointerKind::Drag, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 180.0, 92.0), v).unwrap();
        assert_eq!(s.doc().unwrap().doc.node(a).unwrap(), &translated, "{kind:?} must leave the translated art unchanged");
    }
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().doc.node(a).unwrap(), &original, "no shear undo step was added");
}

/// The live objects [`live_object`] makes.
const LIVE_KINDS: [&str; 5] = ["blend", "envelope", "repeat", "mesh", "placed document"];

/// A red live object of `kind` ([`LIVE_KINDS`]) whose art covers (20, 20) to (40, 40).
fn live_object(s: &mut Session, kind: &str) -> NodeId {
    if kind == "placed document" {
        return placed_red_square(s);
    }
    let a = rect(s, 20.0, 20.0, 20.0, 20.0, "#ff0000");
    match kind {
        "blend" => {
            let b = rect(s, 20.0, 100.0, 20.0, 20.0, "#ff0000");
            id_of(&run(s, "object.blend.make", json!({"ids": [a.0, b.0], "steps": 1})))
        }
        "envelope" => id_of(&run(s, "object.envelope.makeWithWarp", json!({"ids": [a.0], "style": "arc", "bend": 0}))),
        "repeat" => id_of(&run(s, "object.repeat.grid", json!({"ids": [a.0], "rows": 2, "cols": 1}))),
        _ => {
            run(s, "object.mesh.create", json!({"ids": [a.0], "rows": 1, "cols": 1}));
            a
        }
    }
}

/// A placed document, read from memory, that shows a red square from (20, 20) to (40, 40). Each has a key of its
/// own in the cache of placed files, which the tests of a process share.
fn placed_red_square(s: &mut Session) -> NodeId {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, Node, NodeKind};

    static MADE: AtomicUsize = AtomicUsize::new(0);
    let placed = vectorcraft_doc::PlacedDocument {
        link: vectorcraft_doc::LinkInfo::new("/art/moved-red-square.vectorcraft"),
        key: format!("moved-red-square-{}", MADE.fetch_add(1, Ordering::Relaxed)),
        bounding: false,
        page_box: Default::default(),
        width: 20.0,
        height: 20.0,
        xf: craft_geom::Affine::translate((20.0, 20.0)),
        placement: Default::default(),
    };
    let square = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
    let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let art = Node::group(NodeId(0), vec![std::sync::Arc::new(Node::path(NodeId(0), square, red))]);
    vectorcraft_doc::placed_document::prime(&placed, Default::default(), (Document::new(20.0, 20.0), art, Rect::new(0.0, 0.0, 20.0, 20.0)));
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    // The document holds the bytes that were read.
    doc.images.insert(placed.key.clone(), vectorcraft_doc::ImageBlob::new("application/json", vec![]));
    let (id, layer) = (doc.alloc_id(), doc.layers[0].id);
    doc.insert(Some(layer), 0, Node::new(id, NodeKind::PlacedDocument(Box::new(placed)))).unwrap()
}

/// Gives `id` the effects `effects` of its own, ids with their params, all visible or all hidden.
fn give_effects(s: &mut Session, id: NodeId, effects: &[(&str, Value)], visible: bool) {
    let made = effects.iter().map(|(id, params)| vectorcraft_doc::Effect { id: (*id).into(), params: params.clone(), visible });
    let node = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
    node.appearance.effects = made.collect();
}

/// What a click with the Selection tool selects, with nothing selected before it.
fn fresh_click(s: &mut Session, x: f64, y: f64) -> Vec<NodeId> {
    run(s, "select.none", json!({}));
    click(s, x, y)
}

/// What a marquee with the Selection tool across the top left corner of a square at (`x`, 20)
/// selects, with nothing selected before it.
fn fresh_marquee(s: &mut Session, x: f64) -> Vec<NodeId> {
    run(s, "select.none", json!({}));
    marquee(s, "selection", (x - 8.0, 12.0), (x + 8.0, 28.0)).objects
}

/// A Transform effect of its own moves a blend, an envelope, a repeat, a mesh and a placed document
/// 100 pt to the right: a click and a marquee select the object there and nothing at the empty place
/// it was made at. With the effect hidden they select it at that place.
#[test]
fn a_live_object_moved_by_its_own_transform_is_selected_where_it_is_drawn() {
    for kind in LIVE_KINDS {
        let mut s = session();
        let id = live_object(&mut s, kind);
        give_effects(&mut s, id, &[("distort.transform", json!({"moveH": 100}))], true);
        assert_ne!(pixel(&s, 130, 30), WHITE, "{kind}: drawn 100 pt to the right");
        assert_eq!(pixel(&s, 30, 30), WHITE, "{kind}: nothing at its own place");
        assert_eq!(fresh_click(&mut s, 130.0, 30.0), [id], "{kind}: a click where it is drawn");
        assert!(fresh_click(&mut s, 30.0, 30.0).is_empty(), "{kind}: a click at its own place");
        assert_eq!(fresh_marquee(&mut s, 120.0), [id], "{kind}: a marquee where it is drawn");
        assert!(fresh_marquee(&mut s, 20.0).is_empty(), "{kind}: a marquee at its own place");

        give_effects(&mut s, id, &[("distort.transform", json!({"moveH": 100}))], false);
        assert_eq!(fresh_click(&mut s, 30.0, 30.0), [id], "{kind}: a click with the effect hidden");
        assert!(fresh_click(&mut s, 130.0, 30.0).is_empty(), "{kind}: nothing is drawn there with the effect hidden");
        assert_eq!(fresh_marquee(&mut s, 20.0), [id], "{kind}: a marquee with the effect hidden");
    }
}

/// Offset Path on a blend, an envelope or a repeat makes the area a click hits larger, as it makes
/// the art larger.
#[test]
fn offset_path_on_a_live_object_makes_its_hit_area_larger() {
    for kind in ["blend", "envelope", "repeat"] {
        let mut s = session();
        let id = live_object(&mut s, kind);
        assert!(fresh_click(&mut s, 12.0, 30.0).is_empty(), "{kind}: beside the art");
        give_effects(&mut s, id, &[("path.offsetPath", json!({"offset": 12}))], true);
        assert_ne!(pixel(&s, 12, 30), WHITE, "{kind}: the art reaches there");
        assert_eq!(fresh_click(&mut s, 12.0, 30.0), [id], "{kind}: on the larger art");
        assert!(fresh_click(&mut s, 1.0, 30.0).is_empty(), "{kind}: beside the larger art");
    }
}

/// Offset Path on a group makes the art of a symbol instance in it larger. A click and a marquee take
/// the instance, not an object of its symbol's art, on that art and beside its own box.
#[test]
fn offset_path_on_a_group_makes_the_hit_area_of_an_instance_in_it_larger() {
    let mut s = session();
    let a = rect(&mut s, 40.0, 40.0, 40.0, 40.0, "#ff0000");
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    let inst = id_of(&run(&mut s, "symbol.new", json!({"name": "Square"})));
    let group = id_of(&run(&mut s, "object.group", json!({"ids": [inst.0]})));
    assert!(fresh_click(&mut s, 32.0, 60.0).is_empty(), "beside the art");
    give_effects(&mut s, group, &[("path.offsetPath", json!({"offset": 12}))], true);
    assert_ne!(pixel(&s, 32, 60), WHITE, "the art reaches there");
    for x in [32.0, 60.0] {
        assert_eq!(fresh_click(&mut s, x, 60.0), [group], "a click at {x}");
        let hit = vectorcraft_doc::hit::hit_test(&s.doc().unwrap().doc, Point::new(x, 60.0), Default::default()).unwrap();
        assert_eq!(hit.leaf, inst, "the object under a click at {x}");
    }
    let edge = Rect::new(24.0, 58.0, 34.0, 62.0);
    assert_eq!(vectorcraft_doc::hit::marquee(&s.doc().unwrap().doc, edge, None, true), [inst], "a marquee over the edge");
    assert!(fresh_click(&mut s, 16.0, 60.0).is_empty(), "beside the larger art");
}

/// A blend, a placed document and a mesh that a Transform effect of their own moves keep taking
/// clicks and marquees anywhere in their box, where they are drawn: between a blend's steps, on an
/// empty part of a placed page, and with a marquee that lies wholly inside.
#[test]
fn a_moved_live_object_is_selected_anywhere_in_the_box_it_is_drawn_in() {
    for (kind, y) in [("blend", 50.0), ("placed document", 30.0), ("mesh", 30.0)] {
        let mut s = session();
        let id = live_object(&mut s, kind);
        give_effects(&mut s, id, &[("distort.transform", json!({"moveH": 100}))], true);
        assert_eq!(fresh_click(&mut s, 130.0, y), [id], "{kind}: a click");
        let inside = Rect::new(126.0, y - 4.0, 134.0, y + 4.0);
        assert_eq!(vectorcraft_doc::hit::marquee(&s.doc().unwrap().doc, inside, None, false), [id], "{kind}: a marquee inside");
        assert!(fresh_click(&mut s, 30.0, y).is_empty(), "{kind}: a click at its own place");
    }
}

/// A Transform effect with Transform Objects off makes no copies whatever number it holds, so a moved
/// blend with one keeps taking clicks and marquees between its steps.
#[test]
fn a_copy_count_with_transform_objects_off_leaves_the_box_of_a_moved_blend_clickable() {
    let mut s = session();
    let id = live_object(&mut s, "blend");
    let off = json!({"objects": false, "patterns": true, "moveH": 50, "copies": 2});
    give_effects(&mut s, id, &[("distort.transform", json!({"moveH": 100})), ("distort.transform", off)], true);
    assert_eq!(fresh_click(&mut s, 130.0, 50.0), [id], "a click between two steps");
    let inside = Rect::new(126.0, 46.0, 134.0, 54.0);
    assert_eq!(vectorcraft_doc::hit::marquee(&s.doc().unwrap().doc, inside, None, false), [id], "a marquee there");
}

/// With Object Selection by Path Only, a mesh that a Transform effect of its own moves is hit on the
/// outline of the area it paints, and not on the edges between the pieces its colors are drawn with.
#[test]
fn path_only_hits_a_moved_mesh_on_its_outline_alone() {
    let mut s = session();
    let id = live_object(&mut s, "mesh");
    give_effects(&mut s, id, &[("distort.transform", json!({"moveH": 100}))], true);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let vectorcraft_doc::NodeKind::Mesh(mesh) = &mut doc.node_mut(id).unwrap().kind else { panic!("a mesh") };
    mesh.points[0].color = vectorcraft_color::Color::rgb(0.0, 0.0, 1.0);
    let opt = vectorcraft_doc::hit::HitOptions { path_only: true, tol: 1.0, ..Default::default() };
    let at = |x: f64, y: f64| vectorcraft_doc::hit::hit_test(doc, Point::new(x, y), opt).map(|h| h.leaf);
    for (x, y) in [(120.2, 30.0), (139.8, 30.0), (130.0, 20.2), (130.0, 39.8), (120.95, 30.0), (139.05, 30.0), (130.0, 20.95), (130.0, 39.05)] {
        assert_eq!(at(x, y), Some(id), "on the outline at ({x}, {y})");
    }
    for x in 123..138 {
        for y in 23..38 {
            assert_eq!(at(f64::from(x), f64::from(y)), None, "inside at ({x}, {y})");
        }
    }
    let opt = vectorcraft_doc::hit::PathTouchOptions { ignore_fills: true, ..Default::default() };
    let along = |points: &[(f64, f64)]| {
        let points: Vec<Point> = points.iter().map(|&(x, y)| Point::new(x, y)).collect();
        vectorcraft_doc::hit::touched_by_path(doc, &points, opt)
    };
    assert!(along(&[(122.0, 22.0), (138.0, 25.0), (123.0, 37.0)]).is_empty(), "a line inside");
    assert!(along(&[(110.0, 15.0), (150.0, 15.0)]).is_empty(), "a line past it");
    assert_eq!(along(&[(115.0, 30.0), (130.0, 30.0)]), [id], "a line into it");
    assert_eq!(along(&[(115.0, 30.0), (145.0, 31.0)]), [id], "a line across it");
    assert_eq!(along(&[(110.0, 30.0), (120.0, 30.0)]), [id], "a line that ends on its edge");
    assert_eq!(along(&[(125.0, 40.0), (135.0, 40.0)]), [id], "a line along its edge");
}

/// The empty space between a placed document or a blend and the copy that its own Transform makes
/// takes no click and no marquee; the object and its copy do.
#[test]
fn the_space_between_the_copies_of_a_live_object_takes_no_click() {
    for kind in ["blend", "placed document"] {
        let mut s = session();
        let id = live_object(&mut s, kind);
        give_effects(&mut s, id, &[("distort.transform", json!({"moveH": 100, "copies": 1}))], true);
        assert_eq!(fresh_click(&mut s, 30.0, 30.0), [id], "{kind}: the object");
        assert_eq!(fresh_click(&mut s, 130.0, 30.0), [id], "{kind}: its copy");
        assert!(fresh_click(&mut s, 80.0, 30.0).is_empty(), "{kind}: a click between them");
        let between = Rect::new(76.0, 26.0, 84.0, 34.0);
        assert!(vectorcraft_doc::hit::marquee(&s.doc().unwrap().doc, between, None, false).is_empty(), "{kind}: a marquee between them");
    }
}

/// A Transform with Transform Objects off makes no copies, whatever number it holds: a blend still
/// takes a click between its steps.
#[test]
fn a_transform_that_leaves_objects_alone_makes_no_copies_to_click_between() {
    let mut s = session();
    let id = live_object(&mut s, "blend");
    give_effects(&mut s, id, &[("distort.transform", json!({"moveH": 100, "copies": 1, "objects": false}))], true);
    assert_eq!(fresh_click(&mut s, 30.0, 50.0), [id], "between two steps");
    assert!(fresh_click(&mut s, 130.0, 30.0).is_empty(), "no copy");
}

/// A marquee in the art of a clip group touches a turned placed document that a Transform effect of
/// its own moves where the page is drawn, and not in a corner of the box round it.
#[test]
fn a_marquee_under_a_mask_leaves_the_box_corners_of_a_moved_turned_page() {
    use vectorcraft_doc::{Appearance, Node, NodeKind};
    let mut s = session();
    let id = live_object(&mut s, "placed document");
    give_effects(&mut s, id, &[("distort.transform", json!({"moveH": 100}))], true);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let layer = doc.layers[0].id;
    let mut page = (*doc.remove(id).unwrap()).clone();
    let NodeKind::PlacedDocument(placed) = &mut page.kind else { panic!("a placed document") };
    // Drawn as a square on its corner: 28 pt wide and high round (130, 34).
    placed.xf = craft_geom::Affine::translate((30.0, 20.0)) * craft_geom::Affine::rotate(std::f64::consts::FRAC_PI_4);
    let clip = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)), Appearance::default());
    let mut group = Node::group(doc.alloc_id(), vec![clip.into(), page.into()]);
    group.set_clips(true);
    doc.insert(Some(layer), 0, group).unwrap();
    let touched = |x: f64, y: f64| vectorcraft_doc::hit::marquee(doc, Rect::new(x, y, x + 3.0, y + 3.0), None, true);
    assert_eq!(touched(128.0, 32.0), [id], "on the page");
    assert!(touched(117.0, 21.0).is_empty(), "a corner of its box");
    assert!(touched(28.0, 32.0).is_empty(), "its own place");
}

/// Direct Selection takes a key of a blend that a Transform effect of the blend moves where the key
/// is drawn, and nothing at the place it is stored.
#[test]
fn direct_selection_takes_a_moved_blends_key_where_it_is_drawn() {
    let mut s = session();
    let blend = live_object(&mut s, "blend");
    let key = s.doc().unwrap().doc.node(blend).unwrap().children().unwrap()[0].id;
    give_effects(&mut s, blend, &[("distort.transform", json!({"moveH": 100}))], true);
    let mut take = |x: f64| {
        run(&mut s, "select.none", json!({}));
        press(&mut s, "directSelection", (x, 30.0), (x, 30.0), Mods::default())
    };
    assert_eq!(take(130.0), [key]);
    assert!(take(30.0).is_empty());
}

/// The end of a blend's spine, at the center of its first key, takes a Direct Selection press at the
/// blend's own place while the blend is selected and shows its spine. Unselected, it takes one only
/// where a geometry effect of the blend, or of a group round it, still draws the blend there.
#[test]
fn the_spine_of_an_unselected_blend_is_pressed_only_where_the_blend_is_drawn() {
    let press_at = |s: &mut Session, x: f64| press(s, "directSelection", (x, 30.0), (x, 30.0), Mods::default());
    let transform = ("distort.transform", json!({"moveH": 100}));
    for grouped in [false, true] {
        let mut s = session();
        let blend = live_object(&mut s, "blend");
        let moved = if grouped { id_of(&run(&mut s, "object.group", json!({"ids": [blend.0]}))) } else { blend };
        run(&mut s, "select.none", json!({}));
        assert_eq!(press_at(&mut s, 30.0), [blend], "grouped {grouped}: the spine's end without an effect");
        give_effects(&mut s, moved, std::slice::from_ref(&transform), true);
        run(&mut s, "select.none", json!({}));
        assert!(press_at(&mut s, 30.0).is_empty(), "grouped {grouped}: nothing is drawn there");
        give_effects(&mut s, moved, std::slice::from_ref(&transform), false);
        run(&mut s, "select.none", json!({}));
        assert_eq!(press_at(&mut s, 30.0), [blend], "grouped {grouped}: the effect is hidden");
        give_effects(&mut s, moved, &[("path.offsetPath", json!({"offset": 2}))], true);
        run(&mut s, "select.none", json!({}));
        assert_eq!(press_at(&mut s, 30.0), [blend], "grouped {grouped}: the effect draws the blend there");
        run(&mut s, "select.none", json!({}));
        run(&mut s, "prefs.set", json!({"key": "objectSelectionByPathOnly", "value": true}));
        assert_eq!(press_at(&mut s, 30.0), [blend], "grouped {grouped}: also when objects are selected by their paths only");
        run(&mut s, "prefs.set", json!({"key": "objectSelectionByPathOnly", "value": false}));
        give_effects(&mut s, moved, &[("distort.transform", json!({"moveV": -20}))], true);
        run(&mut s, "select.none", json!({}));
        assert_eq!(pixel(&s, 30, 30), WHITE, "grouped {grouped}: between two steps");
        press(&mut s, "directSelection", (30.0, 30.0), (60.0, 30.0), Mods::default());
        let doc = &s.active().unwrap().doc;
        let lefts: Vec<f64> = doc.node(blend).unwrap().children().unwrap().iter().map(|key| doc.bounds_of(&[key.id], false).unwrap().x0).collect();
        assert!((lefts[0] - lefts[1]).abs() < 1e-6, "grouped {grouped}: a drag there moves no single spine point, {lefts:?}");
    }
}

/// The canvas shows the spine of a blend that is selected, or has a selected key, at the blend's own
/// place, and Direct Selection presses its points there, also when a Transform moves the blend.
#[test]
fn the_spine_of_a_moved_blend_is_pressed_in_place_while_it_shows() {
    let press_at = |s: &mut Session, x: f64| press(s, "directSelection", (x, 30.0), (x, 30.0), Mods::default());
    let mut s = session();
    let blend = live_object(&mut s, "blend");
    let key = s.active().unwrap().doc.node(blend).unwrap().children().unwrap()[0].id;
    give_effects(&mut s, blend, &[("distort.transform", json!({"moveH": 100}))], true);
    run(&mut s, "select.set", json!({"ids": [blend.0]}));
    assert_eq!(press_at(&mut s, 30.0), [blend], "the blend is selected");
    run(&mut s, "select.none", json!({}));
    assert_eq!(press_at(&mut s, 130.0), [key]);
    assert_eq!(press_at(&mut s, 30.0), [blend], "its key is selected");
}

#[test]
fn selection_edge_hidden_appearance_leaf_shadow_leaves_blank_strip_shearing() {
    selection_edge_unpainted_leaf_shadow_still_shears(true);
}

#[test]
fn selection_edge_no_paint_leaf_shadow_leaves_blank_strip_shearing() {
    selection_edge_unpainted_leaf_shadow_still_shears(false);
}

fn selection_edge_unpainted_leaf_shadow_still_shears(hidden: bool) {
    let mut s = session();
    let a = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
    shadow(&mut s, a, 40.0);
    assert_ne!(pixel(&s, 92, 40), WHITE, "the painted leaf initially casts a shadow");
    let count = s.doc().unwrap().doc.node(a).unwrap().appearance.items.len();
    if hidden {
        for index in 0..count {
            run(&mut s, "appearance.setItem", json!({"ids": [a.0], "index": index, "visible": false}));
        }
    } else {
        let node = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(a).unwrap();
        for item in &mut node.appearance.items {
            *item.paint_mut() = vectorcraft_color::Paint::None;
        }
    }
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    let before = s.doc().unwrap().doc.node(a).unwrap().clone();
    assert!(before.children().is_none());
    assert_eq!(pixel(&s, 92, 40), WHITE, "an unpainted leaf supplies no shadow source");
    assert_eq!(s.cursor(Point::new(92.0, 40.0), Mods::default(), v), Cursor::ShearV);
    assert_eq!(press(&mut s, "selection", (92.0, 40.0), (92.0, 50.0), Mods::default()), [a]);
    assert_ne!(s.doc().unwrap().doc.node(a).unwrap(), &before);
}
