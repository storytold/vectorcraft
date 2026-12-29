//! Expand Appearance in knockout groups: an object's shadow stays under its members that knock each
//! other out, and an object that expands stays one element of the knockout group around it.

use serde_json::{Value, json};
use vectorcraft_color::BlendMode;
use vectorcraft_doc::{Appearance, AppearanceItem, FillLayer, Knockout, Node, NodeKind};
use vectorcraft_render::Rendered;

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s.edit("Raster Effects", |d, _| {
        d.raster_effects_ppi = 72.0;
        Ok(())
    })
    .unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn made(s: &mut Session, id: &str, p: Value) -> NodeId {
    NodeId(run(s, id, p)["id"].as_u64().unwrap())
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

fn set_knockout(s: &mut Session, id: NodeId) {
    run(s, "transparency.set", json!({"ids": [id.0], "knockout": "on"}));
}

fn render(s: &Session) -> Rendered {
    let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 200, 200, craft_geom::Affine::IDENTITY, &opts)
}

/// Pixels whose color differs by more than 16 in a channel.
fn differing(a: &Rendered, b: &Rendered) -> usize {
    let (a, b) = (a.pixels.as_chunks::<4>().0, b.pixels.as_chunks::<4>().0);
    a.iter().zip(b).filter(|(p, q)| p.iter().zip(q.iter()).any(|(x, y)| x.abs_diff(*y) > 16)).count()
}

/// A square of side `side` at (`at`, `at`) with a solid fill.
fn square(s: &mut Session, at: u32, side: u32, color: Color) -> NodeId {
    let id = made(s, "shape.rectangle", json!({"x": at, "y": at, "width": side, "height": side}));
    s.edit("Appearance", |d, _| {
        d.node_mut(id).unwrap().appearance = Appearance::basic(Paint::solid(color), Paint::None, 0.0).into();
        Ok(())
    })
    .unwrap();
    id
}

fn group(s: &mut Session, ids: &[NodeId]) -> NodeId {
    run(s, "select.set", json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()}));
    made(s, "object.group", json!({}))
}

/// A group of a red square from 10 to 110 and a blue one from 60 to 160, both at 50% opacity.
fn translucent_pair(s: &mut Session) -> (NodeId, [NodeId; 2]) {
    let pair = [square(s, 10, 100, Color::rgb(1.0, 0.0, 0.0)), square(s, 60, 100, Color::rgb(0.0, 0.0, 1.0))];
    run(s, "transparency.set", json!({"ids": pair.map(|id| id.0), "opacity": 50}));
    (group(s, &pair), pair)
}

/// Give `id` a hard black Drop Shadow, 20 pt to the right and down.
fn cast_shadow(s: &mut Session, id: NodeId) {
    let params = json!({"x": 20, "y": 20, "blur": 0, "opacity": 100, "mode": "normal"});
    run(s, "effect.apply", json!({"ids": [id.0], "item": null, "effect": "stylize.dropShadow", "params": params}));
}

/// The red square alone shows at (20, 20), and over its shadow at (50, 50).
fn shadow_shows_through(r: &Rendered) -> bool {
    r.pixel(50, 50)[1] < r.pixel(20, 20)[1]
}

#[test]
fn an_expanded_knockout_groups_shadow_shows_through_its_members() {
    let mut s = session();
    let (id, pair) = translucent_pair(&mut s);
    set_knockout(&mut s, id);
    cast_shadow(&mut s, id);
    let before = render(&s);
    assert!(shadow_shows_through(&before));
    run(&mut s, "effect.expandAppearance", json!({"ids": [id.0]}));
    let n = node(&s, id);
    let [image, members] = n.children().unwrap().as_slice() else { panic!("the shadow and the members") };
    assert!(matches!(image.kind, NodeKind::Image(_)), "{}", image.kind_label());
    assert_eq!((n.knockout, members.knockout), (Knockout::Off, Knockout::On));
    assert_eq!(members.children().unwrap().iter().map(|c| c.id).collect::<Vec<_>>(), pair);
    let diff = differing(&before, &render(&s));
    assert!(diff < 150, "{diff} pixels differ");
}

/// A group that is neutral to knockout takes it from the group around it or from the page, and so does its
/// shadow. The parts of a symbol instance with a shadow never knock each other out.
#[test]
fn an_expanded_neutral_object_in_a_knockout_group_keeps_its_shadow() {
    for kind in ["group", "clip group", "symbol instance"] {
        for page in [false, true] {
            let what = format!("{kind}, on a knockout page: {page}");
            let mut s = session();
            let (pair, _) = translucent_pair(&mut s);
            let id = match kind {
                "group" => pair,
                "clip group" => {
                    let mask = square(&mut s, 5, 160, Color::BLACK);
                    run(&mut s, "select.set", json!({"ids": [pair.0, mask.0]}));
                    made(&mut s, "object.clippingMask.make", json!({}))
                }
                _ => {
                    run(&mut s, "select.set", json!({"ids": [pair.0]}));
                    made(&mut s, "symbol.new", json!({"name": "Pair"}))
                }
            };
            cast_shadow(&mut s, id);
            if page {
                run(&mut s, "transparency.togglePageKnockoutGroup", json!({"value": true}));
            } else {
                let around = group(&mut s, &[id]);
                set_knockout(&mut s, around);
            }
            assert_eq!(node(&s, id).knockout, Knockout::Neutral, "{what}");
            let before = render(&s);
            assert!(shadow_shows_through(&before), "{what}");
            run(&mut s, "effect.expandAppearance", json!({"ids": [id.0]}));
            let n = node(&s, id);
            let [image, members] = n.children().unwrap().as_slice() else { panic!("{what}: the shadow and the members") };
            assert!(matches!(image.kind, NodeKind::Image(_)), "{what}: {}", image.kind_label());
            let inside = if kind == "symbol instance" { Knockout::Neutral } else { Knockout::On };
            assert_eq!((n.knockout, members.knockout), (Knockout::Off, inside), "{what}");
            let diff = differing(&before, &render(&s));
            assert!(diff < 150, "{what}: {diff} pixels differ");
        }
    }
}

/// The fills of a path blend with each other in a knockout group, and still do as objects of their own.
#[test]
fn an_expanded_path_stays_one_element_of_a_knockout_group() {
    for shadow in [false, true] {
        let mut s = session();
        let id = square(&mut s, 40, 80, Color::rgb(1.0, 1.0, 0.0));
        let mut cyan = FillLayer::new(Paint::solid(Color::rgb(0.0, 1.0, 1.0)));
        cyan.blend = BlendMode::Multiply;
        s.edit("Appearance", |d, _| {
            d.node_mut(id).unwrap().appearance.items.push(AppearanceItem::Fill(cyan));
            Ok(())
        })
        .unwrap();
        if shadow {
            cast_shadow(&mut s, id);
        }
        let around = group(&mut s, &[id]);
        set_knockout(&mut s, around);
        let before = render(&s);
        let [red, green, ..] = before.pixel(80, 80);
        assert!(red < green, "the cyan fill multiplies with the yellow one: {red}, {green}");
        run(&mut s, "effect.expandAppearance", json!({"ids": [id.0]}));
        assert_eq!(node(&s, id).knockout, Knockout::Off, "with a shadow: {shadow}");
        let diff = differing(&before, &render(&s));
        assert!(diff < 150, "with a shadow: {shadow}: {diff} pixels differ");
    }
}

/// The result names the objects that expand, also where the members of a knockout group move into a group
/// of their own and the clip group around them gives its art new ids.
#[test]
fn expanding_a_knockout_group_with_a_shadow_names_the_members_that_expand() {
    let mut s = session();
    let (id, [first, _]) = translucent_pair(&mut s);
    set_knockout(&mut s, id);
    cast_shadow(&mut s, id);
    s.edit("Appearance", |d, _| {
        let fill = FillLayer::new(Paint::solid(Color::rgb(0.0, 1.0, 0.0)));
        d.node_mut(first).unwrap().appearance.items.push(AppearanceItem::Fill(fill));
        Ok(())
    })
    .unwrap();
    let mask = square(&mut s, 5, 160, Color::BLACK);
    run(&mut s, "select.set", json!({"ids": [id.0, mask.0]}));
    let clip = made(&mut s, "object.clippingMask.make", json!({}));
    run(&mut s, "effect.apply", json!({"ids": [mask.0], "item": null, "effect": "path.offsetPath", "params": {"offset": 3}}));
    let out = run(&mut s, "effect.expandAppearance", json!({"ids": [clip.0]}));
    let ids: Vec<NodeId> = out["ids"].as_array().unwrap().iter().map(|id| NodeId(id.as_u64().unwrap())).collect();
    assert!(ids.contains(&id) && ids.contains(&first), "{ids:?}");
    let images = ids.iter().filter(|id| matches!(node(&s, **id).kind, NodeKind::Image(_))).count();
    assert_eq!(images, 0, "{ids:?}");
}
