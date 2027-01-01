//! Expand and Release of a Repeat or an envelope with effects, transparency and attributes of its
//! own, and of a blend with a 3D effect: the art they make keeps them, so Expand leaves the drawing
//! as it was.

use serde_json::{Value, json};
use vectorcraft_doc::{Knockout, Node, NodeKind};
use vectorcraft_render::Rendered;

use super::clip::{id_of, render, select};
use crate::*;

const REPEATS: [&str; 5] = ["radial", "grid", "mirror", "clipped Repeater", "whole Repeater"];

/// A live object of `kind` made of a 12×8 rectangle (and a 50×40 boundary for a Repeater),
/// selected.
fn live(kind: &str) -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let art = rect(&mut s, 40, 20, 12, 8);
    select(&mut s, &[art]);
    let (command, params) = match kind {
        "radial" => ("object.repeat.radial", json!({"instances": 4, "radius": 14})),
        "grid" => ("object.repeat.grid", json!({"hSpacing": 3, "vSpacing": 3, "rows": 2, "cols": 2})),
        "mirror" => ("object.repeat.mirror", json!({})),
        "envelope" => ("object.envelope.makeWithWarp", json!({"style": "bulge", "bend": 40})),
        _ => {
            let boundary = rect(&mut s, 20, 10, 50, 40);
            select(&mut s, &[art, boundary]);
            ("object.repeater.make", json!({"clipped": kind == "clipped Repeater"}))
        }
    };
    let id = id_of(&s.execute(command, &params).unwrap());
    select(&mut s, &[id]);
    if kind == "envelope" {
        s.execute("object.envelope.options", &json!({"distortAppearance": false})).unwrap();
    }
    (s, id)
}

fn rect(s: &mut Session, x: i32, y: i32, w: i32, h: i32) -> NodeId {
    id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap())
}

fn node(s: &Session, id: NodeId) -> &Node {
    s.doc().unwrap().doc.node(id).unwrap()
}

fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// The largest difference between two drawings in one channel of one pixel.
fn apart(a: &Rendered, b: &Rendered) -> u8 {
    assert_eq!(a.pixels.len(), b.pixels.len());
    a.pixels.iter().zip(&b.pixels).map(|(a, b)| a.abs_diff(*b)).max().unwrap()
}

/// A Transform effect that turns, moves and copies; one that moves and turns at random; a
/// distortion; and two raster effects.
fn effects() -> [Value; 5] {
    [
        json!({"effect": "distort.transform", "item": null, "params": {"moveH": 15, "moveV": 20, "rotate": 20, "copies": 1}}),
        json!({"effect": "distort.transform", "item": null, "params": {"moveH": 15, "rotate": 40, "random": true}}),
        json!({"effect": "distort.puckerBloat", "item": null, "params": {"amount": 40}}),
        json!({"effect": "stylize.dropShadow", "item": null, "params": {"x": 6, "y": 6, "blur": 2}}),
        json!({"effect": "stylize.feather", "item": null, "params": {"radius": 4}}),
    ]
}

/// `command` expands a live object of `kind` with each of [`effects`] in one undo step, with a
/// drawing that differs by at most `most`.
fn check_expand_keeps_effects(kind: &str, command: &str, params: &Value, most: u8) {
    for effect in effects() {
        let (mut s, id) = live(kind);
        let plain = render(&s);
        s.execute("effect.apply", &effect).unwrap();
        let before = render(&s);
        assert!(apart(&plain, &before) > 100, "{kind}: {effect} draws");
        let (doc, steps) = (s.doc().unwrap().doc.clone(), undo_steps(&s));
        s.execute(command, params).unwrap();
        let made = s.doc().unwrap().doc.node(id);
        assert!(!made.is_some_and(|n| matches!(n.kind, NodeKind::Repeat(_) | NodeKind::Envelope { .. })), "{kind}: {command} leaves it live");
        let off = apart(&before, &render(&s));
        assert!(off <= most, "{kind}: {command} changes {effect} by {off}");
        assert_eq!(undo_steps(&s), steps + 1, "{kind}: {command} is one step");
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(s.doc().unwrap().doc.layers == doc.layers, "{kind}: Undo brings back the live object");
    }
}

#[test]
fn repeat_expand_keeps_the_repeats_own_effects() {
    for kind in REPEATS {
        check_expand_keeps_effects(kind, "object.repeat.expand", &json!({}), 1);
    }
}

/// Object › Expand also bakes the effects: the raster ones into an image at the document's
/// resolution, which draws a little off the live effect.
#[test]
fn object_expand_bakes_the_repeats_own_effects() {
    for kind in REPEATS {
        check_expand_keeps_effects(kind, "object.expand", &json!({"fill": false, "stroke": false}), 80);
    }
}

#[test]
fn envelope_expand_keeps_the_envelopes_own_effects() {
    check_expand_keeps_effects("envelope", "object.envelope.expand", &json!({}), 1);
}

/// Each 3D effect draws a gradient mesh as the solids of its pieces, and Expand Gradient Mesh, which
/// leaves the effect on a group of them, leaves the drawing as it was.
#[test]
fn expand_keeps_the_solids_of_a_gradient_mesh() {
    for effect in ["threeD.extrude", "threeD.classicExtrude", "threeD.inflate", "threeD.rotate", "threeD.classicRotate", "threeD.revolve"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let id = rect(&mut s, 30, 30, 30, 20);
        s.execute("paint.setFill", &json!({"ids": [id.0], "color": "#2060c0"})).unwrap();
        select(&mut s, &[id]);
        s.execute("object.mesh.create", &json!({"rows": 1, "cols": 2})).unwrap();
        let flat = render(&s);
        s.execute("effect.apply", &json!({"effect": effect, "item": null})).unwrap_or_else(|e| panic!("{effect}: {e}"));
        let before = render(&s);
        assert!(apart(&flat, &before) > 20, "{effect} draws solids");
        s.execute("object.mesh.expand", &json!({})).unwrap();
        let group = node(&s, id);
        assert!(matches!(group.kind, NodeKind::Group { .. }), "{effect}: {:?}", group.kind);
        assert!(group.appearance.effects.iter().any(|e| e.id == effect), "the group keeps {effect}");
        let off = apart(&before, &render(&s));
        assert!(off <= 1, "expanding the mesh changes {effect} by {off}");
    }
}

/// Each 3D effect draws the solid of the art that a Repeat or an envelope shows, and Expand, which
/// leaves the effect on a group of that art, leaves the drawing as it was.
#[test]
fn expand_keeps_the_solid_of_a_repeat_or_an_envelope() {
    for kind in REPEATS.into_iter().chain(["envelope"]) {
        let command = if kind == "envelope" { "object.envelope.expand" } else { "object.repeat.expand" };
        for effect in ["threeD.extrude", "threeD.classicExtrude", "threeD.inflate", "threeD.rotate", "threeD.classicRotate", "threeD.revolve"] {
            let (mut s, id) = live(kind);
            let flat = render(&s);
            s.execute("effect.apply", &json!({"effect": effect, "item": null})).unwrap_or_else(|e| panic!("{effect} on the {kind}: {e}"));
            let before = render(&s);
            assert!(apart(&flat, &before) > 20, "{kind}: {effect} draws its solid");
            s.execute(command, &json!({})).unwrap();
            let group = node(&s, id);
            assert!(matches!(group.kind, NodeKind::Group { .. }), "{kind}: {command} makes a group");
            assert!(group.appearance.effects.iter().any(|e| e.id == effect), "{kind}: the group keeps {effect}");
            let off = apart(&before, &render(&s));
            assert!(off <= 1, "{kind}: {command} changes {effect} by {off}");
        }
    }
}

/// The live objects of [`overlapping`], each with the commands that expand and release it.
const OVERLAPPING: [(&str, &str, &str); 3] = [
    ("blend", "object.blend.expand", "object.blend.release"),
    ("envelope", "object.envelope.expand", "object.envelope.release"),
    ("repeat", "object.repeat.expand", "object.repeat.release"),
];

/// A blend, an envelope or a repeat ([`REPEATS`], or a grid for `repeat`) of two squares at 50%
/// opacity that overlap by 16×16, selected.
fn overlapping(kind: &str) -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let squares = [rect(&mut s, 20, 28, 24, 24), rect(&mut s, 28, 36, 24, 24)];
    select(&mut s, &squares);
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    let (command, params) = match kind {
        "blend" => ("object.blend.make", json!({"steps": 1})),
        "envelope" => ("object.envelope.makeWithWarp", json!({"style": "arc", "bend": 20})),
        "radial" => ("object.repeat.radial", json!({"instances": 2, "radius": 14})),
        "mirror" => ("object.repeat.mirror", json!({})),
        "clipped Repeater" | "whole Repeater" => {
            let boundary = rect(&mut s, 10, 10, 80, 80);
            select(&mut s, &[squares[0], squares[1], boundary]);
            ("object.repeater.make", json!({"clipped": kind == "clipped Repeater"}))
        }
        _ => ("object.repeat.grid", json!({"rows": 1, "cols": 2, "hSpacing": 4})),
    };
    let id = id_of(&s.execute(command, &params).unwrap());
    select(&mut s, &[id]);
    (s, id)
}

/// The translucent solids of a live object show through each other whatever its Knockout Group, and
/// so do those of the group that Expand makes. `inherited` is a neutral setting in a group whose own
/// is On.
#[test]
fn expand_keeps_the_translucent_solids_of_a_live_object_showing_through_each_other() {
    for (kind, expand, _) in OVERLAPPING {
        for setting in ["on", "neutral", "off", "inherited"] {
            for (command, params, most) in [(expand, json!({}), 2), ("object.expand", json!({"fill": false, "stroke": false}), 10)] {
                let (mut s, id) = overlapping(kind);
                s.execute("effect.apply", &json!({"effect": "threeD.extrude", "item": null})).unwrap();
                s.execute("transparency.set", &json!({"knockout": if setting == "inherited" { "neutral" } else { setting }})).unwrap();
                if setting == "inherited" {
                    s.execute("object.group", &json!({})).unwrap();
                    s.execute("transparency.set", &json!({"knockout": "on"})).unwrap();
                    select(&mut s, &[id]);
                }
                let (doc, before, steps) = (s.doc().unwrap().doc.clone(), render(&s), undo_steps(&s));
                s.execute(command, &params).unwrap();
                let off = apart(&before, &render(&s));
                assert!(off <= most, "{kind}, knockout {setting}: {command} changes the drawing by {off}");
                assert_eq!(undo_steps(&s), steps + 1, "{kind}, knockout {setting}: {command} is one step");
                if command == expand {
                    let group = node(&s, id);
                    assert!(matches!(group.kind, NodeKind::Group { .. }), "{kind}: {command} makes a group");
                    assert_eq!(group.knockout, Knockout::Off, "{kind}, knockout {setting}");
                    // The solids do overlap: a group that knocks them out draws something else.
                    s.execute("transparency.set", &json!({"ids": [id.0], "knockout": "on"})).unwrap();
                    assert!(apart(&before, &render(&s)) > 30, "{kind}: the solids overlap");
                    s.execute("edit.undo", &json!({})).unwrap();
                }
                s.execute("edit.undo", &json!({})).unwrap();
                assert!(s.doc().unwrap().doc.layers == doc.layers, "{kind}, knockout {setting}: Undo brings back the live object");
            }
        }
    }
}

/// Expand leaves the drawing of overlapping translucent art as it was, whatever the Knockout Group
/// of the live object. The steps of a blend knock each other out as the setting says, and so do
/// those of the group it becomes. The art of an envelope or a repeat never does, so its group has
/// the setting Off where On, or neutral in a knockout group (`inherited`), would make it.
#[test]
fn expand_keeps_the_drawing_of_a_live_object_with_a_knockout_group() {
    for kind in ["blend", "envelope"].into_iter().chain(REPEATS) {
        let expand = match kind {
            "blend" => "object.blend.expand",
            "envelope" => "object.envelope.expand",
            _ => "object.repeat.expand",
        };
        for (setting, on) in [("on", true), ("neutral", false), ("off", false), ("inherited", true)] {
            let (mut s, id) = overlapping(kind);
            let own = if setting == "inherited" { "neutral" } else { setting };
            s.execute("transparency.set", &json!({"knockout": own})).unwrap();
            if setting == "inherited" {
                s.execute("object.group", &json!({})).unwrap();
                s.execute("transparency.set", &json!({"knockout": "on"})).unwrap();
                select(&mut s, &[id]);
            }
            let (doc, before) = (s.doc().unwrap().doc.clone(), render(&s));
            let knocks_out = on && kind == "blend";
            for (command, params, most) in [(expand, json!({}), 2), ("object.expand", json!({"fill": false, "stroke": false}), 10)] {
                select(&mut s, &[id]);
                s.execute(command, &params).unwrap();
                let off = apart(&before, &render(&s));
                assert!(off <= most, "{kind}, knockout {setting}: {command} changes the drawing by {off}");
                if command == expand {
                    let group = node(&s, id);
                    assert!(matches!(group.kind, NodeKind::Group { .. }), "{kind}: {command} makes a group");
                    let want = if on && !knocks_out { Knockout::Off } else { doc.node(id).unwrap().knockout };
                    assert_eq!(group.knockout, want, "{kind}, knockout {setting}");
                    // The art does overlap: with the other setting the group draws something else.
                    let other = if knocks_out { "off" } else { "on" };
                    s.execute("transparency.set", &json!({"ids": [id.0], "knockout": other})).unwrap();
                    assert!(apart(&before, &render(&s)) > 30, "{kind}, knockout {setting}: the art overlaps");
                    s.execute("edit.undo", &json!({})).unwrap();
                }
                s.execute("edit.undo", &json!({})).unwrap();
                assert!(s.doc().unwrap().doc.layers == doc.layers, "{kind}, knockout {setting}: Undo brings back the live object");
            }
        }
    }
}

/// A live object in a live object: Object › Expand leaves the drawing as it was with Knockout Group
/// On for the inner one, or neutral in a knockout group that the outer one repeats or bends.
#[test]
fn object_expand_keeps_the_drawing_of_a_nested_live_object_with_a_knockout_group() {
    for outer in ["envelope", "repeat"] {
        for inner in ["envelope", "repeat"] {
            for grouped in [false, true] {
                let nested = |knockout: &str| {
                    let (mut s, id) = overlapping(inner);
                    let mut member = id;
                    if grouped {
                        member = id_of(&s.execute("object.group", &json!({})).unwrap());
                    }
                    s.execute("transparency.set", &json!({"knockout": knockout})).unwrap();
                    let (command, params) = match outer {
                        "envelope" => ("object.envelope.makeWithWarp", json!({"ids": [member.0], "style": "arc", "bend": 20})),
                        _ => ("object.repeat.grid", json!({"ids": [member.0], "rows": 1, "cols": 2, "hSpacing": 4})),
                    };
                    let made = id_of(&s.execute(command, &params).unwrap());
                    select(&mut s, &[made]);
                    (s, made)
                };
                let what = format!("{inner} in {outer}, grouped {grouped}");
                let (mut s, made) = nested("on");
                let before = render(&s);
                let off = apart(&before, &render(&nested("off").0));
                assert!(off <= 2, "{what}: the inner object is one element, but the setting changes the drawing by {off}");
                s.execute("object.expand", &json!({"fill": false, "stroke": false})).unwrap();
                let mut live = 0;
                node(&s, made).walk(&mut |n| live += usize::from(vectorcraft_doc::live::is_live(n)));
                assert_eq!(live, 0, "{what}: nothing stays live");
                let off = apart(&before, &render(&s));
                assert!(off <= 10, "{what}: the drawing changes by {off}");
            }
        }
    }
}

/// Release of an envelope or a repeat in a knockout group leaves its art drawing together, on a
/// group whose Knockout Group is Off.
#[test]
fn release_in_a_knockout_group_keeps_the_art_together() {
    for (kind, _, release) in OVERLAPPING.into_iter().filter(|(kind, ..)| *kind != "blend") {
        let (mut s, id) = overlapping(kind);
        s.execute("transparency.set", &json!({"opacity": 80})).unwrap();
        s.execute("object.group", &json!({})).unwrap();
        s.execute("transparency.set", &json!({"knockout": "on"})).unwrap();
        select(&mut s, &[id]);
        let ids = s.execute(release, &json!({})).unwrap()["ids"].clone();
        let group = node(&s, NodeId(ids[0].as_u64().unwrap()));
        assert!(matches!(group.kind, NodeKind::Group { .. }), "{kind}: {release} leaves a group");
        assert_eq!((group.opacity, group.knockout), (0.8, Knockout::Off), "{kind}");
    }
}

/// The Knockout Group that a group taking the place of a flat live object of `kind` whose setting
/// is On has: only the steps of a blend knock each other out.
fn flat_on(kind: &str) -> Knockout {
    if kind == "blend" { Knockout::On } else { Knockout::Off }
}

/// Release leaves an effect on a group around the art, which draws together as in the live object:
/// the solids of a 3D effect show through each other, and so does the art of an envelope or a
/// repeat.
#[test]
fn release_keeps_knockout_only_for_a_blend_without_a_visible_3d_effect() {
    for (kind, _, release) in OVERLAPPING {
        for (effect, want) in [("threeD.extrude", Knockout::Off), ("stylize.dropShadow", flat_on(kind))] {
            let (mut s, id) = overlapping(kind);
            s.execute("effect.apply", &json!({"effect": effect, "item": null})).unwrap();
            s.execute("transparency.set", &json!({"knockout": "on"})).unwrap();
            s.execute(release, &json!({})).unwrap();
            let group = node(&s, id);
            assert!(matches!(group.kind, NodeKind::Group { .. }), "{kind}: {release} leaves a group");
            assert!(group.appearance.effects.iter().any(|e| e.id == effect), "{kind}: the group keeps {effect}");
            assert_eq!(group.knockout, want, "{kind} with {effect}");
        }
    }
}

/// A blend of two squares at 50% opacity that overlap, the second in a group with an image, which
/// Extrude & Bevel builds nothing from, with that effect and Knockout Group On. It is selected.
fn blend_without_solids() -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let squares = [rect(&mut s, 20, 28, 24, 24), rect(&mut s, 28, 36, 24, 24)];
    select(&mut s, &squares);
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    let mut png = std::io::Cursor::new(vec![]);
    image::RgbaImage::from_pixel(4, 4, image::Rgba([0, 255, 0, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let data = vectorcraft_format::base64_encode(png.get_ref());
    s.execute("file.place", &json!({"name": "green.png", "dataBase64": data, "at": [80, 80], "link": false})).unwrap();
    let picture = s.doc().unwrap().selection.objects[0];
    assert!(matches!(node(&s, picture).kind, NodeKind::Image(_)));
    select(&mut s, &[squares[1], picture]);
    let key = id_of(&s.execute("object.group", &json!({})).unwrap());
    select(&mut s, &[squares[0], key]);
    let id = id_of(&s.execute("object.blend.make", &json!({"steps": 1})).unwrap());
    s.edit("Extrude", |d, _| {
        let blend = d.node_mut(id).unwrap();
        blend.knockout = Knockout::On;
        blend.appearance.effects.push(vectorcraft_render::effects::new_effect("threeD.extrude", &json!({})).unwrap());
        Ok(())
    })
    .unwrap();
    select(&mut s, &[id]);
    (s, id)
}

/// A blend whose 3D effect builds nothing draws its flat steps, which knock each other out, and so do
/// the groups that Expand and Release make of it: they keep Knockout Group On.
#[test]
fn a_blend_whose_3d_effect_builds_nothing_keeps_its_knockout_group() {
    for command in ["object.blend.expand", "object.blend.release"] {
        let (mut s, id) = blend_without_solids();
        let (doc, before, steps) = (s.doc().unwrap().doc.clone(), render(&s), undo_steps(&s));
        s.execute(command, &json!({})).unwrap();
        assert_eq!(undo_steps(&s), steps + 1, "{command} is one step");
        let group = node(&s, id);
        assert!(matches!(group.kind, NodeKind::Group { .. }), "{command} makes a group");
        assert_eq!(group.knockout, Knockout::On, "{command}");
        // Release leaves the keys without the step between them.
        if command != "object.blend.release" {
            let off = apart(&before, &render(&s));
            assert!(off <= 2, "{command} changes the drawing by {off}");
            // The steps do overlap: without the knockout the group draws something else.
            s.execute("transparency.set", &json!({"ids": [id.0], "knockout": "off"})).unwrap();
            assert!(apart(&before, &render(&s)) > 30, "{command}: the steps overlap");
            s.execute("edit.undo", &json!({})).unwrap();
        }
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(s.doc().unwrap().doc.layers == doc.layers, "{command}: Undo brings back the blend");
    }
    let (mut s, _) = blend_without_solids();
    let before = render(&s);
    s.execute("object.expand", &json!({"fill": false, "stroke": false})).unwrap();
    let off = apart(&before, &render(&s));
    assert!(off <= 10, "object.expand changes the drawing by {off}");
}

/// A Transform beside the 3D effect that builds nothing reshapes the blend: its steps are then drawn without
/// a knockout, and the groups that Expand and Release make of it have Knockout Group Off.
#[test]
fn a_reshaped_blend_whose_3d_effect_builds_nothing_turns_its_knockout_group_off() {
    for setting in [Knockout::On, Knockout::Off] {
        for command in ["object.blend.expand", "object.blend.release"] {
            let (mut s, id) = blend_without_solids();
            s.edit("Move", |d, _| {
                let blend = d.node_mut(id).unwrap();
                blend.knockout = setting;
                blend.appearance.effects.insert(0, vectorcraft_render::effects::new_effect("distort.transform", &json!({"moveV": 8})).unwrap());
                Ok(())
            })
            .unwrap();
            let before = render(&s);
            s.execute(command, &json!({})).unwrap();
            assert_eq!(node(&s, id).knockout, Knockout::Off, "{command} with {setting:?}");
            // Release leaves the keys without the step between them.
            if command == "object.blend.expand" {
                let off = apart(&before, &render(&s));
                assert!(off <= 2, "{command} with {setting:?} changes the drawing by {off}");
            }
        }
    }
}

/// Geometry effects draw the steps of a blend without a knockout, whatever its Knockout Group. Expand, Release
/// and Object › Expand turn it off on the group they make, which draws as the blend did. `inherited` is a
/// neutral setting in a group whose own is On.
#[test]
fn a_blend_that_geometry_effects_reshape_turns_its_knockout_group_off() {
    for (effect, params) in [
        ("path.offsetPath", json!({"offset": 4})),
        ("distort.transform", json!({"moveV": 8})),
        ("distort.transform", json!({"moveH": 30, "moveV": 6, "copies": 1})),
        ("distort.zigZag", json!({"size": 2, "ridges": 3})),
    ] {
        for setting in ["on", "inherited"] {
            let what = format!("{effect} {params}, knockout {setting}");
            let (mut s, id) = overlapping("blend");
            s.execute("effect.apply", &json!({"effect": effect, "item": null, "params": params})).unwrap();
            if setting == "inherited" {
                s.execute("transparency.set", &json!({"knockout": "neutral"})).unwrap();
                s.execute("object.group", &json!({})).unwrap();
            }
            s.execute("transparency.set", &json!({"knockout": "on"})).unwrap();
            let before = render(&s);
            for (command, params, most) in [
                ("object.blend.expand", json!({}), 2),
                ("object.expand", json!({"fill": false, "stroke": false}), 10),
                ("object.blend.release", json!({}), 0),
            ] {
                select(&mut s, &[id]);
                s.execute(command, &params).unwrap();
                let group = node(&s, id);
                assert!(matches!(group.kind, NodeKind::Group { .. }), "{what}: {command} makes a group");
                assert_eq!(group.knockout, Knockout::Off, "{what}: {command}");
                // Release leaves the keys without the step between them.
                if command != "object.blend.release" {
                    let off = apart(&before, &render(&s));
                    assert!(off <= most, "{what}: {command} changes the drawing by {off}");
                    // The steps do overlap: a group that knocks them out draws something else.
                    s.execute("transparency.set", &json!({"ids": [id.0], "knockout": "on"})).unwrap();
                    assert!(apart(&before, &render(&s)) > 30, "{what}: {command}: the steps overlap");
                    s.execute("edit.undo", &json!({})).unwrap();
                }
                s.execute("edit.undo", &json!({})).unwrap();
            }
        }
    }
}

/// A live object without a 3D effect, or with a hidden one, keeps a neutral or Off Knockout Group
/// through Expand outside a knockout group. On stays On for a blend and becomes Off for an envelope
/// or a repeat.
#[test]
fn expand_turns_knockout_on_off_for_an_envelope_or_a_repeat() {
    for (kind, expand, _) in OVERLAPPING {
        for (setting, want) in [("on", flat_on(kind)), ("neutral", Knockout::Neutral), ("off", Knockout::Off)] {
            for hidden in [false, true] {
                let (mut s, id) = overlapping(kind);
                if hidden {
                    s.execute("effect.apply", &json!({"effect": "threeD.extrude", "item": null})).unwrap();
                    s.edit("Hide", |d, _| {
                        d.node_mut(id).unwrap().appearance.effects[0].visible = false;
                        Ok(())
                    })
                    .unwrap();
                }
                s.execute("transparency.set", &json!({"knockout": setting})).unwrap();
                s.execute(expand, &json!({})).unwrap();
                let group = node(&s, id);
                assert!(matches!(group.kind, NodeKind::Group { .. }), "{kind}: {expand} makes a group");
                assert_eq!(group.knockout, want, "{kind}, hidden 3D effect {hidden}");
            }
        }
    }
}

/// A Repeat in a Repeat: Object › Expand expands both, and the effects of the inner one stay with
/// its copies.
#[test]
fn object_expand_keeps_the_effects_of_a_nested_repeat() {
    let (mut s, inner) = live("mirror");
    let effect = json!({"effect": "distort.transform", "item": null, "params": {"moveV": 12, "copies": 1}});
    s.execute("effect.apply", &effect).unwrap();
    let outer = id_of(&s.execute("object.repeat.grid", &json!({"ids": [inner.0], "rows": 1, "cols": 2, "hSpacing": 4})).unwrap());
    let nested = &node(&s, outer).children().unwrap()[0];
    assert!(outer != inner && matches!(nested.kind, NodeKind::Repeat(_)) && nested.appearance.effects.len() == 1);
    let before = render(&s);
    s.execute("object.expand", &json!({"fill": false, "stroke": false})).unwrap();
    assert!(apart(&before, &render(&s)) <= 1);
}

/// Transparency and object attributes stay on the group, whose members do not knock each other out,
/// and a fill of the live object's own, which does not draw, stays undrawn.
#[test]
fn expand_keeps_transparency_and_attributes_and_draws_no_new_fill() {
    for kind in REPEATS.into_iter().chain(["envelope"]) {
        let command = if kind == "envelope" { "object.envelope.expand" } else { "object.repeat.expand" };
        let (mut s, id) = live(kind);
        s.execute("transparency.set", &json!({"opacity": 50, "blend": "multiply", "isolate": true, "knockout": "on"})).unwrap();
        s.execute("object.textWrap.make", &json!({"offset": 7})).unwrap();
        s.execute("appearance.addFill", &json!({})).unwrap();
        let (live, before) = (node(&s, id).clone(), render(&s));
        assert!(live.extras().wrap.is_some() && !live.appearance.items.is_empty());
        s.execute(command, &json!({})).unwrap();
        let g = node(&s, id);
        assert!(matches!(g.kind, NodeKind::Group { .. }), "{kind}");
        assert_eq!((g.opacity, g.blend, g.isolate, g.knockout), (live.opacity, live.blend, live.isolate, Knockout::Off), "{kind}");
        assert_eq!(g.extras(), live.extras(), "{kind}");
        assert!(apart(&before, &render(&s)) <= 1, "{kind}");
    }
}

/// Release gives the art back in a group that carries the effects and transparency, selected.
#[test]
fn release_keeps_the_effects_on_a_group_around_the_art() {
    for kind in REPEATS.into_iter().chain(["envelope"]) {
        let command = if kind == "envelope" { "object.envelope.release" } else { "object.repeat.release" };
        let (mut s, id) = live(kind);
        s.execute("effect.apply", &effects()[3]).unwrap();
        s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
        let live = node(&s, id).clone();
        let art: Vec<NodeId> = live.children().unwrap().iter().map(|c| c.id).collect();
        let steps = undo_steps(&s);
        let ids = s.execute(command, &json!({})).unwrap()["ids"].clone();
        assert_eq!(ids[0], json!(id.0), "{kind}");
        assert_eq!(json!(s.doc().unwrap().selection.objects.iter().map(|i| i.0).collect::<Vec<_>>()), ids, "{kind}");
        let g = node(&s, id);
        assert!(matches!(g.kind, NodeKind::Group { clip: false, .. }), "{kind}");
        assert_eq!(g.children().unwrap().iter().map(|c| c.id).collect::<Vec<_>>(), art, "{kind}");
        assert_eq!((&g.appearance.effects, g.opacity), (&live.appearance.effects, 0.5), "{kind}");
        assert_eq!(undo_steps(&s), steps + 1, "{kind}");
    }
}

/// Without effects, a Repeat's transparency goes to a single shape, or to a group around several.
#[test]
fn repeat_release_keeps_the_transparency() {
    let (mut s, id) = live("grid");
    let art = node(&s, id).children().unwrap()[0].id;
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    assert_eq!(s.execute("object.repeat.release", &json!({})).unwrap(), json!({"ids": [art.0]}));
    assert_eq!(node(&s, art).opacity, 0.5);

    let (mut s, id) = live("whole Repeater");
    let art: Vec<NodeId> = node(&s, id).children().unwrap().iter().map(|c| c.id).collect();
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    let ids = s.execute("object.repeat.release", &json!({})).unwrap()["ids"].clone();
    assert_eq!(ids.as_array().unwrap().len(), 1);
    let g = node(&s, NodeId(ids[0].as_u64().unwrap()));
    assert_eq!(g.opacity, 0.5);
    assert_eq!(g.children().unwrap().iter().map(|c| c.id).collect::<Vec<_>>(), art);
}

/// A rotated outer Repeat containing a grid must preserve the same placement
/// when Object Expand expands both levels as when Repeat Expand is staged.
#[test]
fn object_expand_places_nested_radial_grid_like_staged_repeat_expand() {
    fn repeats_under(n: &Node, out: &mut Vec<NodeId>) {
        if matches!(n.kind, NodeKind::Repeat(_)) {
            out.push(n.id);
        } else if let Some(children) = n.children() {
            for child in children {
                repeats_under(child, out);
            }
        }
    }
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 340, "height": 290})).unwrap();
    s.execute("text.create", &json!({"x": 25, "y": 65, "text": "Hi", "size": 38})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#d03020"})).unwrap();
    s.execute("object.repeat.grid", &json!({"rows": 2, "cols": 2, "hSpacing": 16, "vSpacing": 12})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let outer = id_of(&s.execute("object.repeat.radial", &json!({"instances": 3, "radius": 35})).unwrap());
    let draw = |s: &Session| vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 340, 290, Affine::IDENTITY, &Default::default());
    let before = draw(&s);
    let steps = undo_steps(&s);
    s.execute("object.expand", &json!({"fill": false, "stroke": false})).unwrap();
    let direct = draw(&s);
    let mut live = vec![];
    repeats_under(node(&s, outer), &mut live);
    assert_eq!(live, [], "Object Expand expands both Repeat levels");
    assert!(apart(&before, &direct) <= 1, "Object Expand preserves the original placement");
    assert_eq!(undo_steps(&s), steps + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(apart(&before, &draw(&s)), 0);

    select(&mut s, &[outer]);
    s.execute("object.repeat.expand", &json!({})).unwrap();
    let mut grids = vec![];
    repeats_under(node(&s, outer), &mut grids);
    assert_eq!(grids.len(), 3);
    select(&mut s, &grids);
    s.execute("object.repeat.expand", &json!({})).unwrap();
    assert_eq!(apart(&before, &draw(&s)), 0, "staged Repeat Expand preserves placement");
    select(&mut s, &[outer]);
    s.execute("object.expand", &json!({"fill": false, "stroke": false})).unwrap();
    let staged = draw(&s);
    assert!(apart(&before, &staged) <= 1, "Object Expand after staged Repeat Expand preserves the original placement");
    assert!(apart(&direct, &staged) <= 1, "Object Expand must match the staged placement");
}
