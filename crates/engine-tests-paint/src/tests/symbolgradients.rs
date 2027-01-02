//! Symbols of art whose effects fit its gradients to other shapes than its own: the instances show them as the art did.

use serde_json::{Value, json};
use vectorcraft_render::Rendered;

use super::clip::{id_of, render, select, session};
use crate::*;

pub(super) fn run(s: &mut Session, cmd: &str, p: Value) -> Value {
    s.execute(cmd, &p).unwrap_or_else(|e| panic!("{cmd}: {e}"))
}

/// A gradient from red on the left to blue on the right.
fn ramp() -> Value {
    json!({"kind": "linear", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]})
}

/// A rectangle 30 points high, filled with [`ramp`].
fn rectangle(s: &mut Session, x: i32, width: i32) -> NodeId {
    let id = id_of(&run(s, "shape.rectangle", json!({"x": x, "y": 30, "width": width, "height": 30})));
    run(s, "paint.setStroke", json!({"ids": [id.0], "none": true}));
    run(s, "paint.setFill", json!({"ids": [id.0], "gradient": ramp()}));
    id
}

fn apply(s: &mut Session, effect: &str, params: Value) {
    run(s, "effect.apply", json!({"effect": effect, "params": params}));
}

/// Art of each kind, selected in a 100 × 100 document of its own.
fn reshaped() -> Vec<(&'static str, Session)> {
    let mut art = vec![];
    for (name, effect, params) in [
        ("Offset Path", "path.offsetPath", json!({"offset": 12})),
        ("Pucker & Bloat", "distort.puckerBloat", json!({"amount": 40})),
        ("Zig Zag", "distort.zigZag", json!({"size": 20})),
        ("Convert to Shape", "convertToShape.ellipse", json!({"extraW": 24, "extraH": 24})),
    ] {
        let mut s = session();
        rectangle(&mut s, 20, 40);
        apply(&mut s, effect, params);
        art.push((name, s));
    }

    let mut s = session();
    rectangle(&mut s, 20, 40);
    run(&mut s, "paint.setFill", json!({"none": true}));
    run(&mut s, "stroke.set", json!({"weight": 8}));
    run(&mut s, "paint.setStroke", json!({"gradient": ramp()}));
    apply(&mut s, "path.offsetPath", json!({"offset": 10}));
    art.push(("a stroke", s));

    let mut s = session();
    let ids = [rectangle(&mut s, 20, 40).0, rectangle(&mut s, 50, 30).0];
    run(&mut s, "object.group", json!({"ids": ids}));
    apply(&mut s, "path.offsetPath", json!({"offset": 12}));
    art.push(("a group", s));

    let mut s = session();
    let ids = [rectangle(&mut s, 20, 40).0, rectangle(&mut s, 50, 30).0];
    run(&mut s, "object.compoundShape.make", json!({"ids": ids, "mode": "subtract"}));
    run(&mut s, "paint.setFill", json!({"gradient": ramp()}));
    art.push(("a compound shape", s));
    art
}

/// The two pictures are alike but for the rounding of a color.
pub(super) fn assert_alike(shown: &Rendered, art: &Rendered, name: &str) {
    assert_eq!(shown.pixels.len(), art.pixels.len(), "{name}");
    let most = shown.pixels.iter().zip(&art.pixels).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or_default();
    assert!(most <= 2, "{name}: a channel of a pixel differs by {most}");
}

/// Making a symbol of art leaves the picture as it was, and so does breaking the link to it.
#[test]
fn a_symbol_keeps_gradients_where_the_effects_of_its_art_draw_them() {
    for (name, mut s) in reshaped() {
        let art = render(&s);
        run(&mut s, "symbol.new", json!({"name": "Art"}));
        assert_alike(&render(&s), &art, name);
        run(&mut s, "symbol.breakLink", json!({}));
        assert_alike(&render(&s), &art, &format!("{name}, link broken"));
    }
}

/// Duplicate Linked and Redefine Symbol store the selected art as New Symbol does.
#[test]
fn the_other_commands_that_store_art_in_a_symbol_keep_its_gradients() {
    for (name, mut s) in reshaped() {
        let art = render(&s);
        run(&mut s, "symbol.duplicateLinked", json!({"dx": 200}));
        assert_alike(&render(&s), &art, name);
    }
    for (name, mut s) in reshaped() {
        let (art, selected) = (render(&s), s.doc().unwrap().selection.objects.clone());
        run(&mut s, "shape.rectangle", json!({"x": 200, "y": 200, "width": 20, "height": 20}));
        run(&mut s, "symbol.new", json!({"name": "Art"}));
        select(&mut s, &selected);
        run(&mut s, "symbol.update", json!({"name": "Art"}));
        assert_alike(&render(&s), &art, &format!("{name}, redefined"));
    }
}

/// A gradient that the art gets while its symbol is edited shows as on art that is in no symbol.
#[test]
fn a_gradient_set_in_symbol_editing_shows_where_the_effects_draw_it() {
    let mut plain = session();
    rectangle(&mut plain, 20, 40);
    apply(&mut plain, "path.offsetPath", json!({"offset": 12}));

    let mut s = session();
    rectangle(&mut s, 20, 40);
    run(&mut s, "paint.setFill", json!({"color": "#000000"}));
    apply(&mut s, "path.offsetPath", json!({"offset": 12}));
    run(&mut s, "symbol.new", json!({"name": "Art"}));
    run(&mut s, "symbol.edit", json!({}));
    run(&mut s, "select.all", json!({}));
    run(&mut s, "paint.setFill", json!({"gradient": ramp()}));
    run(&mut s, "symbol.exitEditing", json!({}));
    assert_alike(&render(&s), &render(&plain), "after editing");
}
