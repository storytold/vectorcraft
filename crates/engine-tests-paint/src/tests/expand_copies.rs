//! Expand of objects that a Transform effect copies: each copy keeps the shadow that it casts on the copies
//! under it, and a brush that varies at random keeps the art that it draws along the path and its copies.

use serde_json::json;
use vectorcraft_doc::{AppearanceItem, NodeKind};
use vectorcraft_render::Rendered;

use super::expand_knockout::{cast_shadow, made, node, render, run, select, session, square};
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
    match kind {
        "compound path" => {
            let hole = square(s, 50, 10, Color::rgb(1.0, 0.0, 0.0));
            select(s, &[id, hole]);
            made(s, "object.compoundPath.make", json!({}))
        }
        "image" => made(s, "object.rasterize", json!({"ppi": 72})),
        "symbol instance" => made(s, "symbol.new", json!({"name": "Red"})),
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

/// The pixels in the full red of a [`red_object`], where no shadow falls on it.
fn red_pixels(r: &Rendered) -> usize {
    count(r, |p| p[0] > 240 && p[1] < 16 && p[2] < 16)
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

/// With the white background of the Document Raster Effects Settings the shadows stay in one image below all
/// copies, as an opaque image below each copy would hide the copies under it.
#[test]
fn shadows_of_copies_on_a_white_background_stay_in_one_image_below_them() {
    let mut s = session();
    let id = red_object(&mut s, "path");
    copy(&mut s, id, 20, 5);
    let without_shadow = red_pixels(&render(&s));
    undo(&mut s);
    run(&mut s, "document.rasterEffectsSettings", json!({"background": "white"}));
    cast_shadow(&mut s, id);
    copy(&mut s, id, 20, 5);
    run(&mut s, "effect.expandAppearance", json!({"ids": [id.0]}));
    let art = node(&s, id);
    let images: Vec<bool> = art.children().unwrap().iter().map(|c| matches!(c.kind, NodeKind::Image(_))).collect();
    assert_eq!(images, [true, false, false], "the image lies below both squares");
    assert_eq!(red_pixels(&render(&s)), without_shadow, "both squares show whole");
}

/// The Leaves brush takes its random values along the path and the copy that a Transform effect makes of it in
/// turn, so the leaves of the copy are not those of the path. Expand draws the same leaves, also with a shadow
/// before or after the Transform effect, or between two of them.
#[test]
fn a_random_brush_keeps_its_art_along_the_copies_of_a_path() {
    for shadow in ["no", "earlier", "later", "middle"] {
        let mut s = session();
        let id = made(&mut s, "path.create", json!({"d": "M30 50 C60 20 120 120 170 80"}));
        run(&mut s, "paint.setFill", json!({"none": true}));
        run(&mut s, "paint.setStroke", json!({"color": "#ff0000"}));
        run(&mut s, "stroke.set", json!({"weight": 2}));
        run(&mut s, "brush.apply", json!({"name": "Leaves"}));
        if shadow == "middle" {
            copy(&mut s, id, 0, 30);
        }
        if matches!(shadow, "earlier" | "middle") {
            cast_shadow(&mut s, id);
        }
        copy(&mut s, id, 0, 60);
        if shadow == "later" {
            cast_shadow(&mut s, id);
        }
        let before = render(&s);
        let leaves = count(&before, |p| p[1] > p[0]);
        assert!(leaves > 1000, "{shadow} shadow: the green leaves draw: {leaves} pixels");
        if shadow == "no" {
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
            assert_eq!(brushed, 0, "{shadow} shadow: {command} makes art of the brush");
            let off = far_apart(&before, &render(&s));
            assert!(off < 20, "{shadow} shadow: {command}: {off} pixels off the canvas");
            undo(&mut s);
        }
    }
}
