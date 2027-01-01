//! Expand of objects that a Transform effect copies: the copies keep their shadows, brushes and reshaped outlines.

use serde_json::{Value, json};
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

/// With the white background of the Document Raster Effects Settings the shadows of the object, or of its fill,
/// stay in one image below all copies, as an opaque image below each copy would hide the copies under it.
#[test]
fn shadows_of_copies_on_a_white_background_stay_in_one_image_below_them() {
    for on_fill in [false, true] {
        let mut s = session();
        let id = red_object(&mut s, "path");
        copy(&mut s, id, 20, 5);
        let without_shadow = red_pixels(&render(&s));
        undo(&mut s);
        run(&mut s, "document.rasterEffectsSettings", json!({"background": "white"}));
        let item = on_fill.then(|| painted_item(&s, id, false));
        apply_effect(&mut s, id, item, "stylize.dropShadow", hard_shadow());
        copy(&mut s, id, 20, 5);
        run(&mut s, "effect.expandAppearance", json!({"ids": [id.0]}));
        let art = node(&s, id);
        let images: Vec<bool> = art.children().unwrap().iter().map(|c| matches!(c.kind, NodeKind::Image(_))).collect();
        assert_eq!(images, [true, false, false], "on the fill {on_fill}: the image lies below both squares");
        assert_eq!(red_pixels(&render(&s)), without_shadow, "on the fill {on_fill}: both squares show whole");
    }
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

fn apply_effect(s: &mut Session, id: NodeId, item: Option<usize>, effect: &str, params: Value) {
    run(s, "effect.apply", json!({"ids": [id.0], "item": item, "effect": effect, "params": params}));
}

/// The params of a hard black Drop Shadow, 20 pt to the right and down.
fn hard_shadow() -> Value {
    json!({"x": 20, "y": 20, "blur": 0, "opacity": 100, "mode": "normal"})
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
        run(s, command, json!({}));
        assert!(node(s, id).appearance.effects.is_empty(), "{what}: {command} leaves live object effects");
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
                "shadow" => {
                    cast_shadow(&mut s, id);
                    continue;
                }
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

#[test]
fn a_member_expanded_alone_keeps_its_copies_together_for_group_effects() {
    let cases = [
        ("path.offsetPath", json!({"offset": -6}), false),
        ("distort.roughen", json!({"size": 12, "detail": 15}), false),
        ("distort.twist", json!({"angle": 90}), true),
    ];
    for (effect, params, own_fill) in cases {
        let mut s = session();
        let id = red_object(&mut s, "path");
        let group = made(&mut s, "object.group", json!({}));
        copy(&mut s, id, 35, 0);
        let item = own_fill.then(|| {
            run(&mut s, "appearance.addFill", json!({"ids": [group.0]}));
            let item = node(&s, group).appearance.items.iter().position(AppearanceItem::is_fill).unwrap();
            run(&mut s, "paint.setFill", json!({"ids": [group.0], "item": item, "color": "#0000ff"}));
            item
        });
        apply_effect(&mut s, group, item, effect, params);
        let before = render(&s);
        run(&mut s, "effect.expandAppearance", json!({"ids": [id.0]}));
        assert!(node(&s, id).appearance.effects.is_empty(), "{effect}: the member's Transform is baked");
        let off = far_apart(&before, &render(&s));
        assert!(off < 20, "{effect}: {off} pixels off the canvas");
    }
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
