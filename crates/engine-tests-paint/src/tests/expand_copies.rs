//! Expand of objects that a Transform effect copies: the copies keep their shadows, brushes and reshaped outlines.

use craft_geom::{FillRule, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_doc::{Appearance, AppearanceItem, Node, NodeKind, PatternDef, StrokeLayer, TextKind};
use vectorcraft_render::Rendered;
use vectorcraft_render::effects::new_effect;

use super::expand_knockout::{cast_shadow, differing, expand, made, node, render, run, select, session, square};
use crate::*;

/// The commands that make plain art of an object with effects.
const EXPAND: [&str; 2] = ["effect.expandAppearance", "object.expand"];

/// A red object of `kind` at (40, 40), 40 pt high.
fn red_object(s: &mut Session, kind: &str) -> NodeId {
    if kind == "type" {
        return made(s, "text.create", json!({"x": 40, "y": 80, "text": "HH", "size": 48, "color": "#ff0000"}));
    }
    let id = square(s, 40, 40, Color::rgb(1.0, 0.0, 0.0));
    select(s, &[id]);
    // The object that `command` makes of the square and a smaller one in it.
    let with_inner = |s: &mut Session, command: &str, params: Value| {
        let inner = square(s, 50, 10, Color::rgb(1.0, 0.0, 0.0));
        select(s, &[id, inner]);
        made(s, command, params)
    };
    match kind {
        "compound path" => with_inner(s, "object.compoundPath.make", json!({})),
        "group" => with_inner(s, "object.group", json!({})),
        "blend" => with_inner(s, "object.blend.make", json!({"spacing": "steps", "steps": 1})),
        "layer" => s.doc().unwrap().doc.layers[0].id,
        "image" => made(s, "object.rasterize", json!({"ppi": 72})),
        "symbol instance" => made(s, "symbol.new", json!({"name": "Red"})),
        "3D object" => {
            let front = json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0, "depth": 20, "shade": false});
            apply_effect(s, id, None, "threeD.extrude", front);
            id
        }
        _ => id,
    }
}

/// Give `id` a Transform effect that makes one copy, `across` to the right and `down`.
fn copy(s: &mut Session, id: NodeId, across: u32, down: u32) {
    let params = json!({"moveH": across, "moveV": down, "copies": 1});
    run(s, "effect.apply", json!({"ids": [id.0], "item": null, "effect": "distort.transform", "params": params}));
}

fn undo(s: &mut Session) {
    run(s, "edit.undo", json!({}));
}

fn count(r: &Rendered, test: impl Fn(&[u8; 4]) -> bool) -> usize {
    r.pixels.as_chunks::<4>().0.iter().filter(|p| test(p)).count()
}

/// Is `p` in the full red of a [`red_object`], where no shadow falls on it?
fn is_red(p: &[u8; 4]) -> bool {
    p[0] > 240 && p[1] < 16 && p[2] < 16
}

fn red_pixels(r: &Rendered) -> usize {
    count(r, is_red)
}

/// The pixels that are more than half the range of a channel apart. The edge of a shadow's image is a little
/// softer than that of the live shadow, by less than that.
fn far_apart(a: &Rendered, b: &Rendered) -> usize {
    let (a, b) = (a.pixels.as_chunks::<4>().0, b.pixels.as_chunks::<4>().0);
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).filter(|(p, q)| p.iter().zip(q.iter()).any(|(x, y)| x.abs_diff(*y) > 128)).count()
}

/// The upper copy casts its shadow on the lower one, and still does when the copies are objects of their own.
#[test]
fn each_copy_of_an_object_keeps_its_shadow_on_the_copies_under_it() {
    for kind in ["path", "compound path", "type", "image", "symbol instance"] {
        let mut s = session();
        let id = red_object(&mut s, kind);
        copy(&mut s, id, 20, 5);
        let without_shadow = red_pixels(&render(&s));
        undo(&mut s);
        cast_shadow(&mut s, id);
        copy(&mut s, id, 20, 5);
        let before = render(&s);
        let red = red_pixels(&before);
        assert!(red + 100 < without_shadow, "{kind}: a shadow falls on a copy: {red} of {without_shadow} pixels stay red");
        for command in EXPAND {
            select(&mut s, &[id]);
            run(&mut s, command, json!({}));
            assert_eq!(node(&s, id).appearance.effects.len(), 0, "{kind}: {command} leaves no live effect");
            let off = far_apart(&before, &render(&s));
            assert!(off < 20, "{kind}: {command}: {off} pixels off the canvas");
            undo(&mut s);
        }
    }
}

/// The artboard on white with its edges drawn at four times the size, as in an export at 72 ppi. An image shows each of
/// its pixels as it is, without smoothing between them.
fn exported(s: &Session) -> Rendered {
    let white = Some([255, 255, 255, 255]);
    let opts = vectorcraft_render::RenderOptions { background: white, supersample: true, smooth_images: false, ..Default::default() };
    vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 200, 200, craft_geom::Affine::IDENTITY, &opts)
}

/// The copy is scaled and moved by parts of a point, so the edges of its hard shadow cover parts of pixels. The
/// image of each shadow starts on a whole pixel, and at 72 ppi it covers the same part of each as the live shadow does
/// in an export.
#[test]
fn shadows_of_copies_cover_the_same_parts_of_pixels_as_in_an_export() {
    // Where an edge of the object and one of its shadow run along the same pixel, an image of the shadow mixes the two. At
    // these offsets none do.
    let mut shadow = hard_shadow();
    shadow["x"] = json!(24);
    shadow["y"] = json!(24);
    for (kind, on_fill) in [("path", false), ("path", true), ("compound path", false), ("compound path", true), ("type", false)] {
        let what = format!("{kind}, shadow of the fill {on_fill}");
        let mut s = session();
        let id = red_object(&mut s, kind);
        let item = on_fill.then(|| painted_item(&s, id, false));
        apply_effect(&mut s, id, item, "stylize.dropShadow", shadow.clone());
        let parts = json!({"scaleH": 151, "scaleV": 151, "moveH": 20.3, "moveV": 5.3, "copies": 1});
        apply_effect(&mut s, id, None, "distort.transform", parts);
        let before = exported(&s);
        for command in EXPAND {
            select(&mut s, &[id]);
            run(&mut s, command, json!({}));
            let mut starts = vec![];
            node(&s, id).walk(&mut |n| {
                if let NodeKind::Image(image) = &n.kind {
                    starts.push(image.xf.translation());
                }
            });
            assert_eq!(starts.len(), 2, "{what}: {command} makes an image for each shadow");
            assert!(starts.iter().all(|at| at.x.fract() == 0.0 && at.y.fract() == 0.0), "{what}: {command}: the images start at {starts:?}");
            let off = differing(&before, &exported(&s));
            assert_eq!(off, 0, "{what}: {command}: {off} pixels off the export");
            undo(&mut s);
        }
    }
}

/// The shadow of a fill or stroke goes with each copy of the object, and with each copy of that fill or stroke
/// alone. It falls on the copies under it, also once they are objects of their own.
#[test]
fn the_shadow_of_a_fill_or_stroke_stays_on_the_copies_under_it() {
    for painted in ["fill", "stroke", "fill of a compound path"] {
        for own_copies in [false, true] {
            let what = format!("{painted}, copies of it alone {own_copies}");
            let mut s = session();
            let stroke = painted == "stroke";
            let id = if painted == "fill of a compound path" { red_object(&mut s, "compound path") } else { painted_square(&mut s, stroke) };
            let item = painted_item(&s, id, stroke);
            let copied = own_copies.then_some(item);
            let copies = json!({"moveH": 20, "moveV": 5, "copies": 1});
            apply_effect(&mut s, id, copied, "distort.transform", copies.clone());
            let without_shadow = red_pixels(&render(&s));
            undo(&mut s);
            apply_effect(&mut s, id, Some(item), "stylize.dropShadow", hard_shadow());
            apply_effect(&mut s, id, copied, "distort.transform", copies);
            let before = render(&s);
            let red = red_pixels(&before);
            assert!(red + 100 < without_shadow, "{what}: a shadow falls on a copy: {red} of {without_shadow} pixels stay red");
            // Object > Expand expands the effects of a fill or stroke only on an object with effects of its own.
            for command in EXPAND.into_iter().take(if own_copies { 1 } else { 2 }) {
                select(&mut s, &[id]);
                run(&mut s, command, json!({}));
                let mut live = 0;
                node(&s, id).walk(&mut |n| {
                    live += n.appearance.effects.len() + n.appearance.items.iter().map(|i| i.effects().len()).sum::<usize>();
                });
                assert_eq!(live, 0, "{what}: {command} leaves no live effect");
                let off = far_apart(&before, &render(&s));
                assert!(off < 20, "{what}: {command}: {off} pixels off the canvas");
                undo(&mut s);
            }
        }
    }
}

/// How many images `art` holds.
fn images_in(art: &Node) -> usize {
    let mut images = 0;
    art.walk(&mut |n| images += usize::from(matches!(n.kind, NodeKind::Image(_))));
    images
}

/// Give `id` a blue stroke of 4 pt over its fill.
fn stroke_blue(s: &mut Session, id: NodeId) {
    run(s, "paint.setStroke", json!({"ids": [id.0], "color": "#0000ff"}));
    run(s, "stroke.set", json!({"ids": [id.0], "weight": 4}));
}

fn on_white(s: &mut Session) {
    run(s, "document.rasterEffectsSettings", json!({"background": "white"}));
}

/// With the white background of the Document Raster Effects Settings the shadows of the object, or of its fill or
/// stroke, stay in one image below all copies. An opaque image below each copy would hide the copies under it, and
/// one below the stroke would hide the fill.
#[test]
fn shadows_of_copies_on_a_white_background_stay_in_one_image_below_them() {
    for on in ["object", "fill", "stroke"] {
        let mut s = session();
        let id = red_object(&mut s, "path");
        if on == "stroke" {
            stroke_blue(&mut s, id);
        }
        let colored = |s: &Session| {
            let r = render(s);
            (red_pixels(&r), count(&r, |p| p[0] < 16 && p[1] < 16 && p[2] > 240))
        };
        copy(&mut s, id, 20, 5);
        let without_shadow = colored(&s);
        undo(&mut s);
        on_white(&mut s);
        let item = (on != "object").then(|| painted_item(&s, id, on == "stroke"));
        apply_effect(&mut s, id, item, "stylize.dropShadow", hard_shadow());
        copy(&mut s, id, 20, 5);
        run(&mut s, "effect.expandAppearance", json!({"ids": [id.0]}));
        let art = node(&s, id);
        assert_eq!(images_in(&art), 1, "shadow of the {on}: one image for both squares");
        let lowest = art.children().unwrap().first().unwrap();
        assert!(matches!(lowest.kind, NodeKind::Image(_)), "shadow of the {on}: the image lies below both squares");
        assert_eq!(colored(&s), without_shadow, "shadow of the {on}: both squares show whole");
        let x = if on == "stroke" { 120 } else { 110 };
        assert!(render(&s).pixel(x, 90)[0] < 16, "the shadow of the {on} shows beside the squares");
    }
}

/// White covers nothing in Multiply and Darken, so there each copy has an image, and its shadow falls on the copy
/// under it.
#[test]
fn multiplied_and_darkened_shadows_stay_with_each_copy_on_a_white_background() {
    for mode in ["multiply", "darken"] {
        for on_stroke in [false, true] {
            let what = format!("{mode}, on the stroke {on_stroke}");
            let mut s = session();
            let id = red_object(&mut s, "path");
            if on_stroke {
                stroke_blue(&mut s, id);
            }
            on_white(&mut s);
            let item = on_stroke.then(|| painted_item(&s, id, true));
            let shadow = json!({"x": 20, "y": 20, "blur": 0, "opacity": 100, "mode": mode});
            apply_effect(&mut s, id, item, "stylize.dropShadow", shadow);
            copy(&mut s, id, 20, 5);
            let before = render(&s);
            run(&mut s, "effect.expandAppearance", json!({"ids": [id.0]}));
            assert_eq!(images_in(&node(&s, id)), 2, "{what}: an image for each square");
            let off = far_apart(&before, &render(&s));
            assert!(off < 20, "{what}: {off} pixels off the canvas");
        }
    }
}

/// The lowest object of `art`, which paints first.
fn lowest(art: &Node) -> &Node {
    art.children().and_then(|c| c.first()).map_or(art, |c| lowest(c))
}

/// How many of the pixels that `art` paints on the white page look different in `shown`.
fn changed_paint(art: &Rendered, shown: &Rendered) -> usize {
    let (art, shown) = (art.pixels.as_chunks::<4>().0, shown.pixels.as_chunks::<4>().0);
    assert_eq!(art.len(), shown.len());
    let painted = |p: &[u8; 4]| p[..3].iter().any(|v| *v < 64);
    let differs = |p: &[u8; 4], q: &[u8; 4]| p.iter().zip(q.iter()).any(|(x, y)| x.abs_diff(*y) > 128);
    art.iter().zip(shown).filter(|(p, q)| painted(p) && differs(p, q)).count()
}

/// On a white background one image below both copies holds the shadows of a group, a layer, a live object or an object
/// with a 3D effect too. A Multiply shadow falls on the copy under it, as on the canvas.
#[test]
fn an_object_of_any_kind_keeps_one_image_below_its_copies_on_a_white_background() {
    for kind in ["path", "group", "layer", "blend", "3D object"] {
        for mode in ["normal", "multiply"] {
            let what = format!("{kind}, {mode}");
            let mut s = session();
            let id = red_object(&mut s, kind);
            copy(&mut s, id, 20, 5);
            let plain = render(&s);
            undo(&mut s);
            on_white(&mut s);
            let shadow = json!({"x": 20, "y": 20, "blur": 0, "opacity": 100, "mode": mode});
            apply_effect(&mut s, id, None, "stylize.dropShadow", shadow);
            copy(&mut s, id, 20, 5);
            let live = render(&s);
            let fallen = changed_paint(&plain, &live);
            assert!(fallen > 100, "{what}: the canvas draws a shadow on the copy under it: {fallen} pixels");
            expand(&mut s, id);
            let (art, shown) = (node(&s, id), render(&s));
            if mode == "multiply" {
                let off = far_apart(&live, &shown);
                assert!(off < 20, "{what}: {off} pixels off the canvas");
                continue;
            }
            assert_eq!(images_in(&art), 1, "{what}: one image for both copies");
            assert!(matches!(lowest(&art).kind, NodeKind::Image(_)), "{what}: the image lies below both copies");
            let hidden = changed_paint(&plain, &shown);
            assert!(hidden < 20, "{what}: both copies show whole: {hidden} pixels do not");
            assert!(shown.pixel(110, 90)[0] < 16, "{what}: the shadow shows beside the copies");
        }
    }
}

/// An image with the shadow of a stroke over other paint would hide that paint with white. One image below the whole
/// object holds the shadow then, also without copies. Shadows of two modes share a Normal image.
#[test]
fn the_shadow_of_an_upper_stroke_hides_no_paint_of_its_object_on_a_white_background() {
    let cases: [(_, &[_]); _] = [
        ("path", &["normal"]),
        ("path", &["multiply", "darken"]),
        ("compound path", &["normal"]),
        ("type", &["normal"]),
        ("type in a painted frame", &["normal"]),
        ("group", &["normal"]),
        ("layer", &["normal"]),
    ];
    for (kind, modes) in cases {
        let what = format!("{kind}, {}", modes.join(" and "));
        let framed = kind == "type in a painted frame";
        let mut s = session();
        let id = if framed || kind == "type" {
            made(&mut s, "text.create", json!({"x": 30, "y": 140, "text": "H", "size": 120, "color": "#ff0000"}))
        } else {
            red_object(&mut s, kind)
        };
        if framed {
            put_in_green_frame(&mut s, id);
        }
        let item = stroke_on_top(&mut s, id);
        let plain = render(&s);
        on_white(&mut s);
        for &mode in modes {
            let shadow = json!({"x": 6, "y": 6, "blur": 0, "opacity": 100, "mode": mode});
            apply_effect(&mut s, id, Some(item), "stylize.dropShadow", shadow);
        }
        let fallen = changed_paint(&plain, &render(&s));
        assert!(fallen > 100, "{what}: the canvas draws the shadow on the paint under the stroke: {fallen} pixels");
        expand(&mut s, id);
        let (art, shown) = (node(&s, id), render(&s));
        assert_eq!(images_in(&art), 1, "{what}: one image");
        assert!(matches!(lowest(&art).kind, NodeKind::Image(_)), "{what}: the image lies below the object");
        let hidden = changed_paint(&plain, &shown);
        assert!(hidden < 20, "{what}: the object shows whole: {hidden} pixels do not");
        // The frame covers all of the shadow.
        let dark = count(&shown, |p| p[..3].iter().all(|v| *v < 16));
        assert_eq!(dark > 50, !framed, "{what}: the shadow shows beside the stroke: {dark} pixels");
    }
}

/// With Clipping Mask the white lies only under the pixels that a shadow draws. A hard shadow of full opacity covers that
/// white, so it falls on the fill under its stroke and on the copy under it, as on the canvas. A translucent one shows
/// the white and stays below all paint.
#[test]
fn a_shadow_that_covers_the_white_of_a_clipping_mask_falls_on_the_paint_under_it() {
    for (on_copies, opacity) in [(true, 100), (true, 50), (false, 100), (false, 50)] {
        let what = format!("copies {on_copies}, opacity {opacity}");
        let mut s = session();
        let id = red_object(&mut s, "path");
        let item = (!on_copies).then(|| stroke_on_top(&mut s, id));
        if on_copies {
            copy(&mut s, id, 20, 5);
        }
        let plain = render(&s);
        if on_copies {
            undo(&mut s);
        }
        run(&mut s, "document.rasterEffectsSettings", json!({"background": "white", "clippingMask": true, "antiAlias": false}));
        let shadow = json!({"x": 10, "y": 10, "blur": 0, "opacity": opacity, "mode": "normal"});
        apply_effect(&mut s, id, item, "stylize.dropShadow", shadow);
        if on_copies {
            copy(&mut s, id, 20, 5);
        }
        let live = render(&s);
        let fallen = red_pixels(&plain) - red_pixels(&live);
        assert!(fallen > 100, "{what}: the canvas draws the shadow on the paint under it: {fallen} pixels");
        run(&mut s, "effect.expandAppearance", json!({"ids": [id.0]}));
        let shown = render(&s);
        if opacity == 100 {
            let off = far_apart(&live, &shown);
            assert!(off < 20, "{what}: {off} pixels off the canvas");
        } else {
            assert_eq!(red_pixels(&shown), red_pixels(&plain), "{what}: all paint shows whole");
        }
    }
}

/// Put the type `id` in a frame with a green fill, larger than the type and its shadow.
fn put_in_green_frame(s: &mut Session, id: NodeId) {
    s.edit("Frame", |d, _| {
        let NodeKind::Text(text) = &mut d.node_mut(id).unwrap().kind else { panic!("the object is type") };
        text.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(-10.0, -130.0, 130.0, 50.0)) };
        text.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), Paint::None, 0.0)));
        Ok(())
    })
    .unwrap();
}

/// Put a blue stroke of 4 pt over the other paint of `id`. Returns its place among the fills and strokes.
fn stroke_on_top(s: &mut Session, id: NodeId) -> usize {
    s.edit("Stroke", |d, _| {
        let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
        d.node_mut(id).unwrap().appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(blue, 4.0)));
        Ok(())
    })
    .unwrap();
    node(s, id).appearance.items.len() - 1
}

/// The image of a blurred object replaces it. One image holds both copies on a white background, as the image of the upper
/// copy alone would hide the lower one.
#[test]
fn blurred_copies_share_one_image_on_a_white_background() {
    for kind in ["group", "layer", "blend"] {
        let mut s = session();
        let id = red_object(&mut s, kind);
        on_white(&mut s);
        apply_effect(&mut s, id, None, "blur.gaussian", json!({"radius": 4}));
        copy(&mut s, id, 20, 5);
        let live = render(&s);
        expand(&mut s, id);
        assert_eq!(images_in(&node(&s, id)), 1, "{kind}: one image for both copies");
        let off = far_apart(&live, &render(&s));
        assert!(off < 20, "{kind}: {off} pixels off the canvas");
        undo(&mut s);
        assert_eq!(node(&s, id).appearance.effects.len(), 2, "{kind}: one undo step brings back both effects");
    }
}

/// The Leaves brush takes its random values along the path and the copies that Transform effects make of it in turn,
/// so the leaves of a copy are not those of the path. Expand draws the same leaves, also with a shadow before, after
/// or between the Transform effects, and with copies whose strokes scale. On a white raster effects background the
/// shadows are in one image below all copies and fall on none of them, so there they lie beside the page.
#[test]
fn a_random_brush_keeps_its_art_along_the_copies_of_a_path() {
    let cases: [&[_]; _] = [
        &["copy"],
        &["shadow", "copy"],
        &["copy", "shadow"],
        &["near copy", "shadow", "copy"],
        &["near copy", "copy with its strokes"],
        &["white", "near copy", "far shadow", "copy"],
        &["white", "far shadow of the stroke", "near copy", "copy"],
    ];
    for steps in cases {
        let what = steps.join(", ");
        let mut s = session();
        let id = made(&mut s, "path.create", json!({"d": "M30 50 C60 20 120 120 170 80"}));
        run(&mut s, "paint.setFill", json!({"none": true}));
        run(&mut s, "paint.setStroke", json!({"color": "#ff0000"}));
        run(&mut s, "stroke.set", json!({"weight": 2}));
        run(&mut s, "brush.apply", json!({"name": "Leaves"}));
        for &step in steps {
            match step {
                "copy" => copy(&mut s, id, 0, 60),
                "near copy" => copy(&mut s, id, 0, 30),
                "copy with its strokes" => {
                    apply_effect(&mut s, id, None, "distort.transform", json!({"moveV": 60, "copies": 1, "strokes": true}));
                }
                "shadow" => cast_shadow(&mut s, id),
                "far shadow" => apply_effect(&mut s, id, None, "stylize.dropShadow", far_shadow()),
                "far shadow of the stroke" => {
                    let item = painted_item(&s, id, true);
                    apply_effect(&mut s, id, Some(item), "stylize.dropShadow", far_shadow());
                }
                "white" => on_white(&mut s),
                _ => panic!("no step {step}"),
            }
        }
        let before = render(&s);
        let leaves = count(&before, |p| p[1] > p[0]);
        assert!(leaves > 1000, "{what}: the green leaves draw: {leaves} pixels");
        if what == "copy" {
            let pixels = (0..100).flat_map(|y| (0..200).map(move |x| (x, y)));
            let other = pixels.filter(|&(x, y)| before.pixel(x, y)[0].abs_diff(before.pixel(x, y + 60)[0]) > 64).count();
            assert!(other > 500, "the leaves of the copy are not those of the path: {other} pixels differ");
        }
        for command in EXPAND {
            select(&mut s, &[id]);
            run(&mut s, command, json!({}));
            let mut brushed = 0;
            node(&s, id).walk(&mut |n| {
                let brushes = |i: &&AppearanceItem| matches!(i, AppearanceItem::Stroke(st) if st.brush.is_some());
                brushed += n.appearance.items.iter().filter(brushes).count();
            });
            assert_eq!(brushed, 0, "{what}: {command} makes art of the brush");
            let off = far_apart(&before, &render(&s));
            assert!(off < 20, "{what}: {command}: {off} pixels off the canvas");
            undo(&mut s);
        }
    }
}

fn apply_effect(s: &mut Session, id: NodeId, item: Option<usize>, effect: &str, params: Value) {
    run(s, "effect.apply", json!({"ids": [id.0], "item": item, "effect": effect, "params": params}));
}

/// The params of a hard black Drop Shadow, 20 pt to the right and down.
fn hard_shadow() -> Value {
    json!({"x": 20, "y": 20, "blur": 0, "opacity": 100, "mode": "normal"})
}

/// The params of a hard black Drop Shadow that lies beside the page.
fn far_shadow() -> Value {
    json!({"x": 300, "y": 0, "blur": 0, "opacity": 100, "mode": "normal"})
}

/// A square with either a fill or a 4 pt stroke.
fn painted_square(s: &mut Session, stroke: bool) -> NodeId {
    let id = red_object(s, "path");
    if stroke {
        run(s, "paint.setFill", json!({"ids": [id.0], "none": true}));
        run(s, "paint.setStroke", json!({"ids": [id.0], "color": "#ff0000"}));
        run(s, "stroke.set", json!({"ids": [id.0], "weight": 4}));
    }
    id
}

/// The place of the stroke of `id` among its fills and strokes, or of its fill.
fn painted_item(s: &Session, id: NodeId, stroke: bool) -> usize {
    node(s, id).appearance.items.iter().position(|i| i.is_fill() != stroke).unwrap()
}

/// Both commands turn `id` into art that looks as `before`, the canvas with the live effects.
fn assert_expands_like_canvas(s: &mut Session, id: NodeId, before: &Rendered, what: &str) {
    for command in EXPAND {
        select(s, &[id]);
        let made = run(s, command, json!({}))["ids"].as_array().unwrap().clone();
        let live = |made: &Value| !node(s, NodeId(made.as_u64().unwrap())).appearance.effects.is_empty();
        assert!(!made.is_empty() && !made.iter().any(live), "{what}: {command} leaves live object effects");
        let off = far_apart(before, &render(s));
        undo(s);
        assert!(off < 20, "{what}: {command}: {off} pixels off the canvas");
    }
}

/// The copy overlaps the square by 5 pt, so an effect that reshapes the two together makes other art than one
/// that reshapes each alone.
#[test]
fn later_object_effects_keep_the_look_of_joined_copies() {
    let cases: [(_, _, &[_]); _] = [
        ("inset", false, &["copy", "inset"]),
        ("inset and shadow", false, &["copy", "inset", "shadow"]),
        ("shadow and inset", false, &["shadow", "copy", "inset"]),
        ("inset before a copied shadow", false, &["copy", "inset", "shadow", "copy"]),
        ("inset after a copied shadow", false, &["copy", "shadow", "copy", "inset"]),
        ("inset after a copied shadow on white", false, &["white", "copy", "far shadow", "wide copy", "inset"]),
        ("outset on a stroked path", true, &["copy", "outset"]),
        ("Roughen", false, &["copy", "roughen"]),
        ("Tweak", false, &["copy", "tweak"]),
        ("Scribble", false, &["copy", "scribble"]),
        ("Zig Zag after Outline Stroke", true, &["copy", "outline", "zigzag"]),
    ];
    for (what, stroke, steps) in cases {
        let mut s = session();
        let id = painted_square(&mut s, stroke);
        for &step in steps {
            let (effect, params) = match step {
                "copy" => {
                    copy(&mut s, id, 35, 0);
                    continue;
                }
                "wide copy" => {
                    copy(&mut s, id, 70, 0);
                    continue;
                }
                "shadow" => {
                    cast_shadow(&mut s, id);
                    continue;
                }
                "white" => {
                    on_white(&mut s);
                    continue;
                }
                "far shadow" => ("stylize.dropShadow", far_shadow()),
                "inset" => ("path.offsetPath", json!({"offset": -6})),
                "outset" => ("path.offsetPath", json!({"offset": 6})),
                "roughen" => ("distort.roughen", json!({"size": 12, "detail": 15})),
                "tweak" => ("distort.tweak", json!({"h": 14, "v": 12})),
                "scribble" => ("stylize.scribble", json!({})),
                "outline" => ("path.outlineStroke", json!({})),
                "zigzag" => ("distort.zigZag", json!({"size": 3, "ridges": 3})),
                _ => panic!("{what}: no effect {step}"),
            };
            apply_effect(&mut s, id, None, effect, params);
        }
        let before = render(&s);
        if what == "inset" {
            assert!(red_pixels(&before) > 2 * 28 * 28, "{what}: the inset covers more than two inset squares");
            assert!(is_red(&before.pixel(77, 60)), "{what}: the strip that an inset of each square leaves free is red");
        }
        assert_expands_like_canvas(&mut s, id, &before, what);
    }
}

#[test]
fn fill_and_stroke_effects_keep_the_look_of_joined_copies() {
    let cases = [
        ("path.offsetPath", json!({"offset": -6})),
        ("warp.arc", json!({"bend": 35})),
        ("distort.transform", json!({"rotate": 30})),
        ("convertToShape.rectangle", json!({"relative": true, "extraW": -14, "extraH": 6})),
    ];
    for (effect, params) in cases {
        for stroke in [false, true] {
            let mut s = session();
            let id = painted_square(&mut s, stroke);
            let item = painted_item(&s, id, stroke);
            copy(&mut s, id, 35, 0);
            apply_effect(&mut s, id, Some(item), effect, params.clone());
            let before = render(&s);
            assert_expands_like_canvas(&mut s, id, &before, &format!("{effect}, stroke {stroke}"));
        }
    }
}

/// Outline and Vector Bevel take each path as a shape, so they would draw edges between two paths that overlap. The own
/// fill of a group paints the copies as well when a geometry effect of the group reshapes its members.
#[test]
fn a_member_expanded_alone_keeps_its_copies_together_for_group_effects() {
    let cases = [
        ("path.offsetPath", json!({"offset": -6}), false),
        ("distort.roughen", json!({"size": 12, "detail": 15}), false),
        ("distort.twist", json!({"angle": 90}), true),
        ("pathfinder.outline", json!({}), false),
        ("stylize.vectorBevel", json!({}), false),
    ];
    for (effect, params, own_fill) in cases {
        let mut s = session();
        let id = red_object(&mut s, "path");
        let group = made(&mut s, "object.group", json!({}));
        copy(&mut s, id, 35, 0);
        let item = own_fill.then(|| {
            apply_effect(&mut s, group, None, "distort.transform", json!({"moveH": 10}));
            run(&mut s, "appearance.addFill", json!({"ids": [group.0]}));
            let item = node(&s, group).appearance.items.iter().position(AppearanceItem::is_fill).unwrap();
            run(&mut s, "paint.setFill", json!({"ids": [group.0], "item": item, "color": "#0000ff"}));
            item
        });
        apply_effect(&mut s, group, item, effect, params);
        let before = render(&s);
        assert!(!own_fill || count(&before, |p| p[2] > 240 && p[0] < 16) > 40 * 60, "{effect}: the fill paints both squares");
        run(&mut s, "effect.expandAppearance", json!({"ids": [id.0]}));
        assert!(node(&s, id).appearance.effects.is_empty(), "{effect}: the member's Transform is baked");
        let off = differing(&before, &render(&s));
        assert!(off < 20, "{effect}: {off} pixels off the canvas");
    }
}

/// The pattern "Copies". Its 40 pt tile holds the path `id` with an even-odd red fill from 0 to 24 pt, whose Transform
/// makes one copy 12 pt to the right.
fn copies_pattern(id: NodeId) -> PatternDef {
    let fill = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let mut art = Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 24.0, 40.0)), fill);
    if let NodeKind::Path { rule, .. } = &mut art.kind {
        *rule = FillRule::EvenOdd;
    }
    let copies = new_effect("distort.transform", &json!({"moveH": 12, "copies": 1})).unwrap();
    art.appearance.items[0].effects_mut().push(copies);
    PatternDef { tile: Rect::new(0.0, 0.0, 40.0, 40.0), ..PatternDef::new("Copies", vec![Arc::new(art)]) }
}

/// The even-odd rule leaves a hole where the copies in the tile overlap. The Offset Path of the group is none of the tile's
/// effects. Each look is drawn on a thread of its own, which has drawn no tile before.
#[test]
fn an_offset_around_a_patterned_object_leaves_the_copies_in_the_tile_alone() {
    let look = |expand: bool| {
        let drawn = std::thread::spawn(move || {
            let mut s = session();
            let id = red_object(&mut s, "path");
            let group = made(&mut s, "object.group", json!({}));
            s.edit("Pattern", |d, _| {
                let tile = d.alloc_id();
                d.patterns.push(copies_pattern(tile));
                let pattern = Paint::Pattern { pattern: "Copies".into(), xf: Default::default() };
                d.node_mut(id).unwrap().appearance = Appearance::basic(pattern, Paint::None, 0.0).into();
                Ok(())
            })
            .unwrap();
            apply_effect(&mut s, id, None, "blur.gaussian", json!({"radius": 1}));
            apply_effect(&mut s, group, None, "path.offsetPath", json!({"offset": 6}));
            if expand {
                run(&mut s, "effect.expandAppearance", json!({"ids": [id.0]}));
                assert!(node(&s, id).appearance.effects.is_empty(), "the Blur is baked");
            }
            let shown = render(&s);
            [46, 58, 70].map(|x| is_red(&shown.pixel(x, 60)))
        });
        drawn.join().unwrap()
    };
    assert_eq!([look(false), look(true)], [[true, false, true]; 2], "on the canvas and expanded");
}

/// Expand Fill turns a scaled pattern into its tiles with the effects in them applied. An Offset Path on the group around
/// the filled object takes none of the copies in a tile together.
#[test]
fn an_offset_around_a_scaled_pattern_leaves_the_copies_in_its_expanded_tiles_alone() {
    let paths = |offset: bool| {
        let mut s = session();
        let id = red_object(&mut s, "path");
        let group = made(&mut s, "object.group", json!({}));
        s.edit("Pattern", |d, _| {
            let tile = d.alloc_id();
            d.patterns.push(copies_pattern(tile));
            let pattern = Paint::Pattern { pattern: "Copies".into(), xf: Affine::scale(2.0) };
            d.node_mut(id).unwrap().appearance = Appearance::basic(pattern, Paint::None, 0.0).into();
            Ok(())
        })
        .unwrap();
        if offset {
            apply_effect(&mut s, group, None, "path.offsetPath", json!({"offset": 6}));
        }
        select(&mut s, &[id]);
        run(&mut s, "object.expand", json!({}));
        let mut paths = vec![];
        node(&s, group).walk(&mut |n: &Node| paths.extend(n.path_data().cloned()));
        paths
    };
    let plain = paths(false);
    assert!(plain.iter().any(|path| path.subpaths.len() == 2), "a tile holds both copies: {plain:?}");
    assert_eq!(paths(true), plain);
}

#[test]
fn expansion_separates_only_the_copies_that_later_effects_leave_apart() {
    let cases = [
        ("inset", "path.offsetPath", json!({"offset": -6}), false, None),
        ("copied inset", "path.offsetPath", json!({"offset": -6}), true, Some(2)),
        ("rounded copies", "stylize.roundCorners", json!({"radius": 6}), false, Some(2)),
    ];
    for (what, effect, params, again, children) in cases {
        let mut s = session();
        let id = red_object(&mut s, "path");
        copy(&mut s, id, 35, 0);
        apply_effect(&mut s, id, None, effect, params);
        if again {
            copy(&mut s, id, 35, 0);
        }
        for command in EXPAND {
            select(&mut s, &[id]);
            run(&mut s, command, json!({}));
            let art = node(&s, id);
            let count = art.children().map(Vec::len);
            let paths = art
                .children()
                .map_or_else(|| matches!(art.kind, NodeKind::Path { .. }), |c| c.iter().all(|p| matches!(p.kind, NodeKind::Path { .. })));
            undo(&mut s);
            assert_eq!((count, paths), (children, true), "{what}: {command}");
        }
    }
}

/// A red object that is the same mirrored left to right, at (40, 40) and 40 pt wide and high.
fn symmetric_object(s: &mut Session, what: &str) -> NodeId {
    match what {
        "compound path" | "even-odd compound path" => {
            let outer = red_object(s, "path");
            let inner = square(s, 50, 20, Color::rgb(1.0, 0.0, 0.0));
            select(s, &[outer, inner]);
            let id = made(s, "object.compoundPath.make", json!({}));
            if what == "even-odd compound path" {
                s.edit("Fill Rule", |d, _| {
                    let NodeKind::Compound { rule, .. } = &mut d.node_mut(id).unwrap().kind else { panic!("a compound path") };
                    *rule = FillRule::EvenOdd;
                    Ok(())
                })
                .unwrap();
            }
            id
        }
        "inside stroke" | "outside stroke" => {
            let id = painted_square(s, true);
            run(s, "stroke.set", json!({"ids": [id.0], "align": what.trim_end_matches(" stroke")}));
            id
        }
        _ => red_object(s, "path"),
    }
}

/// Each copy overlaps the one before it. Mirrored or not, the copies look as objects of their own do in the same
/// places, and so does the art that both commands make of them.
#[test]
fn overlapping_copies_look_like_objects_in_their_places() {
    for what in ["fill", "fill with a later Offset Path", "compound path", "even-odd compound path", "inside stroke", "outside stroke"] {
        let object = |s: &mut Session, place: Value| {
            let id = symmetric_object(s, what);
            apply_effect(s, id, None, "distort.transform", place);
            if what == "fill with a later Offset Path" {
                apply_effect(s, id, None, "path.offsetPath", json!({"offset": 4}));
            }
            id
        };
        let mut s = session();
        for down in [0, 30, 60] {
            object(&mut s, json!({"moveV": down}));
        }
        let objects = render(&s);
        assert!(red_pixels(&objects) > 1000, "{what}: the objects show");
        for mirror in [false, true] {
            let case = format!("{what}, mirrored {mirror}");
            let mut s = session();
            let id = object(&mut s, json!({"moveV": 30, "reflectX": mirror, "copies": 2}));
            let before = render(&s);
            let off = differing(&objects, &before);
            assert!(off < 20, "{case}: {off} pixels off the objects");
            assert_expands_like_canvas(&mut s, id, &before, &case);
        }
    }
}

/// An Outline Stroke effect on a dashed stroke draws the dashes along each copy of the object before the Offset Path
/// effect of the group around it. The dash of the mirrored copy is where it is on an object of its own.
#[test]
fn a_mirrored_copy_keeps_its_dashes_where_the_stroke_is_outlined_before_the_group_offsets_it() {
    let shown = |places: &[Value]| {
        let mut s = session();
        let ids: Vec<NodeId> = places
            .iter()
            .map(|place| {
                let id = painted_square(&mut s, true);
                // One dash of 25 by 4 pixels, along the first side.
                run(&mut s, "stroke.set", json!({"ids": [id.0], "dash": [25, 200]}));
                let item = painted_item(&s, id, true);
                apply_effect(&mut s, id, Some(item), "path.outlineStroke", json!({}));
                apply_effect(&mut s, id, None, "distort.transform", place.clone());
                id
            })
            .collect();
        select(&mut s, &ids);
        let group = made(&mut s, "object.group", json!({}));
        apply_effect(&mut s, group, None, "path.offsetPath", json!({"offset": 3}));
        render(&s)
    };
    let one = red_pixels(&shown(&[json!({"moveV": 0})]));
    let objects = shown(&[json!({"moveV": 0}), json!({"moveV": 60, "reflectX": true})]);
    assert_eq!(one, 100, "the red pixels of the dash");
    assert_eq!(red_pixels(&objects), 200, "the red pixels with the dash of the mirrored object");
    let off = differing(&objects, &shown(&[json!({"moveV": 60, "reflectX": true, "copies": 1})]));
    assert!(off < 20, "{off} pixels off the objects");
}

/// A fill, a group, a clipping path and a compound shape take the copies on a path as one area. Mirrored copies
/// fill that area without a hole.
#[test]
fn mirrored_copies_leave_no_hole_in_what_takes_them_as_one_area() {
    for (what, commands) in [("fill", &EXPAND[..1]), ("group", &EXPAND[..]), ("clipping path", &[]), ("clip group", &[]), ("compound shape", &[])] {
        let mut s = session();
        let red = Color::rgb(1.0, 0.0, 0.0);
        let art = match what {
            // It lies under every copy of its clipping path.
            "clipping path" => Some(square(&mut s, 0, 180, red)),
            // Its middle is that of its clipping path, so that its copies lie around the copies of the path.
            "clip group" => Some(square(&mut s, 0, 120, red)),
            _ => None,
        };
        let id = red_object(&mut s, "path");
        let target = match what {
            "group" => made(&mut s, "object.group", json!({})),
            "clipping path" | "clip group" => {
                select(&mut s, &[art.unwrap(), id]);
                let group = made(&mut s, "object.clippingMask.make", json!({}));
                if what == "clip group" { group } else { id }
            }
            "compound shape" => {
                let inner = square(&mut s, 50, 20, red);
                select(&mut s, &[id, inner]);
                made(&mut s, "object.compoundShape.make", json!({}));
                id
            }
            _ => id,
        };
        let item = (what == "fill").then(|| painted_item(&s, id, false));
        apply_effect(&mut s, target, item, "distort.transform", json!({"moveV": 30, "reflectX": true, "copies": 2}));
        // The pixels that are not red in the three squares, and the red ones around them.
        let off = |s: &Session| {
            let shown = render(s);
            let inside = |x: u32, y: u32| (40..80).contains(&x) && (40..140).contains(&y);
            (0..200).flat_map(|y| (0..200).map(move |x| (x, y))).filter(|&(x, y)| is_red(&shown.pixel(x, y)) != inside(x, y)).count()
        };
        assert_eq!(off(&s), 0, "{what}: pixels off the three squares");
        for command in commands {
            select(&mut s, &[target]);
            run(&mut s, command, json!({}));
            assert_eq!(off(&s), 0, "{what}: pixels off the three squares after {command}");
            undo(&mut s);
        }
    }
}
