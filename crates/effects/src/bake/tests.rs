use super::*;
use craft_geom::{Point, Rect, Shape, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{CharStyle, Effect, NodeId, SliceKind, SliceOptions, TextObject};

/// Type tests need glyph outlines, which only the optional craft-fonts build input provides.
fn skip_without_craft_fonts() -> bool {
    let skip = vectorcraft_text::CRAFT_FONTS.is_empty();
    if skip {
        eprintln!("skipped: built without craft-fonts (set CRAFT_FONTS_DIR to a craft-fonts checkout to run it)");
    }
    skip
}

fn fx(id: &str, params: serde_json::Value) -> Effect {
    Effect { id: id.into(), params, visible: true }
}

/// Asserts that placed gradient `got` has `want`'s start, end, aspect and focal point, within 1e-6.
fn assert_geom_near(got: vectorcraft_color::GradientGeom, want: vectorcraft_color::GradientGeom, what: &str) {
    let near = |a: Point, b: Point| a.distance(b) < 1e-6;
    let focal = match (got.focal, want.focal) {
        (None, None) => true,
        (Some(a), Some(b)) => near(a, b),
        _ => false,
    };
    assert!(
        near(got.start, want.start) && near(got.end, want.end) && (got.aspect - want.aspect).abs() < 1e-6 && focal,
        "{what}: got {got:?}, want {want:?}"
    );
}

/// A document with `n` in its layer. A bake gives out ids above the ones the tests write.
fn doc_with(n: Node) -> Document {
    let mut d = Document::new(400.0, 400.0);
    d.raise_next_id(10_000);
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    crate::tests::store_empty_files(&mut d);
    d
}

/// While an object is asked whether its 3D effect builds art, the objects in its art are not asked: an
/// envelope takes the type there to build art.
#[test]
fn an_object_in_one_that_is_asked_about_is_taken_to_build_its_solid() {
    let flat = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
    let builds = || bends_with_three_d_art(None, &flat);
    let alone = builds();
    let asked = Asked::enter();
    let inside = builds();
    drop(asked);
    assert_eq!([alone, inside, builds()], [false, true, false]);
}

/// An envelope bakes a compound shape to its area when bending its members could change that area: for a
/// member with a pattern fill, whose tiles reach past its path, and for a symbol instance, whose art can
/// hold strokes. Without a document the instance has no art, and a hidden member takes no part. An
/// Intertwine group counts as its members do, and the copy of a raised member takes no part. A member with
/// a visible 3D effect takes part with its outline, not with the faces that the envelope would bend, and
/// one without paint takes part with the outline that its geometry effects give.
#[test]
fn an_envelope_bakes_a_compound_shape_with_a_pattern_or_an_instance_among_its_members() {
    let square = |fill: Paint| {
        let path = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        Node::path(NodeId(2), path, Appearance::basic(fill, Paint::None, 0.0))
    };
    let tiled = || square(vectorcraft_doc::pattern::pattern_paint("Tile"));
    let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Symbol".into(), xf: Affine::IDENTITY });
    let woven = |member: Node| Node::new(NodeId(5), NodeKind::Intertwine { children: vec![Arc::new(member)] });
    let copy = |raised: bool| {
        let mut copy = Node::group(NodeId(6), vec![Arc::new(tiled())]);
        copy.extras_mut().raised_copy = raised;
        copy
    };
    let solid = || square(Paint::solid(Color::WHITE));
    let with_effect = |mut member: Node, id: &str, visible: bool| {
        let mut effect = fx(id, json!({}));
        effect.visible = visible;
        member.appearance.effects.push(effect);
        member
    };
    let doc = Document::new(100.0, 100.0);
    for (what, member, without_document, with_document) in [
        ("a solid fill", square(Paint::solid(Color::WHITE)), false, false),
        ("a pattern fill", tiled(), true, true),
        ("a pattern fill in a group", Node::group(NodeId(4), vec![Arc::new(tiled())]), true, true),
        ("a hidden pattern fill", Node { visible: false, ..tiled() }, false, false),
        ("a symbol instance", instance, false, true),
        ("a solid fill in an Intertwine group", woven(square(Paint::solid(Color::WHITE))), false, false),
        ("a pattern fill in an Intertwine group", woven(tiled()), true, true),
        ("the copy of a raised member", copy(true), false, false),
        ("the same group without the mark", copy(false), true, true),
        ("a path with Extrude & Bevel", with_effect(solid(), "threeD.extrude", true), true, true),
        ("a path with Revolve", with_effect(solid(), crate::REVOLVE, true), true, true),
        ("a path with a hidden Extrude & Bevel", with_effect(solid(), "threeD.extrude", false), false, false),
        ("a group with Extrude & Bevel", with_effect(Node::group(NodeId(7), vec![Arc::new(solid())]), "threeD.extrude", true), true, true),
        ("an Intertwine group with Extrude & Bevel", with_effect(woven(solid()), "threeD.extrude", true), true, true),
        ("a path with Offset Path", with_effect(solid(), "path.offsetPath", true), false, false),
        ("a path without paint", square(Paint::None), false, false),
        ("a path without paint with Offset Path", with_effect(square(Paint::None), "path.offsetPath", true), true, true),
    ] {
        let mut shape = Node::group(NodeId(1), vec![Arc::new(member)]);
        shape.extras_mut().compound_shape = true;
        shape.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
        assert_eq!(bakes_container(None, &shape), without_document, "{what}, without a document");
        assert_eq!(bakes_container(Some(&doc), &shape), with_document, "{what}, in a document");
    }
}

#[test]
fn transparency_stays_on_rows_that_overprint_or_feed_a_white_rasterize() {
    for (darkened, rasterize) in [(false, false), (true, false), (false, true)] {
        let mut n = Node::path(
            NodeId(1),
            shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        // Only a fill or stroke that is alone gives its transparency to the object.
        n.appearance.items.truncate(1);
        let fill = n.appearance.fill_mut().unwrap();
        (fill.opacity, fill.blend, fill.darkened) = (0.5, BlendMode::Multiply, darkened);
        if rasterize {
            fill.effects.push(fx(crate::RASTERIZE, json!({"background": "white"})));
        }

        let n = hoist_transparency(n);
        let fill = n.appearance.fill().unwrap();
        if darkened || rasterize {
            assert!(n.has_default_transparency());
            assert_eq!((fill.opacity, fill.blend), (0.5, BlendMode::Multiply));
        } else {
            assert_eq!((n.opacity, n.blend), (0.5, BlendMode::Multiply));
            assert_eq!((fill.opacity, fill.blend), (1.0, BlendMode::Normal));
        }
    }
}

/// The groups that wait for the faces of their 3D effect are settled wherever a document keeps art: a
/// square's Pathfinder effect stays on, and that of an empty group, whose 3D effect builds nothing, goes.
#[test]
fn waiting_groups_are_settled_in_all_the_art_of_a_document() {
    let mut from = Node::new(NodeId(1), NodeKind::Blend { children: vec![], spec: Default::default() });
    from.appearance.effects = vec![fx(crate::EXTRUDE, json!({})), fx("pathfinder.add", json!({}))];
    let waiting = |id: u64, members: Vec<Arc<Node>>| {
        let mut group = Node::group(NodeId(id), members);
        group.take_effects_as_group(&from);
        assert!(group.awaits_faces());
        Arc::new(group)
    };
    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let art = |id: u64| {
        let square = Node::path(NodeId(id + 1), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), look.clone());
        Arc::new(Node::group(NodeId(id), vec![waiting(id + 2, vec![Arc::new(square)]), waiting(id + 3, vec![])]))
    };
    let mut d = doc_with(Arc::unwrap_or_clone(art(100)));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Art".into(), art: art(200) });
    d.patterns.push(vectorcraft_doc::PatternDef::new("Art", vec![art(300)]));
    d.graph_designs.push(vectorcraft_doc::GraphDesign { name: "Art".into(), art: art(400) });
    settle_document_pieces(&mut d);
    let layer = d.layers[0].children().unwrap()[0].clone();
    let roots = [("layer", layer), ("symbol", d.symbols[0].art.clone()), ("pattern", d.patterns[0].art[0].clone())];
    for (what, root) in roots.into_iter().chain([("graph design", d.graph_designs[0].art.clone())]) {
        let effects = |i: usize| {
            let group = &root.children().unwrap()[i];
            assert!(!group.extras().object_pieces, "{what}");
            group.appearance.effects.iter().map(|e| e.id.clone()).collect::<Vec<_>>()
        };
        assert_eq!(effects(0), [crate::EXTRUDE, "pathfinder.add"], "{what}: a square");
        assert_eq!(effects(1), [crate::EXTRUDE], "{what}: an empty group");
    }
}

#[test]
fn plain_documents_are_not_copied() {
    let mut d = Document::new(100.0, 100.0);
    let id = d.alloc_id();
    let d = doc_with(Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()));
    assert!(bake_document(&d).is_none());
}

#[test]
fn baked_stroke_fallback_stays_with_its_baked_member() {
    use crate::stroke::{note_lobe_fallback, with_lobe_fallback, with_raster_lobe_fallbacks};

    let mut d = Document::new(100.0, 100.0);
    let mut path = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    path.appearance.effects.push(fx("path.outlineStroke", json!({"width": 2})));
    let parent = d.alloc_id();
    let (baked, unscoped) = with_lobe_fallback(|| {
        with_raster_lobe_fallbacks(|| {
            baked_with_lobes(|| {
                let baked = baked_with_lobes(|| {
                    note_lobe_fallback();
                    bake_node_inner(&mut d, &path)
                })?;
                Some(Node::group(parent, vec![Arc::new(baked)]))
            })
        })
    });
    let baked = baked.unwrap();
    assert!(!unscoped);
    assert!(!baked.extras().baked_stroke_lobes);
    assert!(baked.children().unwrap()[0].extras().baked_stroke_lobes);
    let reopened: Node = serde_json::from_value(serde_json::to_value(&baked).unwrap()).unwrap();
    assert!(!reopened.children().unwrap()[0].extras().baked_stroke_lobes);
}

#[test]
fn object_effects_become_geometry_and_raster_effects_stay() {
    let mut n = Node::path(NodeId(50), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
    n.appearance.effects.push(fx("path.offsetPath", json!({"offset": 10.0})));
    n.appearance.effects.push(fx("stylize.dropShadow", json!({})));
    let d = bake_document(&doc_with(n)).unwrap();
    let m = d.node(NodeId(50)).unwrap();
    let b = m.geometric_bounds().unwrap();
    assert!((b.width() - 120.0).abs() < 0.5, "{b:?}");
    assert_eq!(m.appearance.effects.len(), 1);
    assert_eq!(m.appearance.effects[0].id, "stylize.dropShadow");
}

/// The fill colors of the paths under the layers of `d`, in paint order.
fn path_fills(d: &Document) -> Vec<Color> {
    let mut out = vec![];
    d.walk(|n| {
        if matches!(n.kind, NodeKind::Path { .. })
            && let Some(c) = n.appearance.fill_paint().color()
        {
            out.push(c);
        }
    });
    out
}

/// The fill colors of the paths under the layers of `d`, in paint order, with the color of each stop of
/// their gradient fills.
fn fill_and_stop_colors(d: &Document) -> Vec<Color> {
    let mut out = vec![];
    d.walk(|n| {
        if matches!(n.kind, NodeKind::Path { .. }) {
            match n.appearance.fill_paint() {
                Paint::Gradient(paint) => out.extend(paint.gradient.stops.iter().map(|stop| stop.color)),
                paint => out.extend(paint.color()),
            }
        }
    });
    out
}

/// A symbol instance half stained red is baked in its stained colors, as the canvas draws it:
/// moved by a Transform effect, and recolored by a color adjustment (Invert Colors) after the
/// stain.
#[test]
fn a_stained_instance_is_baked_in_its_stained_colors() {
    let blue = Color::rgb8(30, 90, 220);
    let art = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(Paint::solid(blue), Paint::None, 0.0));
    let mut inst = Node::new(NodeId(50), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: craft_geom::Affine::translate((20.0, 20.0)) });
    inst.appearance = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0).into();
    inst.appearance.items.retain(|i| i.is_fill());
    if let vectorcraft_doc::AppearanceItem::Fill(f) = &mut inst.appearance.items[0] {
        f.opacity = 0.5;
    }
    let stained = vectorcraft_doc::symbol_overrides::instance_art(&art, &inst).appearance.fill_paint().color().unwrap();
    assert_ne!(stained.to_hex(), blue.to_hex());
    let [r, g, b] = stained.to_rgb();
    let inverted = Color::rgb(1.0 - r, 1.0 - g, 1.0 - b);
    for (id, params, want) in [("distort.transform", json!({"moveH": 30.0}), stained), (crate::addons::color::INVERT, json!({}), inverted)] {
        let mut n = inst.clone();
        n.appearance.effects.push(fx(id, params));
        let mut d = doc_with(n);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(art.clone()) });
        let fills = path_fills(&bake_document(&d).unwrap());
        assert_eq!(fills.iter().map(Color::to_hex).collect::<Vec<_>>(), [want.to_hex()], "{id}");
    }
}

/// The color adjustment of a group (Invert Colors) recolors what the group's Offset Path or Pathfinder
/// effect makes of its members, also of a symbol instance without effects of its own, whether it is listed
/// before or after that effect.
#[test]
fn a_groups_adjustment_recolors_the_instances_that_its_effects_reshape() {
    let invert = (crate::addons::color::INVERT, json!({}));
    for effect in [("path.offsetPath", json!({"offset": 8.0})), ("pathfinder.trim", json!({})), ("pathfinder.add", json!({}))] {
        for effects in [vec![invert.clone(), effect.clone()], vec![effect.clone(), invert.clone()]] {
            let members = vec![Arc::new(instance(51, "Mark", craft_geom::Affine::IDENTITY)), Arc::new(blue_square(52, 100.0))];
            let mut d = doc_with(with_effects(Node::group(NodeId(50), members), &effects));
            add_symbol(&mut d, "Mark", blue_square(2, 10.0));
            let baked = bake_document(&d).unwrap();
            let fills: std::collections::BTreeSet<String> = path_fills(&baked).iter().map(Color::to_hex).collect();
            assert_eq!(Vec::from_iter(fills), ["#ffff00"], "{effects:?}");
            let mut instances = 0;
            baked.walk(|n| instances += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. })));
            assert_eq!(instances, 0, "{effects:?}: the instance is reshaped");
        }
    }
}

/// A Pathfinder effect combines the members of a group by their own paints, without the color adjustments
/// that the members have, and so does the export of a group with a color adjustment of its own, which then
/// recolors the result.
#[test]
fn a_pathfinder_result_takes_the_groups_adjustment_and_not_its_members() {
    let red_shift = ("adjust.hueSaturation", json!({"hue": 120}));
    let (add, invert) = (("pathfinder.add", json!({})), (crate::addons::color::INVERT, json!({})));
    for (effects, want) in [(vec![add.clone()], "#0000ff"), (vec![add, invert], "#ffff00")] {
        let members = [(51, 10.0), (52, 20.0)].map(|(id, x)| Arc::new(with_effects(blue_square(id, x), std::slice::from_ref(&red_shift))));
        let d = doc_with(with_effects(Node::group(NodeId(50), Vec::from(members)), &effects));
        let fills: Vec<String> = path_fills(&bake_document(&d).unwrap()).iter().map(Color::to_hex).collect();
        assert_eq!(fills, [want], "{effects:?}");
    }
}

/// The adjustment of a group recolors the art of its geometry, Pathfinder, Vector Bevel and shaded 3D effects.
/// It recolors the members where a 3D effect makes an image, and where Transform effects alone move them,
/// unless a group among them has such effects.
#[test]
fn a_groups_adjustment_recolors_the_art_of_its_effects_or_its_members() {
    let copies = ("distort.transform", json!({"moveH": 200, "copies": 1}));
    let offset = ("path.offsetPath", json!({"offset": 8.0}));
    let marks = (crate::CROP_MARKS, json!({}));
    let cases = [
        (vec![], [false, false]),
        (vec![offset.clone()], [true, true]),
        (vec![("pathfinder.add", json!({}))], [true, true]),
        (vec![copies.clone()], [false, true]),
        (vec![marks.clone(), copies.clone()], [false, true]),
        (vec![marks, copies, offset.clone()], [true, true]),
        (vec![offset.clone(), ("threeD.extrude", json!({"depth": 10}))], [true, true]),
        (vec![("threeD.extrude", json!({"depth": 10, "render": {"mode": "rendered"}}))], [false, false]),
        (vec![("threeD.extrude", json!({"depth": 10, "render": {"mode": "rendered"}})), offset.clone()], [true, true]),
        (vec![("stylize.vectorBevel", json!({}))], [true, true]),
    ];
    let plain = blue_square(52, 100.0);
    let reshaped = with_effects(Node::group(NodeId(51), vec![Arc::new(plain.clone())]), &[offset]);
    for (effects, art) in cases {
        for (member, art) in [&plain, &reshaped].into_iter().zip(art) {
            let mut group = with_effects(Node::group(NodeId(50), vec![Arc::new(member.clone())]), &effects);
            assert!(!adjusts_evaluated_art(None, &group), "{effects:?}: no adjustment");
            group.appearance.effects.push(fx(crate::addons::color::INVERT, json!({})));
            assert_eq!(adjusts_evaluated_art(None, &group), art, "{effects:?} around {}", member.id.0);
        }
    }
}

/// Instance 52 of the symbol "Mark" with an Offset Path on its fill, which has no paint and leaves the art
/// its colors.
fn instance_with_offset_fill() -> Node {
    let mut n = instance(52, "Mark", craft_geom::Affine::IDENTITY);
    n.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    n.appearance.items.retain(|i| i.is_fill());
    if let AppearanceItem::Fill(f) = &mut n.appearance.items[0] {
        f.paint = Paint::None;
        f.effects.push(fx("path.offsetPath", json!({"offset": 8.0})));
    }
    n
}

/// A group's color adjustment recolors the symbol art that its Transform effect moves, whether an effect
/// reshapes the instance through an inner group, directly on the instance or on the instance's fill.
#[test]
fn a_moving_groups_adjustment_recolors_the_instance_reshaped_in_it() {
    let offset = [("path.offsetPath", json!({"offset": 8.0}))];
    let mark = instance(52, "Mark", craft_geom::Affine::IDENTITY);
    let members = [
        ("a group with Offset Path", with_effects(Node::group(NodeId(51), vec![Arc::new(mark.clone())]), &offset)),
        ("Offset Path", with_effects(mark.clone(), &offset)),
        ("Transform", with_effects(mark, &[("distort.transform", json!({"rotate": 90}))])),
        ("Offset Path on the fill", instance_with_offset_fill()),
    ];
    let effects = [("distort.transform", json!({"moveH": 30.0})), (crate::addons::color::INVERT, json!({}))];
    for (what, member) in members {
        let mut d = doc_with(with_effects(Node::group(NodeId(50), vec![Arc::new(member)]), &effects));
        add_symbol(&mut d, "Mark", blue_square(2, 10.0));
        let fills: Vec<String> = path_fills(&bake_document(&d).unwrap()).iter().map(Color::to_hex).collect();
        assert_eq!(fills, ["#ffff00"], "{what}");
    }
}

/// Beside a reshaped instance, whose art takes the group's adjustment, an instance whose Transform effect
/// places its Rasterize image takes it too, as on the canvas, where it stays an instance. The export makes
/// paths of both, moved by the group, also when the first is in a group of its own.
#[test]
fn a_placed_image_of_an_instance_takes_the_adjustment_beside_a_reshaped_one() {
    let image = [(crate::RASTERIZE, json!({})), ("distort.transform", json!({"rotate": 90}))];
    let effects = [("distort.transform", json!({"moveH": 30.0})), (crate::addons::color::INVERT, json!({}))];
    let placed = with_effects(instance(51, "Mark", craft_geom::Affine::IDENTITY), &image);
    let nested = Node::group(NodeId(53), vec![Arc::new(placed.clone())]);
    for (what, member) in [("a member", placed), ("in a group", nested)] {
        let reshaped = wide(instance(52, "Mark", craft_geom::Affine::IDENTITY));
        let mut d = doc_with(with_effects(Node::group(NodeId(50), vec![Arc::new(member), Arc::new(reshaped)]), &effects));
        add_symbol(&mut d, "Mark", blue_square(2, 10.0));
        let baked = bake_document(&d).unwrap();
        let fills: Vec<String> = path_fills(&baked).iter().map(Color::to_hex).collect();
        assert_eq!(fills, ["#ffff00", "#ffff00"], "{what}");
        let (mut instances, mut lefts) = (0, vec![]);
        baked.walk(|n| match n.kind {
            NodeKind::SymbolInstance { .. } => instances += 1,
            NodeKind::Path { .. } => lefts.extend(n.geometric_bounds().map(|b| b.x0 > 30.0)),
            _ => {}
        });
        // The squares start at 10 and, with the offset, at 2.
        assert_eq!((instances, lefts), (0, vec![true, true]), "{what}");
    }
}

/// In a group that Transform effects move, the adjustment recolors the evaluated art when a symbol instance
/// becomes paths in it, when type with an inline graphic or a placed document does, also beside a member that
/// makes a Rendered image, and when a 3D effect shades a member and no member makes a Rendered image. An
/// instance that stays one, as it does when its Transform effect places at most 64 Rasterize images of it or
/// when the boundary of a Repeater only moves its copies, does not count, and neither does a live object
/// without instances.
#[test]
fn a_moving_groups_adjustment_waits_for_the_instances_that_become_paths() {
    let mark = instance(52, "Mark", craft_geom::Affine::IDENTITY);
    let turn = ("distort.transform", json!({"rotate": 90}));
    let image = with_effects(mark.clone(), &[(crate::RASTERIZE, json!({})), turn.clone()]);
    let copies = ("distort.transform", json!({"moveH": 30, "copies": 64}));
    let flat = ("distort.transform", json!({"scaleH": 0, "copies": 1}));
    let extrude = ("threeD.extrude", json!({"depth": 10}));
    let rendered = ("threeD.extrude", json!({"depth": 10, "render": {"mode": "rendered"}}));
    let offset = ("path.offsetPath", json!({"offset": 8.0}));
    let file = placed_with_small_art("moved-adjusted-file", 52, 0.0);
    let warped = |n: Node| {
        let warp = vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
        let kind = NodeKind::Envelope {
            content: vec![Arc::new(n)],
            kind: Box::new(warp),
            frame: Box::new(craft_geom::Affine::IDENTITY),
            options: Default::default(),
            fidelity: 0.0,
            editing: false,
        };
        Node::new(NodeId(51), kind)
    };
    let blend = |n: Node| Node::new(NodeId(51), NodeKind::Blend { children: vec![Arc::new(n)], spec: Default::default() });
    let repeater = |n: Node, (id, params): &(&str, serde_json::Value)| distorted_repeater_of(60, n, 100.0, fx(id, params.clone()));
    let beside_shaded = |n: Node| {
        let shaded = with_effects(blue_square(54, 100.0), std::slice::from_ref(&extrude));
        Node::group(NodeId(51), vec![Arc::new(shaded), Arc::new(n)])
    };
    let beside_rendered = |n: Node| {
        let image = with_effects(blue_square(55, 100.0), std::slice::from_ref(&rendered));
        Node::group(NodeId(51), vec![Arc::new(image), Arc::new(n)])
    };
    let cases = [
        ("a plain instance", mark.clone(), false),
        ("a Repeater of an instance with a reshaping boundary", repeater(mark.clone(), &offset), true),
        ("a Repeater of an instance with a turning boundary", repeater(mark.clone(), &turn), false),
        ("a Repeater of a path with a reshaping boundary", repeater(blue_square(53, 10.0), &offset), false),
        ("a turned instance", with_effects(mark.clone(), &[turn]), true),
        ("a turned image of an instance", image.clone(), false),
        ("65 images of an instance", with_effects(mark.clone(), &[(crate::RASTERIZE, json!({})), copies]), true),
        ("a flattened image of an instance", with_effects(mark.clone(), &[(crate::RASTERIZE, json!({})), flat.clone()]), true),
        ("a turned image in a flattened copy of a group", with_effects(Node::group(NodeId(51), vec![Arc::new(image)]), &[flat]), true),
        ("a solid of an instance", with_effects(mark.clone(), std::slice::from_ref(&extrude)), true),
        ("a solid of a path", with_effects(blue_square(53, 10.0), std::slice::from_ref(&extrude)), true),
        ("a rendered solid of a path", with_effects(blue_square(53, 10.0), std::slice::from_ref(&rendered)), false),
        ("a shaded solid beside a rendered solid", beside_shaded(with_effects(blue_square(53, 10.0), std::slice::from_ref(&rendered))), false),
        ("a rendered solid beside a shaded solid", beside_rendered(with_effects(blue_square(53, 10.0), std::slice::from_ref(&extrude))), false),
        ("a rendered solid beside type with an inline graphic", beside_rendered(graphic_type(52)), true),
        ("a rendered solid beside a reshaped instance", beside_rendered(with_effects(mark.clone(), std::slice::from_ref(&offset))), true),
        ("a shaded solid beside a plain path", beside_shaded(blue_square(53, 10.0)), true),
        ("a beveled path", with_effects(blue_square(53, 10.0), &[(crate::VECTOR_BEVEL, json!({}))]), false),
        ("type", type_node(52), false),
        ("type with an inline graphic", graphic_type(52), true),
        ("a placed document", file.clone(), false),
        ("a reshaped placed document", with_effects(file.clone(), std::slice::from_ref(&offset)), true),
        ("an envelope of a placed document", warped(file), true),
        ("an envelope of an instance", warped(mark.clone()), true),
        ("an envelope of a path", warped(blue_square(53, 10.0)), false),
        ("a blend of an instance", blend(mark.clone()), false),
        ("a reshaped blend of an instance", with_effects(blend(mark), std::slice::from_ref(&offset)), true),
        ("a reshaped blend of a path", with_effects(blend(blue_square(53, 10.0)), &[offset]), false),
    ];
    let effects = [("distort.transform", json!({"moveH": 30.0})), (crate::addons::color::INVERT, json!({}))];
    for (what, member, art) in cases {
        let group = with_effects(Node::group(NodeId(50), vec![Arc::new(member)]), &effects);
        assert_eq!(adjusts_evaluated_art(None, &group), art, "{what}");
    }
}

/// Point type with no text that shows the symbol "Mark" as an inline graphic.
fn graphic_type(id: u64) -> Node {
    let mut text = TextObject::point(Point::new(20.0, 60.0), "", CharStyle::default());
    text.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("Mark"), CharStyle::default()));
    Node::new(NodeId(id), NodeKind::Text(Box::new(text)))
}

/// Offset Path makes paths of an inline graphic, of a placed document's art and of an instance in a live
/// object, and Invert Colors recolors them, on the object itself and on a moved group around it.
#[test]
fn an_adjustment_recolors_the_art_that_offset_path_makes_paths_of() {
    let mark = || Arc::new(instance(61, "Mark", craft_geom::Affine::IDENTITY));
    let blend = NodeKind::Blend { children: vec![mark(), Arc::new(blue_square(62, 100.0))], spec: Default::default() };
    let cases = [
        ("inline graphic", graphic_type(52), "#ffff00"),
        ("placed document", placed_with_small_art("adjusted-offset-file", 52, 0.0), "#000000"),
        ("blend", Node::new(NodeId(52), blend), "#ffff00"),
        ("Repeat", Node::new(NodeId(52), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(vec![mark()], 0.0, 0.0))), "#ffff00"),
    ];
    let invert = (crate::addons::color::INVERT, json!({}));
    let moved = ("distort.transform", json!({"moveH": 30.0}));
    for (what, object, want) in cases {
        let own = with_effects(wide(object.clone()), std::slice::from_ref(&invert));
        let around = with_effects(Node::group(NodeId(50), vec![Arc::new(wide(object))]), &[moved.clone(), invert.clone()]);
        for (owner, n) in [("object", own), ("group", around)] {
            assert!(adjusts_evaluated_art(None, &n), "{what}, {owner}");
            let mut d = doc_with(n);
            add_symbol(&mut d, "Mark", blue_square(2, 10.0));
            d.resolve_inline_art();
            let baked = bake_document(&d).unwrap();
            let fills: std::collections::BTreeSet<String> = path_fills(&baked).iter().map(Color::to_hex).collect();
            assert_eq!(Vec::from_iter(fills), [want], "{what}, {owner}");
        }
    }
}

/// Type in perspective, and type with a shadow on a fill of its own, is drawn as paths, and Invert Colors
/// recolors the inline graphic among them in an export. Expand Appearance makes paths of it too.
#[test]
fn an_adjustment_recolors_the_inline_graphics_of_type_that_is_drawn_as_paths() {
    let invert = (crate::addons::color::INVERT, json!({}));
    let mut tilted = graphic_type(52);
    let projection = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.001, 0.0, 1.0]);
    tilted.extras_mut().perspective = Some(Box::new(vectorcraft_doc::PerspectiveAttachment { projection, ..Default::default() }));
    let mut shadowed = graphic_type(52);
    let mut fill = FillLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
    fill.effects.push(fx("stylize.dropShadow", json!({})));
    shadowed.appearance.items.push(AppearanceItem::Fill(fill));
    for (what, plain) in [("in perspective", tilted), ("with a shadow on its fill", shadowed)] {
        for (effects, want) in [(vec![], "#0000ff"), (vec![invert.clone()], "#ffff00")] {
            let n = with_effects(plain.clone(), &effects);
            let mut d = doc_with(n.clone());
            add_symbol(&mut d, "Mark", blue_square(2, 10.0));
            d.resolve_inline_art();
            let art = if effects.is_empty() {
                crate::reshape(Some(&d), &n, None).expect("the type is drawn as paths")
            } else {
                assert!(crate::expand_outlined(Some(&d), &n, None).is_some(), "{what}: expanded");
                bake_document(&d).unwrap().node(NodeId(52)).unwrap().clone()
            };
            let fills: std::collections::BTreeSet<String> = path_fills(&doc_with(art)).iter().map(Color::to_hex).collect();
            assert_eq!(Vec::from_iter(fills), [want], "{what}, {} effects", effects.len());
        }
    }
}

/// Vector Bevel makes no facets of a symbol instance or an image. An export that turns one into a group of its
/// art, with Invert Colors, Offset Path or both, makes none of that group: its art keeps the flat color.
#[test]
fn a_vector_bevel_on_an_instance_or_an_image_makes_no_facets_of_its_art() {
    let bevel = (crate::VECTOR_BEVEL, json!({}));
    let invert = (crate::addons::color::INVERT, json!({}));
    let offset = ("path.offsetPath", json!({"offset": 8.0}));
    let photo = vectorcraft_doc::ImageObject {
        key: "photo".into(),
        width: 1,
        height: 1,
        xf: Affine::scale(20.0),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut image = Node::new(NodeId(52), NodeKind::Image(Box::new(photo)));
    let mut fill = FillLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
    fill.effects.push(fx("convertToShape.rectangle", json!({"relative": true, "extraW": 0, "extraH": 0})));
    image.appearance.items.push(AppearanceItem::Fill(fill));
    let cases = [
        (vec![bevel.clone(), invert.clone()], "#ffff00"),
        (vec![bevel.clone(), offset.clone()], "#0000ff"),
        (vec![offset.clone(), bevel.clone()], "#0000ff"),
        (vec![offset, bevel, invert], "#ffff00"),
    ];
    for (what, object) in [("instance", instance(52, "Mark", craft_geom::Affine::IDENTITY)), ("image", image)] {
        for (effects, want) in &cases {
            let mut d = doc_with(with_effects(object.clone(), effects));
            add_symbol(&mut d, "Mark", blue_square(2, 10.0));
            let fills: std::collections::BTreeSet<String> = path_fills(&bake_document(&d).unwrap()).iter().map(Color::to_hex).collect();
            assert_eq!(Vec::from_iter(fills), [*want], "{what}: {effects:?}");
        }
    }
}

/// The canvas makes a group of a symbol instance that Offset Path reshapes in a Repeat that a Transform
/// effect moves. That group takes no Vector Bevel, as the instance alone has no facets.
#[test]
fn a_repeated_instance_with_a_vector_bevel_has_no_facets_on_the_canvas() {
    let effects = [("path.offsetPath", json!({"offset": 8.0})), (crate::VECTOR_BEVEL, json!({}))];
    let repeat = grid(with_effects(instance(52, "Mark", craft_geom::Affine::IDENTITY), &effects));
    let moved = with_effects(Node::group(NodeId(50), vec![Arc::new(repeat)]), &[("distort.transform", json!({"moveH": 30.0}))]);
    let mut d = doc_with(moved.clone());
    add_symbol(&mut d, "Mark", blue_square(2, 10.0));
    let art = crate::drawn_container(Some(&d), &moved).unwrap();
    // The canvas reshapes each instance that the Repeat keeps as it draws it.
    let mark = &d.symbol("Mark").unwrap().art;
    let (mut paths, mut beveled) = (0, 0);
    let mut count = |n: &Node| {
        paths += usize::from(matches!(n.kind, NodeKind::Path { .. }));
        beveled += usize::from(crate::has_vector_bevel(n));
    };
    art.walk(&mut |n| match n.kind {
        NodeKind::SymbolInstance { .. } => crate::reshape(Some(&d), n, Some(&**mark)).expect("the instance is reshaped").walk(&mut count),
        _ => count(n),
    });
    assert!(paths > 0, "the Repeat draws the square");
    assert_eq!(beveled, 0);
}

/// Path `n` filled with yellow, the inverse of the blue of [`blue_square`].
fn yellow(mut n: Node) -> Node {
    n.appearance = Appearance::basic(Paint::solid(Color::rgb(1.0, 1.0, 0.0)), Paint::None, 0.0).into();
    n
}

/// Invert Colors on the fill of an object, or on a member of a group, inverts the color that the 3D effect
/// or Vector Bevel around it shades: a blue square exports with the faces of a yellow one, also when the
/// object's own Invert Colors then inverts those. The bevel of a member is shaded first.
#[test]
fn adjustments_of_fills_and_members_export_as_the_colors_that_are_shaded() {
    let invert = fx(crate::addons::color::INVERT, json!({}));
    let faces = |n: Node| -> Vec<String> { path_fills(&bake_document(&doc_with(n)).unwrap()).iter().map(Color::to_hex).collect() };
    for effect in [("threeD.extrude", json!({"depth": 10})), (crate::VECTOR_BEVEL, json!({}))] {
        for own in [false, true] {
            let around = |n: Node| {
                let mut n = with_effects(n, std::slice::from_ref(&effect));
                n.appearance.effects.extend(own.then(|| invert.clone()));
                n
            };
            let mut filled = blue_square(52, 100.0);
            filled.appearance.fill_mut().unwrap().effects.push(invert.clone());
            let (got, want) = (faces(around(filled)), faces(around(yellow(blue_square(52, 100.0)))));
            assert!(want.len() > 1, "{}: {want:?}", effect.0);
            assert_eq!(got, want, "{} on the fill's object, own {own}", effect.0);
            if effect.0 == crate::VECTOR_BEVEL {
                continue;
            }
            let mut member = blue_square(52, 100.0);
            member.appearance.effects.push(invert.clone());
            for clipped in [false, true] {
                let group = |n: Node| {
                    let mut children = vec![Arc::new(n)];
                    if clipped {
                        let mut clip = Node::path(NodeId(53), shapes::rectangle(Rect::new(105.0, 5.0, 130.0, 25.0)), Appearance::default());
                        clip.set_clipping_path(true);
                        children.push(Arc::new(clip));
                    }
                    around(Node::new(NodeId(50), NodeKind::Group { children, clip: clipped }))
                };
                let (got, want) = (faces(group(member.clone())), faces(group(yellow(blue_square(52, 100.0)))));
                assert!(want.len() > 1, "{}: {want:?}", effect.0);
                assert_eq!(got, want, "{} on the group, own {own}, clipped {clipped}", effect.0);
            }
        }
    }
}

/// Invert Colors on a member of a group with a Vector Bevel inverts the facets that the export makes of the
/// member, and Invert Colors on the group then inverts them back.
#[test]
fn the_adjustment_of_a_member_recolors_the_facets_of_its_groups_bevel() {
    let invert = (crate::addons::color::INVERT, json!({}));
    let facets = |member: &[(&str, serde_json::Value)], own: &[(&str, serde_json::Value)]| -> Vec<Color> {
        let square = with_effects(blue_square(52, 100.0), member);
        let group = with_effects(Node::group(NodeId(50), vec![Arc::new(square)]), &[(crate::VECTOR_BEVEL, json!({}))]);
        path_fills(&bake_document(&doc_with(with_effects(group, own))).unwrap())
    };
    let one = std::slice::from_ref(&invert);
    let plain = facets(&[], &[]);
    let shades: std::collections::BTreeSet<_> = plain.iter().map(Color::to_hex).collect();
    assert!(shades.len() > 1, "{shades:?}");
    let inverted: Vec<[f32; 3]> = plain.iter().map(|c| c.to_rgb().map(|v| 1.0 - v)).collect();
    let unchanged: Vec<[f32; 3]> = plain.iter().map(Color::to_rgb).collect();
    for (what, own, want) in [("the member", &[][..], inverted), ("the member and the group", one, unchanged)] {
        let got = facets(one, own);
        assert_eq!(got.len(), want.len(), "{what}");
        for (got, want) in got.iter().map(Color::to_rgb).zip(want) {
            for (a, b) in got.iter().zip(want) {
                assert!((a - b).abs() < 5e-3, "{what}: {got:?}, not {want:?}");
            }
        }
    }
}

/// The meshes of a solid, which a model file gets, have the colors that Invert Colors on the object gives.
#[test]
fn the_meshes_of_a_solid_take_the_adjustments_of_the_object() {
    let effects = [("threeD.extrude", json!({"depth": 10})), (crate::addons::color::INVERT, json!({}))];
    let colors = |n: Node| -> Vec<[f32; 4]> { crate::three_d_meshes(&n).unwrap().iter().map(|m| m.color).collect() };
    let want = colors(with_effects(yellow(blue_square(52, 100.0)), &effects[..1]));
    assert!(!want.is_empty());
    assert_eq!(colors(with_effects(blue_square(52, 100.0), &effects)), want);
}

/// The adjustments of a group with a rendered solid, and of a symbol instance in it, recolor the art of the
/// instance before the image is made: the export has the image of a symbol in those colors.
#[test]
fn adjustments_recolor_the_instances_in_a_rendered_solid() {
    let invert = (crate::addons::color::INVERT, json!({}));
    let rendered = ("threeD.extrude", json!({"depth": 10, "render": {"mode": "rendered", "quality": "low"}}));
    type Effects<'a> = &'a [(&'a str, serde_json::Value)];
    let images = |member: Effects<'_>, own: Effects<'_>, art: Node| -> Vec<String> {
        let mark = with_effects(instance(52, "Mark", craft_geom::Affine::IDENTITY), member);
        let group = with_effects(with_effects(Node::group(NodeId(50), vec![Arc::new(mark)]), std::slice::from_ref(&rendered)), own);
        let mut d = doc_with(group);
        add_symbol(&mut d, "Mark", art);
        let mut keys = vec![];
        bake_document(&d).unwrap().walk(|n| {
            if let NodeKind::Image(im) = &n.kind {
                keys.push(im.key.clone());
            }
        });
        keys
    };
    let one = std::slice::from_ref(&invert);
    let blue = || blue_square(2, 100.0);
    let want = images(&[], &[], yellow(blue()));
    assert_eq!(want.len(), 1);
    assert_ne!(images(&[], &[], blue()), want, "without an adjustment");
    assert_eq!(images(&[], one, blue()), want, "the group's");
    assert_eq!(images(one, &[], blue()), want, "the instance's");
}

/// Invert Colors on an object or group with a 3D effect or Vector Bevel, and on a moved group around a solid,
/// inverts the shades of its faces: the faces are those of the object without it, in the inverse colors.
#[test]
fn an_adjustment_recolors_the_shaded_faces_of_3d_and_vector_bevel() {
    let invert = (crate::addons::color::INVERT, json!({}));
    let moved = ("distort.transform", json!({"moveH": 30.0}));
    let faces = |n: Node| -> Vec<[f32; 3]> {
        let mut d = doc_with(n);
        add_symbol(&mut d, "Mark", blue_square(2, 100.0));
        path_fills(&bake_document(&d).unwrap()).iter().map(Color::to_rgb).collect()
    };
    let mut letters = type_node(52);
    if let NodeKind::Text(t) = &mut letters.kind {
        t.runs[0].style.fill = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    }
    let repeat = Node::new(NodeId(52), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(blue_square(61, 100.0))], 0.0, 0.0)));
    for effect in [("threeD.extrude", json!({"depth": 10})), ("stylize.vectorBevel", json!({}))] {
        let square = with_effects(blue_square(52, 100.0), std::slice::from_ref(&effect));
        let group = with_effects(Node::group(NodeId(50), vec![Arc::new(blue_square(52, 100.0))]), std::slice::from_ref(&effect));
        let around = with_effects(Node::group(NodeId(50), vec![Arc::new(square.clone())]), std::slice::from_ref(&moved));
        let mark = with_effects(instance(52, "Mark", craft_geom::Affine::IDENTITY), std::slice::from_ref(&effect));
        let cases = [
            ("path", square),
            ("group", group),
            ("Repeat", with_effects(repeat.clone(), std::slice::from_ref(&effect))),
            ("type", with_effects(letters.clone(), std::slice::from_ref(&effect))),
            ("symbol instance", mark),
            ("moved group", around),
        ];
        for (what, plain) in cases {
            // The bevel of a member is made after the effects of the group, from the recolored member. An
            // instance has no bevel.
            if matches!(what, "moved group" | "symbol instance") && effect.0 == crate::VECTOR_BEVEL {
                continue;
            }
            if what == "type" && skip_without_craft_fonts() {
                continue;
            }
            let what = format!("{} on a {what}", effect.0);
            let inverted = faces(with_effects(plain.clone(), std::slice::from_ref(&invert)));
            let plain = faces(plain);
            let shades: std::collections::BTreeSet<String> = plain.iter().map(|[r, g, b]| Color::rgb(*r, *g, *b).to_hex()).collect();
            assert!(shades.len() > 1, "{what}: {shades:?}");
            assert_eq!(inverted.len(), plain.len(), "{what}");
            for (got, from) in inverted.iter().zip(&plain) {
                for (a, b) in got.iter().zip(from) {
                    assert!((a + b - 1.0).abs() < 1e-3, "{what}: {from:?} became {got:?}");
                }
            }
        }
    }
}

/// The adjustment waits for the object's own shaded Extrude, and for the shaded Revolve of a fill. When two
/// fills use Rendered Extrude, it recolors both fills first even if a gradient or a later Offset Path makes
/// one fall back to shaded faces.
#[test]
fn rendered_fills_defer_to_object_extrude_and_keep_adjustments_when_one_falls_back() {
    let rendered = fx("threeD.extrude", json!({"depth": 10, "render": {"mode": "rendered", "quality": "low"}}));
    let mut square = with_effects(blue_square(52, 100.0), &[(crate::addons::color::INVERT, json!({}))]);
    square.appearance.fill_mut().unwrap().effects.push(rendered.clone());

    let shaded = with_effects(square.clone(), &[("threeD.extrude", json!({"depth": 10}))]);
    let d = doc_with(shaded.clone());
    assert!(adjusts_evaluated_art(Some(&d), &shaded));

    // A shaded Revolve on the fill draws in place of the object's own Rendered Extrude.
    let mut revolved = with_effects(square.clone(), &[("threeD.extrude", rendered.params.clone())]);
    revolved.appearance.fill_mut().unwrap().effects = vec![fx(crate::REVOLVE, json!({}))];
    let d = doc_with(revolved.clone());
    assert!(adjusts_evaluated_art(Some(&d), &revolved));

    let mut gradient = FillLayer::new(Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default()))));
    gradient.effects.push(rendered);
    let mut offset = square.appearance.fill().unwrap().clone();
    offset.effects.push(fx("path.offsetPath", json!({"offset": 8.0})));

    for (what, fill) in [("gradient", gradient), ("later Offset Path", offset)] {
        let mut square = square.clone();
        square.appearance.items.push(AppearanceItem::Fill(fill));
        let d = doc_with(square.clone());
        assert!(crate::own_rendered_warning(&d, &square).is_some(), "{what}");
        assert!(!adjusts_evaluated_art(Some(&d), &square), "{what}");
    }
}

/// A see-through member makes Rendered Revolve fall back to shaded faces. The adjustment inverts
/// their shades on the solid itself and on the moved group around it.
#[test]
fn an_adjustment_recolors_the_fallback_faces_of_rendered_revolve() {
    let mut square = blue_square(52, 100.0);
    square.opacity = 0.5;
    let solid =
        with_effects(Node::group(NodeId(51), vec![Arc::new(square)]), &[(crate::REVOLVE, json!({"render": {"mode": "rendered", "quality": "low"}}))]);
    let d = doc_with(solid.clone());
    assert!(crate::own_rendered_warning(&d, &solid).is_some());
    let moved = with_effects(Node::group(NodeId(50), vec![Arc::new(solid.clone())]), &[("distort.transform", json!({"moveH": 30.0}))]);

    for plain in [solid, moved] {
        let adjusted = with_effects(plain.clone(), &[(crate::addons::color::INVERT, json!({}))]);
        let d = doc_with(adjusted.clone());
        assert!(adjusts_evaluated_art(Some(&d), &adjusted));
        // Smooth shading gives a lit face a gradient.
        let inverted = fill_and_stop_colors(&bake_document(&d).unwrap());
        let plain = fill_and_stop_colors(&bake_document(&doc_with(plain)).unwrap());
        let shades: std::collections::BTreeSet<_> = plain.iter().map(Color::to_hex).collect();
        assert!(shades.len() > 1, "{shades:?}");
        assert_eq!(inverted.len(), plain.len());
        for (got, from) in inverted.iter().zip(&plain) {
            for (a, b) in got.to_rgb().into_iter().zip(from.to_rgb()) {
                assert!((a + b - 1.0).abs() < 1e-3, "{from:?} became {got:?}");
            }
        }
    }
}

/// Where the effects around an object give a Rendered solid its shaded faces, its adjustment recolors those
/// faces, as it does for a solid that is shaded itself.
#[test]
fn an_adjustment_recolors_the_faces_that_effects_around_an_object_force() {
    let solid = |params: Value, inverted: bool| {
        let mut n = with_effects(blue_square(52, 100.0), &[(crate::EXTRUDE, params)]);
        if inverted {
            n.appearance.effects.push(fx(crate::addons::color::INVERT, json!({})));
        }
        n
    };
    let faces = |params: Value, inverted: bool| {
        let baked = bake_isolated_document(&doc_with(solid(params, inverted)), &[true]).unwrap();
        fill_and_stop_colors(&baked).iter().map(Color::to_hex).collect::<Vec<_>>()
    };
    let rendered = || json!({"depth": 10, "rotateY": 30, "render": {"mode": "rendered", "quality": "low"}});
    let shaded = || json!({"depth": 10, "rotateY": 30});
    let plain = faces(rendered(), false);
    assert!(plain.len() > 1, "{plain:?}");
    assert_eq!(plain, faces(shaded(), false), "the same faces");
    let inverted = faces(rendered(), true);
    assert_eq!(inverted, faces(shaded(), true));
    assert_ne!(inverted, plain);
}

/// The copies of an instance's image are counted as they are made: doubled in size each time, 64 of them
/// stop where they are out of reach, so the group keeps the instance. Without the art or with copies that
/// all stay in reach there are too many.
#[test]
fn copies_out_of_reach_do_not_count_as_images_of_an_instance() {
    let mark = Node::new(NodeId(52), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Default::default() });
    let group = |params: Value| {
        let member = with_effects(mark.clone(), &[(crate::RASTERIZE, json!({})), ("distort.transform", params)]);
        let effects = [("distort.transform", json!({"moveH": 30.0})), (crate::addons::color::INVERT, json!({}))];
        with_effects(Node::group(NodeId(50), vec![Arc::new(member)]), &effects)
    };
    let (growing, moving) = (group(json!({"copies": 64, "scaleH": 200, "scaleV": 200})), group(json!({"copies": 64, "moveH": 1.0})));
    let mut d = doc_with(growing.clone());
    d.symbols.push(vectorcraft_doc::Symbol { name: "Mark".into(), art: Arc::new(blue_square(60, 10.0)), dynamic: false });
    let answers = [&growing, &moving].map(|n| [Some(&d), None].map(|d| adjusts_evaluated_art(d, n)));
    assert_eq!(answers, [[false, true], [true, true]]);
    assert!(crate::adjust::moves_placed_instances(Some(&d), &growing));
    let drawn = crate::drawn_container(Some(&d), &growing).unwrap();
    assert!(matches!(drawn.children().unwrap()[0].kind, NodeKind::SymbolInstance { .. }), "the canvas keeps the instance");
}

/// An image makes no solids and no bevel facets, so its 3D effect or Vector Bevel leaves it to be recolored
/// as an image.
#[test]
fn an_adjustment_recolors_an_image_whose_3d_effect_or_bevel_makes_no_art() {
    for effect in ["threeD.extrude", crate::VECTOR_BEVEL] {
        let mut d = adjusted_image_blend();
        let photo = d.node(NodeId(820)).unwrap().clone();
        let photo = with_effects(photo, &[(effect, json!({}))]);
        assert!(adjusts_evaluated_art(None, &photo), "{effect}");
        let baked = bake_object(&mut d, &photo).unwrap();
        let mut keys = vec![];
        baked.walk(&mut |n| {
            if let NodeKind::Image(im) = &n.kind {
                keys.push(im.key.clone());
            }
        });
        assert_eq!(keys.len(), 1, "{effect}");
        assert_ne!(keys[0], "photo", "{effect}");
    }
}

/// The adjustment of a moved group recolors the paths that the Offset Path of a Repeater's boundary makes of
/// the instances in the copies.
#[test]
fn a_moving_groups_adjustment_recolors_the_instances_that_a_repeaters_boundary_reshapes() {
    let mark = instance(61, "Mark", craft_geom::Affine::IDENTITY);
    let repeater = distorted_repeater_of(60, mark, 100.0, fx("path.offsetPath", json!({"offset": 8.0})));
    let effects = [("distort.transform", json!({"moveH": 30.0})), (crate::addons::color::INVERT, json!({}))];
    let mut d = doc_with(with_effects(Node::group(NodeId(50), vec![Arc::new(repeater)]), &effects));
    add_symbol(&mut d, "Mark", blue_square(2, 10.0));
    let baked = bake_document(&d).unwrap();
    let fills: std::collections::BTreeSet<String> = path_fills(&baked).iter().map(Color::to_hex).collect();
    let mut instances = 0;
    baked.walk(|n| instances += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. })));
    assert_eq!((Vec::from_iter(fills), instances), (vec!["#ffff00".to_string()], 0));
}

/// The copies of a group that carry Crop Marks take the group's color adjustment with the instance that is
/// reshaped in them, and their marks keep the Registration color.
#[test]
fn copies_with_crop_marks_take_the_adjustment_and_their_marks_do_not() {
    let effects =
        [(crate::CROP_MARKS, json!({})), ("distort.transform", json!({"moveH": 200, "copies": 1})), (crate::addons::color::INVERT, json!({}))];
    let reshaped = Arc::new(wide(instance(52, "Mark", craft_geom::Affine::IDENTITY)));
    let mut d = doc_with(with_effects(Node::group(NodeId(50), vec![reshaped]), &effects));
    add_symbol(&mut d, "Mark", blue_square(2, 10.0));
    let baked = bake_document(&d).unwrap();
    let fills: Vec<String> = path_fills(&baked).iter().map(Color::to_hex).collect();
    assert_eq!(fills, ["#ffff00", "#ffff00"]);
    let mut strokes = vec![];
    baked.walk(|n| strokes.extend(n.appearance.stroke().map(|s| s.paint.clone()).filter(|p| !p.is_none())));
    strokes.dedup();
    assert_eq!(strokes, [Paint::registration()]);
}

/// In a group with Crop Marks whose copies keep type as type, the adjustment recolors the members first.
/// Hidden type becomes no type in the copies and does not count.
#[test]
fn type_in_copies_with_crop_marks_has_the_members_recolored_first() {
    if skip_without_craft_fonts() {
        return;
    }
    let effects =
        [(crate::CROP_MARKS, json!({})), ("distort.transform", json!({"moveH": 200, "copies": 1})), (crate::addons::color::INVERT, json!({}))];
    let adjusted = with_effects(type_node(53), &[("adjust.hueSaturation", json!({"hue": 120}))]);
    let hidden = Node { visible: false, ..type_node(53) };
    for (what, text, art) in [("type", type_node(53), false), ("adjusted type", adjusted, false), ("hidden type", hidden, true)] {
        let members = vec![Arc::new(wide(instance(52, "Mark", craft_geom::Affine::IDENTITY))), Arc::new(text)];
        let group = with_effects(Node::group(NodeId(50), members), &effects);
        assert_eq!(adjusts_evaluated_art(None, &group), art, "{what}");
    }
}

/// In a group of type and an instance that is reshaped, the type takes the group's adjustment and stays type,
/// and the marks keep the Registration color. The paths of the instance take the adjustment too, when each copy
/// carries the Crop Marks and when the marks go around all the copies.
#[test]
fn a_groups_adjustment_reaches_the_instance_beside_type_and_leaves_the_crop_marks() {
    if skip_without_craft_fonts() {
        return;
    }
    let marks = (crate::CROP_MARKS, json!({}));
    let copies = ("distort.transform", json!({"moveH": 400, "copies": 1}));
    let invert = (crate::addons::color::INVERT, json!({}));
    for effects in [[marks.clone(), copies.clone(), invert.clone()], [copies, marks, invert]] {
        let mut text = type_node(53);
        if let NodeKind::Text(t) = &mut text.kind {
            for run in &mut t.runs {
                run.style.fill = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
            }
        }
        let members = vec![Arc::new(wide(instance(52, "Mark", craft_geom::Affine::IDENTITY))), Arc::new(text)];
        let mut d = doc_with(with_effects(Node::group(NodeId(50), members), &effects));
        add_symbol(&mut d, "Mark", blue_square(2, 10.0));
        let baked = bake_document(&d).unwrap();
        let (mut type_fills, mut strokes) = (vec![], vec![]);
        baked.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                type_fills.extend(t.runs.iter().filter_map(|r| r.style.fill.color()).map(|c| c.to_hex()));
            }
            strokes.extend(n.appearance.stroke().map(|s| s.paint.clone()).filter(|p| !p.is_none()));
        });
        let mut path_colors: Vec<String> = path_fills(&baked).iter().map(Color::to_hex).collect();
        path_colors.dedup();
        type_fills.dedup();
        strokes.dedup();
        let yellow = vec!["#ffff00".to_string()];
        assert_eq!((type_fills, path_colors), (yellow.clone(), yellow), "{effects:?}");
        assert_eq!(strokes, [Paint::registration()], "{effects:?}");
    }
}

/// Type with a color adjustment of its own stays type beside an instance that is reshaped, and takes its own
/// adjustment and then the group's.
#[test]
fn adjusted_type_stays_type_beside_a_reshaped_instance() {
    if skip_without_craft_fonts() {
        return;
    }
    let mut text = with_effects(type_node(53), &[("adjust.hueSaturation", json!({"hue": 120}))]);
    if let NodeKind::Text(t) = &mut text.kind {
        for run in &mut t.runs {
            run.style.fill = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
        }
    }
    let nested = Node::group(NodeId(51), vec![Arc::new(text)]);
    let reshaped = wide(instance(52, "Mark", craft_geom::Affine::IDENTITY));
    let effects = [("distort.transform", json!({"moveH": 30.0})), (crate::addons::color::INVERT, json!({}))];
    let mut d = doc_with(with_effects(Node::group(NodeId(50), vec![Arc::new(reshaped), Arc::new(nested)]), &effects));
    add_symbol(&mut d, "Mark", blue_square(2, 10.0));
    let baked = bake_document(&d).unwrap();
    let mut type_fills = vec![];
    baked.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            type_fills.extend(t.runs.iter().filter_map(|r| r.style.fill.color()).map(|c| c.to_hex()));
        }
    });
    let fills: Vec<String> = path_fills(&baked).iter().map(Color::to_hex).collect();
    // Hue 120 turns blue into red, and Invert Colors turns that into cyan.
    assert_eq!((type_fills, fills), (vec!["#00ffff".to_string()], vec!["#ffff00".to_string()]));
}

/// A group whose copies do not fit keeps its effects, with its members recolored once.
#[test]
fn a_group_whose_repeaters_do_not_fit_is_recolored_once() {
    let effects = [("path.offsetPath", json!({"offset": 8.0})), (crate::addons::color::INVERT, json!({}))];
    let members = vec![Arc::new(distorted_repeater(900)), Arc::new(blue_square(52, 100.0))];
    let d = doc_with(with_effects(Node::group(NodeId(50), members), &effects));
    let baked = with_repeater_allowance(0, || bake(&d, None)).unwrap();
    let group = baked.node(NodeId(50)).unwrap();
    let ids: Vec<&str> = group.appearance.effects.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["path.offsetPath"]);
    assert_eq!(baked.node(NodeId(52)).unwrap().appearance.fill_paint().color().unwrap().to_hex(), "#ffff00");
}

#[test]
fn a_baked_transform_moves_a_placed_gradient_with_the_path() {
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let ramp = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    let geom = GradientGeom { start: Point::new(0.0, 50.0), end: Point::new(100.0, 50.0), aspect: 1.0, focal: None };
    let placed = Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..ramp }));
    let placed_geom = |n: &Node| match n.appearance.fill_paint() {
        Paint::Gradient(g) => g.geom.unwrap(),
        p => panic!("a gradient: {p:?}"),
    };
    // A move 30 pt right, and a turn of 90° with the width halved about the center (50, 50): the
    // square becomes 100 pt wide and 50 pt tall, and the gradient runs from the bottom up.
    let moves = [
        (json!({"moveH": 30.0}), Point::new(30.0, 0.0), GradientGeom { start: Point::new(30.0, 50.0), end: Point::new(130.0, 50.0), ..geom }),
        (
            json!({"rotate": 90.0, "scaleH": 50.0}),
            Point::new(0.0, 25.0),
            GradientGeom { start: Point::new(50.0, 75.0), end: Point::new(50.0, 25.0), ..geom },
        ),
    ];
    // Alone, with a stroke whose own effect makes one path for each fill and stroke, and as the
    // fill's own effect.
    for (params, corner, want) in moves {
        for (split, own) in [(false, false), (true, false), (true, true)] {
            let mut ap = Appearance::basic(placed.clone(), Paint::solid(Color::BLACK), if split { 1.0 } else { 0.0 });
            if split && let AppearanceItem::Stroke(s) = &mut ap.items[1] {
                s.effects.push(fx("path.offsetPath", json!({"offset": 5.0})));
            }
            let transform = fx("distort.transform", params.clone());
            if own {
                ap.items[0].effects_mut().push(transform.clone());
            }
            let mut n = Node::path(NodeId(50), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), ap);
            if !own {
                n.appearance.effects.push(transform);
            }
            let d = bake_document(&doc_with(n)).unwrap();
            let m = d.node(NodeId(50)).unwrap();
            let fill: &Node = if split { &m.children().unwrap()[0] } else { m };
            let b = fill.geometric_bounds().unwrap();
            assert!(b.origin().distance(corner) < 1e-6, "{params}, split {split}, own {own}: {b:?}");
            assert_geom_near(placed_geom(fill), want, &format!("{params}, split {split}, own {own}"));
        }
    }
}

/// A stroke's own Transform effect or Free Distort moves the gradient placed on that stroke.
#[test]
fn a_strokes_own_transform_and_free_distort_move_its_placed_gradient() {
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let ramp = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    let geom = GradientGeom { start: Point::new(0.0, 50.0), end: Point::new(100.0, 50.0), aspect: 1.0, focal: None };
    let placed = Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..ramp }));
    // Moved 30 pt right by Transform, and one width (100 pt) right by Free Distort.
    let moves = [
        (fx("distort.transform", json!({"moveH": 30.0})), 30.0),
        (fx("distort.freeDistort", json!({"corners": [[1.0, 0.0], [2.0, 0.0], [2.0, 1.0], [1.0, 1.0]]})), 100.0),
    ];
    for (e, moved) in moves {
        let mut ap = Appearance::basic(Paint::None, placed.clone(), 4.0);
        let Some(stroke) = ap.items.iter_mut().find(|i| matches!(i, AppearanceItem::Stroke(_))) else { panic!("a stroke") };
        stroke.effects_mut().push(e.clone());
        let n = Node::path(NodeId(50), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), ap);
        let d = bake_document(&doc_with(n)).unwrap();
        let mut geoms = vec![];
        d.node(NodeId(50)).unwrap().walk(&mut |c: &Node| {
            for item in &c.appearance.items {
                if let AppearanceItem::Stroke(s) = item
                    && let Paint::Gradient(g) = &s.paint
                {
                    geoms.push(g.geom.unwrap());
                }
            }
        });
        assert!(!geoms.is_empty(), "{}: the stroke keeps its gradient", e.id);
        let want = GradientGeom { start: Point::new(moved, 50.0), end: Point::new(100.0 + moved, 50.0), ..geom };
        for g in geoms {
            assert_geom_near(g, want, &e.id);
        }
    }
}

#[test]
fn a_fills_gradient_follows_the_effects_around_its_transform_with_options() {
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let ramp = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    let geom = GradientGeom { start: Point::new(0.0, 50.0), end: Point::new(100.0, 50.0), aspect: 1.0, focal: None };
    let placed = Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..ramp }));
    let moved = fx("distort.transform", json!({"moveH": 30.0}));
    let scales_strokes = fx("distort.transform", json!({"strokes": true}));
    // A move before and a move after the fill's Transform effect with Scale Strokes & Effects on.
    for fill_fx in [vec![moved.clone(), scales_strokes.clone()], vec![scales_strokes, moved]] {
        let mut ap = Appearance::basic(placed.clone(), Paint::None, 0.0);
        *ap.items[0].effects_mut() = fill_fx.clone();
        let n = Node::path(NodeId(50), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), ap);
        let d = bake_document(&doc_with(n)).unwrap();
        let mut found = vec![];
        d.node(NodeId(50)).unwrap().walk(&mut |c: &Node| {
            if let Paint::Gradient(g) = c.appearance.fill_paint() {
                found.push((c.geometric_bounds().unwrap(), g.geom.unwrap()));
            }
        });
        assert!(!found.is_empty(), "{fill_fx:?}: the fill keeps its gradient");
        let want = GradientGeom { start: Point::new(30.0, 50.0), end: Point::new(130.0, 50.0), ..geom };
        for (b, g) in found {
            assert!(b.origin().distance(Point::new(30.0, 0.0)) < 1e-6, "{fill_fx:?}: {b:?}");
            assert_geom_near(g, want, &format!("{fill_fx:?}"));
        }
    }
}

#[test]
fn baked_free_distort_moves_placed_gradients_from_the_bounds_to_the_distorted_bounds() {
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let ramp = |kind| GradientPaint::new(Gradient::new(kind, stops.clone()));
    let linear = GradientGeom { start: Point::new(20.0, 50.0), end: Point::new(80.0, 50.0), aspect: 1.0, focal: None };
    let radial = GradientGeom { start: Point::new(40.0, 30.0), end: Point::new(60.0, 30.0), aspect: 0.5, focal: Some(Point::new(45.0, 32.0)) };
    let placed_linear = Paint::Gradient(Box::new(GradientPaint { geom: Some(linear), ..ramp(GradientKind::Linear) }));
    let placed_radial = Paint::Gradient(Box::new(GradientPaint { geom: Some(radial), ..ramp(GradientKind::Radial) }));
    let fitted = Paint::Gradient(Box::new(ramp(GradientKind::Linear)));
    let baked = |fill: &Paint, e: Effect| {
        let mut n = Node::path(NodeId(50), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(fill.clone(), Paint::None, 0.0));
        n.appearance.effects.push(e);
        let d = bake_document(&doc_with(n)).unwrap();
        let m = d.node(NodeId(50)).unwrap();
        match m.appearance.fill_paint() {
            Paint::Gradient(g) => (m.geometric_bounds().unwrap(), (*g).clone()),
            p => panic!("a gradient: {p:?}"),
        }
    };
    let near = |a: Point, b: Point| a.distance(b) < 1e-6;
    // The bottom right corner moves 50 pt right, so the bounds grow from 0..100 to 0..150 across.
    let corners = json!({"corners": [[0.0, 0.0], [1.0, 0.0], [1.5, 1.0], [0.0, 1.0]]});
    let distort = || fx("distort.freeDistort", corners.clone());
    let (b, g) = baked(&placed_linear, distort());
    assert!((b.x1 - 150.0).abs() < 1e-6, "{b:?}");
    let geom = g.geom.unwrap();
    assert!(near(geom.start, Point::new(30.0, 50.0)) && near(geom.end, Point::new(120.0, 50.0)), "{geom:?}");
    // A radial gradient's center, focal point and ellipse take the same stretch: the radius along
    // the vector grows from 20 to 30 pt and the 10 pt radius across it stays.
    let (_, g) = baked(&placed_radial, distort());
    let want = GradientGeom { start: Point::new(60.0, 30.0), end: Point::new(90.0, 30.0), aspect: 1.0 / 3.0, focal: Some(Point::new(67.5, 32.0)) };
    assert_geom_near(g.geom.unwrap(), want, "radial");
    // A fitted gradient stays fitted, and fits the distorted outline.
    assert_eq!(baked(&fitted, distort()).1.geom, None);
}

/// A gradient fitted to the object turns, reflects and stretches with a Transform effect that a
/// refit would not reproduce: it is fixed to its fit on the geometry the effect takes, then mapped.
/// Moves and even scales leave it fitted.
#[test]
fn a_fitted_gradient_turns_reflects_and_stretches_with_a_transform_effect() {
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let fitted = |kind| Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(kind, stops.clone()))));
    let geom = |start: (f64, f64), end: (f64, f64)| GradientGeom { start: start.into(), end: end.into(), aspect: 1.0, focal: None };
    // The geometry of the baked fill (`own`: the Transform effect is the fill's own effect).
    let baked = |kind, effects: &[Effect], own: bool| {
        let mut ap = Appearance::basic(fitted(kind), Paint::None, 0.0);
        if own {
            *ap.items[0].effects_mut() = effects.to_vec();
        }
        let mut n = Node::path(NodeId(50), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), ap);
        if !own {
            n.appearance.effects = effects.to_vec();
        }
        let d = bake_document(&doc_with(n)).unwrap();
        let mut found = vec![];
        d.node(NodeId(50)).unwrap().walk(&mut |c: &Node| {
            if let Paint::Gradient(g) = c.appearance.fill_paint() {
                found.push(g.geom);
            }
        });
        assert_eq!(found.len(), 1, "{effects:?}, own {own}");
        found[0]
    };
    let t = |params| fx("distort.transform", params);
    let offset = fx("path.offsetPath", json!({"offset": 10.0, "joins": "miter"}));
    let corners = json!({"corners": [[1.0, 0.0], [2.0, 0.0], [2.0, 1.0], [1.0, 1.0]]});
    let linear = GradientKind::Linear;
    let cases = [
        // A quarter turn about the center: the left to right ramp runs from the bottom up.
        (linear, vec![t(json!({"rotate": 90.0}))], geom((50.0, 100.0), (50.0, 0.0))),
        // Reflected left to right: the ramp runs from right to left.
        (linear, vec![t(json!({"reflectX": true}))], geom((100.0, 50.0), (0.0, 50.0))),
        // With Scale Strokes & Effects on, the same.
        (linear, vec![t(json!({"rotate": 90.0, "strokes": true}))], geom((50.0, 100.0), (50.0, 0.0))),
        // Offset Path grows the square to -10..110 first: the turn takes the fit across 120 pt.
        (linear, vec![offset.clone(), t(json!({"rotate": 90.0}))], geom((50.0, 110.0), (50.0, -10.0))),
        // Stretched to twice the width: the circle of radius 50 about the center becomes an
        // ellipse 100 pt across and 50 pt tall.
        (GradientKind::Radial, vec![t(json!({"scaleH": 200.0}))], GradientGeom { aspect: 0.5, ..geom((50.0, 50.0), (150.0, 50.0)) }),
        // Turned, then moved one width right by Free Distort: the fixed gradient moves with it.
        (linear, vec![t(json!({"rotate": 90.0})), fx("distort.freeDistort", corners)], geom((150.0, 100.0), (150.0, 0.0))),
    ];
    for (kind, effects, want) in cases {
        for own in [false, true] {
            let what = format!("{kind:?} {effects:?}, own {own}");
            let got = baked(kind, &effects, own).unwrap_or_else(|| panic!("{what}: fixed to its fit"));
            assert_geom_near(got, want, &what);
        }
    }
    // A move and an even scale are what a refit gives: the gradient stays fitted.
    for effects in [vec![t(json!({"moveH": 30.0}))], vec![t(json!({"scaleH": 150.0, "scaleV": 150.0})), offset]] {
        for own in [false, true] {
            assert_eq!(baked(linear, &effects, own), None, "{effects:?}, own {own}");
        }
    }
    // A stroke's gradient is fixed to its fit on the box grown by half its weight (4 pt), -2..102,
    // with Scale Strokes & Effects off or on.
    let stroked = |effects: &[Effect], own: bool| {
        let mut ap = Appearance::basic(Paint::None, fitted(linear), 4.0);
        let Some(stroke) = ap.items.iter_mut().find(|i| matches!(i, AppearanceItem::Stroke(_))) else { panic!("a stroke") };
        if own {
            *stroke.effects_mut() = effects.to_vec();
        }
        let mut n = Node::path(NodeId(50), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), ap);
        if !own {
            n.appearance.effects = effects.to_vec();
        }
        let d = bake_document(&doc_with(n)).unwrap();
        let mut found = vec![];
        d.node(NodeId(50)).unwrap().walk(&mut |c: &Node| {
            for item in &c.appearance.items {
                if let AppearanceItem::Stroke(s) = item
                    && let Paint::Gradient(g) = &s.paint
                {
                    found.push(g.geom);
                }
            }
        });
        assert_eq!(found.len(), 1, "{effects:?}, own {own}");
        found[0]
    };
    for strokes in [false, true] {
        for own in [false, true] {
            let what = format!("stroke, strokes {strokes}, own {own}");
            let got = stroked(&[t(json!({"rotate": 90.0, "strokes": strokes}))], own).unwrap_or_else(|| panic!("{what}: fixed to its fit"));
            assert_geom_near(got, geom((50.0, 102.0), (50.0, -2.0)), &what);
        }
    }
}

/// A Transform effect that scales the geometry to nothing across leaves a fitted gradient fitted:
/// mapping it with the effect would flatten it to one color.
#[test]
fn a_transform_effect_that_scales_to_nothing_leaves_a_fitted_gradient_fitted() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let fitted = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    // With Scale Strokes & Effects or Transform Patterns on, and for each copy, as without them.
    for (options, strokes) in [
        (json!({}), 1),
        (json!({"strokes": true}), 1),
        (json!({"patterns": true}), 1),
        (json!({"copies": 2}), 3),
        (json!({"strokes": true, "copies": 2}), 3),
        (json!({"patterns": true, "copies": 2}), 3),
    ] {
        let mut n = Node::path(NodeId(50), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(Paint::None, fitted.clone(), 4.0));
        let mut p = json!({"scaleH": 0.0, "rotate": 30.0});
        if let (Some(p), Some(o)) = (p.as_object_mut(), options.as_object()) {
            p.extend(o.clone());
        }
        n.appearance.effects = vec![fx("distort.transform", p)];
        let d = bake_document(&doc_with(n)).unwrap();
        let mut found = vec![];
        d.node(NodeId(50)).unwrap().walk(&mut |c: &Node| {
            for item in &c.appearance.items {
                if let AppearanceItem::Stroke(s) = item
                    && let Paint::Gradient(g) = &s.paint
                {
                    found.push(g.geom);
                }
            }
        });
        assert_eq!(found, vec![None; strokes], "{options}");
    }
}

#[test]
fn baked_warps_move_placed_gradients_from_the_bounds_to_the_warped_bounds() {
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let ramp = |kind| GradientPaint::new(Gradient::new(kind, stops.clone()));
    // A ramp across the square and one down it, so both axes of the box map show.
    let across = GradientGeom { start: Point::new(20.0, 30.0), end: Point::new(80.0, 30.0), aspect: 1.0, focal: None };
    let down = GradientGeom { start: Point::new(60.0, 10.0), end: Point::new(60.0, 75.0), aspect: 1.0, focal: None };
    let placed = |geom| Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..ramp(GradientKind::Linear) }));
    let fitted = Paint::Gradient(Box::new(ramp(GradientKind::Linear)));
    let square = Rect::new(0.0, 0.0, 100.0, 100.0);
    let baked = |fill: &Paint, e: Effect| {
        let mut n = Node::path(NodeId(50), shapes::rectangle(square), Appearance::basic(fill.clone(), Paint::None, 0.0));
        n.appearance.effects.push(e);
        let d = bake_document(&doc_with(n)).unwrap();
        let m = d.node(NodeId(50)).unwrap();
        match m.appearance.fill_paint() {
            Paint::Gradient(g) => (m.geometric_bounds().unwrap(), (*g).clone()),
            p => panic!("a gradient: {p:?}"),
        }
    };
    // Where the box map from the square to `to` takes `p`.
    let follow = |p: Point, to: Rect| Point::new(to.x0 + p.x / 100.0 * to.width(), to.y0 + p.y / 100.0 * to.height());
    let styles = [
        "arc",
        "arcLower",
        "arcUpper",
        "arch",
        "bulge",
        "shellLower",
        "shellUpper",
        "flag",
        "wave",
        "fish",
        "rise",
        "fisheye",
        "inflate",
        "squeeze",
        "twist",
    ];
    // The square's warped bounds, from `warp_point` on 401 points along each side: the square's
    // corners are (-1, -1) and (1, 1) in the warp's box coordinates, and a vertical warp swaps
    // the axes.
    let warped_bounds = |style: &str, p: &serde_json::Value| {
        let Some(style) = crate::WarpStyle::from_id(style) else { panic!("warp.{style}: a style") };
        let share = |key: &str, default: f64| p.get(key).and_then(serde_json::Value::as_f64).unwrap_or(default) / 100.0;
        let vertical = p.get("orientation").and_then(serde_json::Value::as_str) == Some("vertical");
        let (bend, dh, dv) = (share("bend", 50.0), share("horizontal", 0.0), share("vertical", 0.0));
        let mut r: Option<Rect> = None;
        for k in 0..=400 {
            let s = f64::from(k) / 200.0 - 1.0;
            for (x, y) in [(s, -1.0), (s, 1.0), (-1.0, s), (1.0, s)] {
                let (x2, y2) = if vertical {
                    let (a, b) = crate::warp_point(style, bend, dh, dv, 1.0, y, x);
                    (b, a)
                } else {
                    crate::warp_point(style, bend, dh, dv, 1.0, x, y)
                };
                let q = Point::new(50.0 + x2 * 50.0, 50.0 + y2 * 50.0);
                r = Some(r.map_or(Rect::from_points(q, q), |r| r.union_pt(q)));
            }
        }
        r.unwrap_or(square)
    };
    let near =
        |a: Rect, b: Rect, tol: f64| (a.x0 - b.x0).abs() < tol && (a.y0 - b.y0).abs() < tol && (a.x1 - b.x1).abs() < tol && (a.y1 - b.y1).abs() < tol;
    let mut moved = 0;
    for style in styles {
        for params in
            [json!({"bend": 30.0}), json!({"bend": -40.0, "orientation": "vertical"}), json!({"bend": 20.0, "horizontal": 30.0, "vertical": -20.0})]
        {
            // A warp that bends the square's sides inward keeps its bounds (within 0.5 pt), and the
            // gradient stays with them.
            let expected = warped_bounds(style, &params);
            let moves = !near(expected, square, 0.5);
            moved += usize::from(moves);
            for linear in [across, down] {
                let what = format!("warp.{style} {params} {linear:?}");
                let (b, g) = baked(&placed(linear), fx(&format!("warp.{style}"), params.clone()));
                assert!(near(b, expected, 0.1), "{what}: bounds {b:?}, want {expected:?}");
                let geom = g.geom.unwrap();
                let shifted = geom.start.distance(linear.start).max(geom.end.distance(linear.end));
                assert_eq!(shifted > 0.1, moves, "{what}: the gradient moves {shifted} with bounds {b:?}");
                let want = GradientGeom { start: follow(linear.start, b), end: follow(linear.end, b), ..linear };
                assert_geom_near(geom, want, &what);
            }
            let what = format!("warp.{style} {params}");
            // A fitted gradient stays fitted, and fits the warped outline.
            assert_eq!(baked(&fitted, fx(&format!("warp.{style}"), params)).1.geom, None, "{what}");
        }
    }
    assert_eq!(moved, 39, "the warps that move the bounds, of 45");
    // With no bend and no distortion the gradient stays where it is.
    let (_, g) = baked(&placed(across), fx("warp.arc", json!({"bend": 0.0})));
    assert_geom_near(g.geom.unwrap(), across, "no bend");
}

/// A warp with no distortion and no bend (or a bend Arc takes as none) leaves a placed gradient
/// exactly where it was, even where warping the outline moves its bounds by a rounding error.
#[test]
fn a_warp_with_no_bend_leaves_a_placed_gradient_exactly_in_place() {
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let geom = GradientGeom { start: Point::new(13.7, 31.3), end: Point::new(91.1, 47.9), aspect: 1.0, focal: None };
    let placed = Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..GradientPaint::new(Gradient::new(GradientKind::Linear, stops)) }));
    let mut drift = 0;
    let cases = crate::WARP_STYLES.map(|(s, _)| (s, 0.0));
    for (k, (style, bend)) in cases.into_iter().chain([("arc", 1e-5), ("arc", -1e-5)]).enumerate() {
        let k = k as f64;
        let oval = Rect::new(10.1 + k * 0.37, 20.3 - k * 1.13, 97.7 + k * 3.31, 71.9 + k * 0.71);
        let mut n = Node::path(NodeId(50), shapes::ellipse(oval), Appearance::basic(placed.clone(), Paint::None, 0.0));
        n.appearance.effects.push(fx(&format!("warp.{style}"), json!({ "bend": bend })));
        let d = bake_document(&doc_with(n)).unwrap();
        let m = d.node(NodeId(50)).unwrap();
        drift += usize::from(m.geometric_bounds() != shapes::ellipse(oval).bounds());
        let Paint::Gradient(g) = m.appearance.fill_paint() else { panic!("warp.{style} {bend}: a gradient") };
        assert_eq!(g.geom, Some(geom), "warp.{style} {bend}");
    }
    assert!(drift > 0, "the warped outlines' bounds move by a rounding error");
    // Another style with as small a bend still moves the outline, and the gradient follows it.
    let mut n = Node::path(NodeId(50), shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(placed, Paint::None, 0.0));
    n.appearance.effects.push(fx("warp.rise", json!({"bend": 1e-5})));
    let d = bake_document(&doc_with(n)).unwrap();
    let Paint::Gradient(g) = d.node(NodeId(50)).unwrap().appearance.fill_paint() else { panic!("warp.rise: a gradient") };
    assert_ne!(g.geom, Some(geom), "warp.rise 1e-5");
}

/// A Warp effect on a fill or a stroke itself moves and scales its placed gradient from the
/// path's bounds before the warp to its bounds after it (a stroke: its stroke-inflated bounds).
#[test]
fn a_fills_and_a_strokes_own_warp_move_its_placed_gradient_with_the_bounds() {
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let ramp = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    let geom = GradientGeom { start: Point::new(20.0, 60.0), end: Point::new(80.0, 60.0), aspect: 1.0, focal: None };
    let placed = Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..ramp }));
    let square = Rect::new(0.0, 0.0, 100.0, 100.0);
    let width = 4.0;
    // Where the box map from `from` to `to` takes `p`.
    let follow = |p: Point, from: Rect, to: Rect| {
        Point::new(to.x0 + (p.x - from.x0) / from.width() * to.width(), to.y0 + (p.y - from.y0) / from.height() * to.height())
    };
    let pad = |r: Rect| r.inflate(width / 2.0, width / 2.0);
    for style in ["arc", "rise", "inflate"] {
        for stroke in [false, true] {
            let what = format!("warp.{style} on the {}", if stroke { "stroke" } else { "fill" });
            let mut ap =
                if stroke { Appearance::basic(Paint::None, placed.clone(), width) } else { Appearance::basic(placed.clone(), Paint::None, 0.0) };
            let Some(item) = ap.items.iter_mut().find(|i| matches!(i, AppearanceItem::Stroke(_)) == stroke) else { panic!("{what}: the item") };
            item.effects_mut().push(fx(&format!("warp.{style}"), json!({"bend": 40.0})));
            let n = Node::path(NodeId(50), shapes::rectangle(square), ap);
            let d = bake_document(&doc_with(n)).unwrap();
            let mut found = vec![];
            d.node(NodeId(50)).unwrap().walk(&mut |c: &Node| {
                for item in &c.appearance.items {
                    if let Paint::Gradient(g) = item.paint() {
                        found.push((c.geometric_bounds().unwrap(), g.geom.unwrap()));
                    }
                }
            });
            assert!(!found.is_empty(), "{what}: the gradient is kept");
            for (b, g) in found {
                assert_ne!(b, square, "{what}: the warp changes the bounds");
                let (from, to) = if stroke { (pad(square), pad(b)) } else { (square, b) };
                let want = GradientGeom { start: follow(geom.start, from, to), end: follow(geom.end, from, to), ..geom };
                assert_geom_near(g, want, &what);
            }
        }
    }
}

#[test]
fn item_effects_split_into_one_path_per_item() {
    let mut n = Node::path(NodeId(50), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
    if let AppearanceItem::Stroke(s) = &mut n.appearance.items[1] {
        s.effects.push(fx("path.offsetPath", json!({"offset": 5.0})));
    }
    let d = bake_document(&doc_with(n)).unwrap();
    let m = d.node(NodeId(50)).unwrap();
    let ch = m.children().unwrap();
    assert_eq!(ch.len(), 2);
    assert!((ch[0].geometric_bounds().unwrap().width() - 100.0).abs() < 1e-6);
    assert!((ch[1].geometric_bounds().unwrap().width() - 110.0).abs() < 0.5);
    assert!(ch[0].id != ch[1].id && ch[0].id != NodeId(50));
}

#[test]
fn a_baked_stroke_keeps_its_raster_effects() {
    let mut n = Node::path(NodeId(50), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
    if let AppearanceItem::Stroke(s) = &mut n.appearance.items[1] {
        s.effects.push(fx("path.offsetPath", json!({"offset": 5.0})));
        s.effects.push(fx("stylize.dropShadow", json!({})));
    }
    let m = bake_appearance(None, &n).unwrap();
    let ch = m.children().unwrap();
    let Some(AppearanceItem::Fill(f)) = ch[1].appearance.items.first() else { panic!("the outline is filled") };
    assert_eq!(f.effects.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["stylize.dropShadow"]);
}

#[test]
fn expand_keeps_transparency_on_a_painted_row_with_an_input_only_svg_filter() {
    let mut n = Node::path(NodeId(50), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
    let mut doc = Document::new(100.0, 100.0);
    let fill = n.appearance.fill_mut().unwrap();
    let transparency = (0.4, vectorcraft_doc::color::BlendMode::Multiply);
    (fill.opacity, fill.blend) = transparency;
    fill.effects = vec![fx(crate::SVG_FILTER, json!({"xml": r#"<filter id="f"><feOffset dx="4"/></filter>"#}))];
    let expanded = expand_leaf(&mut doc, &n, &mut |_, _, _, _| None).unwrap();
    let [piece, _] = expanded.children().unwrap().as_slice() else { panic!("expanded fill and stroke") };
    let row = &piece.appearance.items[0];
    assert!(piece.has_default_transparency());
    assert_eq!((row.opacity(), row.blend()), transparency);
}

#[test]
fn expand_keeps_transparency_on_the_row_for_a_drawn_bitmap() {
    let mut n = Node::path(NodeId(50), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
    let mut doc = Document::new(100.0, 100.0);
    let limit = vectorcraft_doc::appearance::MAX_RASTERIZE;
    let transparency = (0.4, vectorcraft_doc::color::BlendMode::Multiply);
    for (following, drawn) in [(limit - 1, true), (limit, false)] {
        let fill = n.appearance.fill_mut().unwrap();
        (fill.opacity, fill.blend) = transparency;
        fill.effects = vec![fx("rasterize", json!({"colorModel": "bitmap", "background": "transparent"}))];
        fill.effects.extend(std::iter::repeat_n(fx("rasterize", json!({})), following));
        let expanded = expand_leaf(&mut doc, &n, &mut |_, _, _, _| None).unwrap();
        let [piece, _] = expanded.children().unwrap().as_slice() else { panic!("expanded fill and stroke") };
        let row = &piece.appearance.items[0];
        if drawn {
            assert!(piece.has_default_transparency());
            assert_eq!((row.opacity(), row.blend()), transparency);
        } else {
            // The object takes the blend mode. The opacity stays on the row, as under any Rasterize.
            assert_eq!((piece.opacity, piece.blend), (1.0, transparency.1));
            assert_eq!((row.opacity(), row.blend()), (transparency.0, Default::default()));
        }
    }
}

#[test]
fn a_baked_stroke_leaves_dither_behind() {
    // Strokes ignore dither, so the filled outline goes without it and looks as the stroke did.
    let mut n = Node::path(NodeId(50), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
    if let AppearanceItem::Stroke(s) = &mut n.appearance.items[1] {
        let mut g = vectorcraft_color::GradientPaint::new(Default::default());
        g.gradient.dither = true;
        s.paint = Paint::Gradient(Box::new(g));
    }
    let m = bake_appearance(None, &n).unwrap();
    let ch = m.children().unwrap();
    let Some(AppearanceItem::Fill(f)) = ch[1].appearance.items.first() else { panic!("the outline is filled") };
    let Paint::Gradient(g) = &f.paint else { panic!("a gradient fill") };
    assert!(!g.gradient.dither);
}

#[test]
fn a_baked_stroke_with_a_gradient_along_it_becomes_meshes_clipped_to_its_outline() {
    let mut n = Node::path(NodeId(50), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
    if let AppearanceItem::Stroke(s) = &mut n.appearance.items[1] {
        s.width = 10.0;
        s.paint = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(Default::default())));
        s.gradient_mode = vectorcraft_doc::StrokeGradientMode::Along;
        s.opacity = 0.5;
    }
    let m = bake_appearance(None, &n).unwrap();
    let ch = m.children().unwrap();
    let NodeKind::Group { children, clip: true } = &ch[1].kind else { panic!("a clip group: {:?}", ch[1].kind) };
    assert!(matches!(children[0].kind, NodeKind::Path { clipping: true, .. }));
    assert!(children.len() > 1 && children[1..].iter().all(|c| matches!(c.kind, NodeKind::Mesh(_))), "gradient meshes");
    assert_eq!(ch[1].opacity, 0.5);
    assert!(ch[1].knockout_shape, "the stroke knocks out as far as it paints");
    let Some(AppearanceItem::Stroke(s)) = n.appearance.items.get_mut(1) else { panic!("the stroke") };
    s.opacity = 1.0;
    assert!(!bake_appearance(None, &n).unwrap().children().unwrap()[1].knockout_shape, "an opaque stroke needs no setting");
}

/// Distort Appearance on the pieces of type's glyph outlines (#6644): a stroke's geometry effect
/// still bakes into its piece, but the stroke stays a stroke at its own weight; a piece with no
/// geometry effect is left as it is, its stroke on it (Distort Appearance on a path outlines it).
#[test]
fn type_pieces_bake_their_geometry_effects_and_keep_their_strokes() {
    let mut n = Node::path(NodeId(50), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
    assert!(bake_type_appearance(None, &n).is_none(), "nothing to bake");
    assert!(bake_appearance(None, &n).is_some(), "a path's stroke is outlined");
    if let AppearanceItem::Stroke(s) = &mut n.appearance.items[1] {
        s.width = 4.0;
        s.effects.push(fx("path.offsetPath", json!({"offset": 5.0})));
    }
    let m = bake_type_appearance(None, &n).unwrap();
    let ch = m.children().unwrap();
    assert_eq!(ch.len(), 2);
    let Some(AppearanceItem::Stroke(st)) = ch[1].appearance.items.first() else { panic!("still a stroke: {:?}", ch[1].appearance) };
    assert!(st.width == 4.0 && st.effects.is_empty(), "{st:?}");
    assert!((ch[1].geometric_bounds().unwrap().width() - 110.0).abs() < 0.5, "the stroke's offset is baked into its path");
    assert!((ch[0].geometric_bounds().unwrap().width() - 100.0).abs() < 1e-6, "the fill keeps the square");
}

/// A 100 pt square at the origin painted by `fill` and `stroke` (`width` pt), with the Transform
/// effect `params`.
fn transformed(fill: Paint, stroke: Paint, width: f64, params: serde_json::Value) -> Node {
    let mut n = Node::path(NodeId(50), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(fill, stroke, width));
    n.appearance.effects.push(fx("distort.transform", params));
    n
}

/// The paths under `n`, in document order.
fn baked_paths(n: &Node) -> Vec<&Node> {
    match n.children() {
        Some(ch) if !matches!(n.kind, NodeKind::Compound { .. }) => ch.iter().flat_map(|c| baked_paths(c)).collect(),
        _ => vec![n],
    }
}

fn widths(n: &Node) -> Vec<f64> {
    baked_paths(n).iter().map(|p| p.geometric_bounds().unwrap().width()).collect()
}

#[test]
fn a_baked_transform_copy_keeps_its_scaled_stroke() {
    // Distort Appearance: the 200% copy's stroke is 4 pt, as outside the envelope, so its outline
    // is 204 pt wide.
    let n = transformed(Paint::None, Paint::solid(Color::BLACK), 2.0, json!({"scaleH": 200, "scaleV": 200, "copies": 1, "strokes": true}));
    let m = bake_appearance(None, &n).unwrap();
    let w = widths(&m);
    assert_eq!(w.len(), 2, "{w:?}");
    assert!((w[1] - 102.0).abs() < 0.5 && (w[0] - 204.0).abs() < 0.5, "the original on top: {w:?}");
    assert_eq!(baked_paths(&m).len(), 2);
    assert!(baked_paths(&m).iter().all(|p| p.appearance.stroke().is_none()), "the strokes are outlined");
}

#[test]
fn review_envelope_reserves_transform_copies_before_baking() {
    use vectorcraft_doc::live::Hooks;
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};

    let render = |budget| {
        let art = transformed(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 2.0, json!({"moveH": 10, "copies": 8, "strokes": true}));
        let envelope = Node::new(
            NodeId(51),
            NodeKind::Envelope {
                content: vec![Arc::new(art)],
                kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                frame: Box::new(craft_geom::Affine::IDENTITY),
                options: EnvelopeOptions { distort_appearance: true, ..Default::default() },
                fidelity: 0.0,
                editing: false,
            },
        );
        let copies = std::cell::Cell::new(0);
        let appearance = |n: &Node| {
            let output = bake_appearance(None, n);
            if n.id == NodeId(50) && crate::has_transform_art(n) {
                copies.set(output.as_ref().map_or(0, |node| baked_paths(node).len()));
            }
            output
        };
        let mut left = budget;
        let group =
            vectorcraft_doc::live::expanded_group_charged(&envelope, Hooks { appearance: Some(&appearance), ..Default::default() }, &mut left);
        (group, left, copies.get())
    };
    let (refused, left, copies) = render(8);
    assert!(refused.is_none());
    assert_eq!(copies, 0, "the hook must stop before returning unbudgeted transform copies");
    assert!(left < 8, "work already performed is charged even when the hook refuses");
    let (placed, _, copies) = render(100);
    assert!(placed.is_some() && copies > 8, "the full transform appearance fits with enough capacity");
}

#[test]
fn a_baked_transform_copy_keeps_its_moved_pattern() {
    let paint = Paint::Pattern { pattern: "p".into(), xf: craft_geom::Affine::IDENTITY };
    let n = transformed(paint, Paint::None, 0.0, json!({"moveH": 30, "copies": 1, "patterns": true}));
    let m = bake_appearance(None, &n).unwrap();
    let xs: Vec<f64> = baked_paths(&m)
        .iter()
        .map(|p| match p.appearance.fill_paint() {
            Paint::Pattern { xf, .. } => xf.as_coeffs()[4],
            p => panic!("not a pattern: {p:?}"),
        })
        .collect();
    assert_eq!(xs, vec![30.0, 0.0], "the original on top");
}

#[test]
fn a_baked_transform_without_its_options_outlines_the_copies_together() {
    // Without Scale Strokes & Effects the copy keeps the 2 pt stroke: one outline of both squares.
    let n = transformed(Paint::None, Paint::solid(Color::BLACK), 2.0, json!({"scaleH": 200, "scaleV": 200, "copies": 1}));
    let m = bake_appearance(None, &n).unwrap();
    let w = widths(&m);
    assert_eq!(w.len(), 1, "{w:?}");
    assert!((w[0] - 202.0).abs() < 0.5, "{w:?}");
}

/// Black 24 pt "Type" with its baseline at (20, 60).
fn type_node(id: u64) -> Node {
    let style = CharStyle { size: 24.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    Node::new(NodeId(id), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 60.0), "Type", style))))
}

/// The origins of the type objects in `d`, in paint order.
fn type_origins(d: &Document) -> Vec<(f64, f64)> {
    let mut out = vec![];
    d.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            let c = t.xf.as_coeffs();
            out.push((c[4], c[5]));
        }
    });
    out
}

/// A group of the type and a 10 pt square with `effects`.
fn type_group(effects: Vec<Effect>) -> Node {
    let square = Node::path(NodeId(51), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let mut g = Node::group(NodeId(52), vec![Arc::new(type_node(50)), Arc::new(square)]);
    g.appearance.effects = effects;
    g
}

/// Baking a group that keeps its type reports a member's effect that can't be applied, once the
/// baked group is the one used.
#[test]
fn a_group_that_keeps_its_type_reports_a_members_incomplete_effect() {
    let moved = type_group(vec![fx("distort.transform", json!({"moveH": 30}))]);
    let mut failing = moved.clone();
    let square = failing.children_mut().unwrap().last_mut().unwrap();
    Arc::make_mut(square).appearance.effects.push(fx("plugin.test.effects.absent", json!({})));
    for (group, whole) in [(moved, true), (failing, false)] {
        let mut d = doc_with(group.clone());
        let baked = crate::try_whole_effects(|| bake_art(&mut d, &group));
        assert_eq!(baked.is_ok_and(|b| b.is_some()), whole);
    }
}

#[test]
fn type_moved_or_copied_by_a_groups_transform_effect_stays_type() {
    if skip_without_craft_fonts() {
        return;
    }
    for (params, origins, square) in [
        (json!({"moveH": 30}), vec![(50.0, 60.0)], Rect::new(30.0, 0.0, 40.0, 10.0)),
        (json!({"moveH": 200, "copies": 1}), vec![(20.0, 60.0), (220.0, 60.0)], Rect::new(0.0, 0.0, 210.0, 10.0)),
        (json!({"moveV": 50, "copies": 2}), vec![(20.0, 60.0), (20.0, 110.0), (20.0, 160.0)], Rect::new(0.0, 0.0, 10.0, 110.0)),
    ] {
        let g = type_group(vec![fx("distort.transform", params.clone()), fx("stylize.dropShadow", json!({}))]);
        let d = bake_document(&doc_with(g.clone())).unwrap();
        assert_eq!(type_origins(&d), origins, "{params}");
        let baked = d.node(NodeId(52)).unwrap();
        assert_eq!(baked.appearance.effects.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["stylize.dropShadow"]);
        // The square moves with the type, as one path holding its copies.
        let b = baked.children().unwrap().last().and_then(|s| s.geometric_bounds()).unwrap();
        assert!([b.x0 - square.x0, b.y0 - square.y0, b.x1 - square.x1, b.y1 - square.y1].iter().all(|v| v.abs() < 1e-9), "{params}: {b:?}");
        let mut ids = std::collections::HashSet::new();
        baked.walk(&mut |n| assert!(ids.insert(n.id), "{params}: duplicate id {}", n.id));
        // The renderer and Expand Appearance still draw it as outlines.
        let mut text = 0;
        evaluate_container(None, &g).unwrap().walk(&mut |n| text += usize::from(matches!(n.kind, NodeKind::Text(_))));
        assert_eq!(text, 0, "{params}");
    }
    // Stacked effects that only move: every copy of a copy.
    let d = bake_document(&doc_with(type_group(vec![
        fx("distort.transform", json!({"moveH": 100, "copies": 1})),
        fx("distort.transform", json!({"moveV": 100, "copies": 1})),
    ])))
    .unwrap();
    assert_eq!(type_origins(&d), [(20.0, 60.0), (120.0, 60.0), (20.0, 160.0), (120.0, 160.0)]);
}

/// The check before a group's 3D art is made finds the type that can stay type where it may be: in plain
/// groups, in live objects (a 3D effect draws only a blend as a solid) and in placed documents.
#[test]
fn type_that_can_stay_type_is_found_before_the_group_is_evaluated() {
    if skip_without_craft_fonts() {
        return;
    }
    let extruded = |mut n: Node| {
        n.appearance.effects.push(fx(crate::solids::EXTRUDE, json!({"depth": 30})));
        n
    };
    let plain = |n: Node| Node::group(NodeId(60), vec![Arc::new(n)]);
    let blend = |n: Node| Node::new(NodeId(61), NodeKind::Blend { children: vec![Arc::new(n)], spec: Default::default() });
    let clip = Node::new(NodeId(62), NodeKind::Group { children: vec![Arc::new(type_node(50))], clip: true });
    let mut moved = plain(type_node(50));
    moved.appearance.effects.push(fx("distort.transform", json!({"moveV": 5})));
    let square = Node::path(NodeId(51), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let placed = vectorcraft_doc::PlacedDocument {
        link: vectorcraft_doc::LinkInfo::new("/art/type.vectorcraft"),
        key: "type".into(),
        bounding: false,
        page_box: Default::default(),
        width: 100.0,
        height: 100.0,
        xf: Affine::IDENTITY,
        placement: Default::default(),
    };
    let moves = [merged_params("distort.transform", &json!({"moveH": 200}))];
    for (what, member, found) in [
        ("type", type_node(50), true),
        ("type with a 3D effect", extruded(type_node(50)), false),
        ("a plain group", plain(type_node(50)), true),
        ("a group with a 3D effect", extruded(plain(type_node(50))), false),
        ("a group with a geometry effect", moved, false),
        ("a clipping path", clip, false),
        ("a blend", blend(type_node(50)), true),
        ("a blend with a 3D effect", extruded(blend(type_node(50))), false),
        ("a blend of paths", blend(square), false),
        ("a Grid Repeat", grid(type_node(50)), true),
        ("a Grid Repeat with a 3D effect", extruded(grid(type_node(50))), true),
        ("a placed document", Node::new(NodeId(63), NodeKind::PlacedDocument(Box::new(placed))), true),
    ] {
        assert_eq!(may_keep_type(&plain(member), &moves), found, "{what}");
    }
}

#[test]
fn hidden_type_in_a_group_that_keeps_its_type_stays_hidden() {
    if skip_without_craft_fonts() {
        return;
    }
    let mut g = type_group(vec![fx("distort.transform", json!({"moveH": 200, "copies": 1}))]);
    let mut hidden = type_node(55);
    hidden.visible = false;
    g.children_mut().unwrap().push(Arc::new(hidden));
    let d = bake_document(&doc_with(g)).unwrap();
    assert_eq!(type_origins(&d), [(20.0, 60.0), (220.0, 60.0)]);
    assert!(!d.node(NodeId(55)).unwrap().visible);
}

#[test]
fn type_outlined_next_to_type_that_stays_type_keeps_its_look() {
    if skip_without_craft_fonts() {
        return;
    }
    let mut g = type_group(vec![fx("distort.transform", json!({"moveH": 200, "copies": 1}))]);
    let mut shadowed = type_node(55);
    shadowed.opacity = 0.5;
    shadowed.appearance.effects.push(fx("stylize.dropShadow", json!({})));
    // Type that clips a group is outlined as a plain path of the region it clips by.
    let square = Node::path(NodeId(57), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
    let clip = Node::new(NodeId(58), NodeKind::Group { children: vec![Arc::new(type_node(56)), Arc::new(square)], clip: true });
    g.children_mut().unwrap().extend([Arc::new(shadowed), Arc::new(clip)]);
    let d = bake_document(&doc_with(g)).unwrap();
    assert_eq!(type_origins(&d), [(20.0, 60.0), (220.0, 60.0)]);
    let o = d.node(NodeId(55)).unwrap();
    assert!(matches!(o.kind, NodeKind::Group { .. }) && o.opacity == 0.5, "{o:?}");
    assert_eq!(o.appearance.effects.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["stylize.dropShadow"]);
    // The outlines are copied with the type.
    let b = o.geometric_bounds().unwrap();
    assert!(b.x0 < 30.0 && b.x1 > 220.0, "{b:?}");
    let clipped = d.node(NodeId(58)).and_then(|n| n.children()).and_then(|c| c.first()).unwrap();
    assert!(matches!(clipped.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && clipped.opacity == 1.0, "{clipped:?}");
    // The region is copied with the type.
    let b = clipped.geometric_bounds().unwrap();
    assert!(b.x0 < 30.0 && b.x1 > 220.0, "{b:?}");
}

#[test]
fn type_in_a_clipping_group_with_a_fill_of_its_own_keeps_its_effect() {
    if skip_without_craft_fonts() {
        return;
    }
    let mut g = type_group(vec![fx("distort.transform", json!({"moveH": 200, "copies": 1}))]);
    // The clipping path is a group with a fill of its own, holding type with an effect of its own.
    let mut moved = type_node(60);
    moved.appearance.effects.push(fx("distort.transform", json!({"moveV": 300})));
    let mut path = Node::group(NodeId(59), vec![Arc::new(moved)]);
    path.appearance.items.push(AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK))));
    let square = Node::path(NodeId(57), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
    let clip = Node::new(NodeId(58), NodeKind::Group { children: vec![Arc::new(path), Arc::new(square)], clip: true });
    g.children_mut().unwrap().push(Arc::new(clip));
    let d = bake_document(&doc_with(g)).unwrap();
    assert_eq!(type_origins(&d), [(20.0, 60.0), (220.0, 60.0)]);
    // The type clips by its outlines moved by its own effect, as the canvas clips by them.
    let b = d.node(NodeId(59)).and_then(|n| n.geometric_bounds()).unwrap();
    assert!(b.y0 > 330.0 && b.y1 < 370.0, "{b:?}");
}

#[test]
fn export_keeps_the_image_slice_on_clipping_type_fills_and_strokes() {
    if skip_without_craft_fonts() {
        return;
    }
    let style = CharStyle {
        size: 100.0,
        fill: Paint::solid(Color::rgb(0.0, 0.0, 1.0)),
        stroke: Paint::solid(Color::BLACK),
        stroke_width: 2.0,
        ..Default::default()
    };
    let mut text = Node::new(NodeId(2), NodeKind::Text(Box::new(TextObject::point(Point::new(70.0, 80.0), "H", style))));
    let slice = SliceOptions { kind: SliceKind::Image, alt: "A blue letter H".into(), ..Default::default() };
    text.extras_mut().slice = Some(Box::new(slice.clone()));
    let art =
        Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let clip = Node::new(NodeId(5), NodeKind::Group { children: vec![Arc::new(text), Arc::new(art)], clip: true });
    let mut group = Node::group(NodeId(6), vec![Arc::new(clip)]);
    group.appearance.effects.push(fx("distort.transform", json!({"moveH": 20})));

    let d = bake_document(&doc_with(group)).unwrap();
    let parts = d.node(NodeId(5)).unwrap().children().unwrap();
    let [inner, stroke] = parts.as_slice() else { panic!("expected a clipping group and stroke art") };
    assert!(inner.clips());
    let fill = &inner.children().unwrap()[1];
    assert_eq!(fill.extras().slice.as_deref(), Some(&slice));
    assert_eq!(stroke.extras().slice.as_deref(), Some(&slice));
}

#[test]
fn baking_a_clipping_story_keeps_the_groups_paints_on_the_inner_clip() {
    use vectorcraft_text::test_fonts::{HEIGHT_FAMILY, height_font};

    vectorcraft_text::FontDb::global().add_font(height_font(true).unwrap());
    let mut d = Document::new(400.0, 400.0);
    let style =
        CharStyle { font_family: HEIGHT_FAMILY.into(), size: 30.0, stroke: Paint::solid(Color::BLACK), stroke_width: 1.0, ..Default::default() };
    let text = TextObject::point(Point::new(20.0, 60.0), "I", style);
    let mut frame = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
    frame.appearance.effects.push(fx("distort.transform", json!({"moveH": 10})));
    let mut story = Node::group(d.alloc_id(), vec![Arc::new(frame)]);
    story.extras_mut().clip_pieces = true;
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
    let mut group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(story), Arc::new(art)], clip: true });
    let fill = Paint::solid(Color::rgb(1.0, 1.0, 0.0));
    let stroke = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    group.appearance = Appearance::basic(fill.clone(), stroke.clone(), 2.0).into();

    let wrapper = clip_group_with_type_clip(&mut d, &group).unwrap();
    assert!(!wrapper.clips());
    assert!(wrapper.appearance.items.is_empty());
    let inner = wrapper.children().unwrap().iter().find(|n| n.clips()).unwrap();
    assert_eq!(inner.appearance.fill_paint(), fill);
    assert_eq!(inner.appearance.stroke_paint(), stroke);
}

/// A clip group whose clipping path's paint is taken apart becomes a plain group without its own
/// Pathfinder effect, which does not run on a clip group. Its other effects stay. A clipping layer
/// keeps the Pathfinder effect, which runs on the layer.
#[test]
fn a_clip_group_taken_apart_loses_its_own_pathfinder_effect() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    use vectorcraft_text::test_fonts::{HEIGHT_FAMILY, height_font};

    vectorcraft_text::FontDb::global().add_font(height_font(true).unwrap());
    let style =
        CharStyle { font_family: HEIGHT_FAMILY.into(), size: 30.0, stroke: Paint::solid(Color::BLACK), stroke_width: 1.0, ..Default::default() };
    let mut moved = Node::new(NodeId(20), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 60.0), "I", style))));
    let live = moved.clone();
    moved.appearance.effects.push(fx("distort.transform", json!({"moveH": 10})));
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let ramp = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let copied = transformed(Paint::None, ramp, 2.0, json!({"moveH": 30, "copies": 1}));

    let art = Node::path(NodeId(21), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
    let effects = vec![fx("pathfinder.subtract", json!({})), fx("stylize.dropShadow", json!({}))];
    let ids = |n: &Node| n.appearance.effects.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
    type Apart = fn(&mut Document, &Node) -> Option<Node>;
    let ways: [(&str, Node, Apart); _] = [
        ("baked type", moved, clip_group_with_type_clip),
        ("live type", live, |_, n| crate::separate_clipping_text_paint(n, true)),
        ("copies of a path", copied, |d, n| region_and_paint(d, n)),
    ];
    for (what, clip, apart) in ways {
        let members = vec![Arc::new(clip), Arc::new(art.clone())];
        let mut group = Node::new(NodeId(22), NodeKind::Group { children: members.clone(), clip: true });
        group.appearance.effects = effects.clone();
        let mut layer = Node::layer(NodeId(22), "Clip", vectorcraft_doc::LayerColor::Preset(0));
        *layer.children_mut().unwrap() = members;
        layer.set_clips(true);
        layer.appearance.effects = effects.clone();

        let mut d = doc_with(group.clone());
        let parted = apart(&mut d, &group).unwrap();
        assert!(!parted.clips(), "{what}: the strokes are beside the clip");
        assert_eq!(ids(&parted), ["stylize.dropShadow"], "{what}");
        let parted = apart(&mut d, &layer).unwrap();
        assert!(!parted.clips(), "{what}: the layer's strokes are beside the clip");
        assert_eq!(ids(&parted), ["pathfinder.subtract", "stylize.dropShadow"], "{what}: the layer");
    }
}

#[test]
fn clipping_type_whose_fill_has_a_geometry_effect_clips_by_its_plain_outlines() {
    if skip_without_craft_fonts() {
        return;
    }
    let near = |a: Rect, b: Rect, tol: f64| [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|v| v.abs() < tol);
    for stroke in [Paint::None, Paint::solid(Color::rgb(1.0, 0.0, 0.0))] {
        // Type that clips a square, with a Transform effect on its own fill.
        let mut t = type_node(60);
        t.appearance = Appearance::basic(Paint::solid(Color::BLACK), stroke.clone(), 1.0).into();
        for item in &mut t.appearance.items {
            if let AppearanceItem::Fill(f) = item {
                f.effects.push(fx("distort.transform", json!({"moveH": 300})));
            }
        }
        let square = Node::path(NodeId(61), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
        let clip = Node::new(NodeId(62), NodeKind::Group { children: vec![Arc::new(t.clone()), Arc::new(square)], clip: true });
        let canvas = crate::clip_outline(&t).map(|(bp, _)| bp.bounding_box()).unwrap();
        assert!(canvas.x1 < 100.0, "the canvas clips by the plain outlines: {canvas:?}");
        let d = bake_document(&doc_with(clip)).unwrap();
        let baked = d.node(NodeId(62)).unwrap();
        // With a stroke, the clip group sits in a group with the stroke over it, outside the clip.
        let group = match baked.kind {
            NodeKind::Group { clip: true, .. } => {
                assert!(stroke.is_none(), "{baked:?}");
                baked
            }
            _ => {
                let ch = baked.children().unwrap();
                assert_eq!(ch.len(), 2, "{baked:?}");
                let strokes = ch[1].appearance.items.iter().all(|i| matches!(i, AppearanceItem::Stroke(_)));
                assert!(matches!(ch[1].kind, NodeKind::Text(_)) && strokes, "the type with only its stroke: {:?}", ch[1]);
                &ch[0]
            }
        };
        let ch = group.children().unwrap();
        assert!(matches!(group.kind, NodeKind::Group { clip: true, .. }) && ch.len() == 3, "{group:?}");
        // The export clips by the outlines the canvas clips by.
        assert!(matches!(ch[0].kind, NodeKind::Path { clipping: true, .. }), "{:?}", ch[0]);
        let b = crate::clip_outline(&ch[0]).map(|(bp, _)| bp.bounding_box()).unwrap();
        assert!(near(b, canvas, 1e-6), "canvas {canvas:?}, export {b:?}");
        // The fills (the characters' and the moved one) paint behind the square, inside the clip.
        let fill = ch[1].geometric_bounds().unwrap();
        assert!((fill.x0 - canvas.x0).abs() < 1e-6 && fill.x1 > canvas.x1 + 250.0, "{fill:?}");
        assert_eq!(ch[2].id, NodeId(61));
        let mut ids = std::collections::HashSet::new();
        baked.walk(&mut |n| assert!(ids.insert(n.id), "duplicate id {}", n.id));
    }
}

#[test]
fn crop_marks_put_the_image_slice_on_the_baked_group_but_keep_it_on_the_expanded_object() {
    let mut n = Node::path(NodeId(50), shapes::rectangle(Rect::new(20.0, 20.0, 100.0, 50.0)), Appearance::default_art());
    n.appearance.effects.push(fx(crate::CROP_MARKS, json!({})));
    let slice = SliceOptions { kind: SliceKind::Image, alt: "A rectangle".into(), ..Default::default() };
    n.extras_mut().slice = Some(Box::new(slice.clone()));

    let baked = bake_document(&doc_with(n.clone())).unwrap();
    let group = baked.node(n.id).unwrap();
    assert_eq!(group.extras().slice.as_deref(), Some(&slice));
    let mut slices = 0;
    group.walk(&mut |node| slices += usize::from(node.extras().slice.is_some()));
    assert_eq!(slices, 1);

    let expanded = crop_marks_art(None, &n).unwrap();
    let [object, _] = expanded.children().unwrap().as_slice() else { panic!("expected the object and its marks") };
    assert_eq!(object.extras().slice.as_deref(), Some(&slice));
    assert!(expanded.extras().slice.is_none());
}

/// The art of an image or a symbol instance that a geometry effect reshapes has the object's
/// attributes and slice options, baked for export and expanded, and nothing in it repeats them.
#[test]
fn reshaped_images_and_instances_keep_their_attributes() {
    let image = vectorcraft_doc::ImageObject {
        key: "photo".into(),
        width: 20,
        height: 20,
        xf: Affine::translate((20.0, 20.0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let art = Node::path(NodeId(60), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art());
    for kind in [NodeKind::Image(Box::new(image)), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY }] {
        for effects in [
            vec![fx("path.offsetPath", json!({"offset": 2.0}))],
            vec![fx("stylize.dropShadow", json!({})), fx("distort.transform", json!({"moveH": 60, "copies": 2}))],
        ] {
            let mut n = Node::new(NodeId(50), kind.clone());
            n.appearance.effects = effects;
            n.edit_attrs(|a| {
                a.url = "https://example.com/mark".into();
                a.note = "keep".into();
            });
            n.extras_mut().slice = Some(Box::new(vectorcraft_doc::SliceOptions { alt: "A mark".into(), ..Default::default() }));
            let mut d = doc_with(n.clone());
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(art.clone()) });
            let baked = bake_document(&d).unwrap();
            let expanded = crate::expand_outlined(Some(&d), &n, Some(&art)).unwrap();
            for out in [baked.node(NodeId(50)).unwrap(), &expanded] {
                assert_eq!(out.extras().attrs, n.extras().attrs, "{kind:?}");
                assert_eq!(out.extras().slice, n.extras().slice, "{kind:?}");
                let (mut holders, mut slices) = (0, 0);
                out.walk(&mut |c| {
                    holders += usize::from(c.extras().attrs.is_some());
                    slices += usize::from(c.extras().slice.is_some());
                });
                assert_eq!((holders, slices), (1, 1), "{kind:?}");
            }
            // Baked for a writer, the pieces have ids of their own, and the symbol's art keeps its id.
            let written = bake_document_placing_symbols(&d, true, ALL).unwrap();
            assert_eq!(written.node(NodeId(50)).unwrap().extras().attrs, n.extras().attrs, "{kind:?}");
            assert_eq!(written.node(NodeId(50)).unwrap().extras().slice, n.extras().slice, "{kind:?}");
            let (mut ids, mut symbol_art) = (std::collections::HashSet::new(), 0);
            written.walk(|c| {
                if c.id == NodeId(60) {
                    symbol_art += 1;
                } else {
                    assert!(ids.insert(c.id), "{kind:?}: duplicate id {}", c.id);
                }
            });
            assert_eq!(symbol_art > 0, matches!(kind, NodeKind::SymbolInstance { .. }), "{kind:?}");
            // Flattening finds the image in the art by the object's id.
            if matches!(kind, NodeKind::Image(_)) && n.appearance.effects.len() == 1 {
                let mut images = vec![];
                baked.walk(|c| {
                    if matches!(c.kind, NodeKind::Image(_)) {
                        images.push(c.id);
                    }
                });
                assert_eq!(images, [NodeId(50)]);
            }
        }
    }
}

/// The copies that a Transform effect makes of a group or clip group with a shadow leave the
/// group's attributes and slice options on the group around them.
#[test]
fn a_groups_copies_leave_its_attributes_on_the_group() {
    let square = |id, look| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), look);
    for clip in [false, true] {
        let mut first = square(51, if clip { Appearance::default() } else { Appearance::default_art() });
        first.set_clipping_path(clip);
        let children = vec![Arc::new(first), Arc::new(square(52, Appearance::default_art()))];
        let mut n = Node::new(NodeId(50), NodeKind::Group { children, clip });
        n.appearance.effects = vec![fx("stylize.dropShadow", json!({})), fx("distort.transform", json!({"moveH": 60, "copies": 2}))];
        n.edit_attrs(|a| {
            a.svg_id = Some("sun".into());
            a.events = vec![("onclick".into(), "hit()".into())];
        });
        n.extras_mut().slice = Some(Box::default());
        let baked = bake_document(&doc_with(n.clone())).unwrap();
        let out = baked.node(NodeId(50)).unwrap();
        assert_eq!(out.children().unwrap().len(), 3, "clip {clip}: the original and two copies");
        assert_eq!((&out.extras().attrs, &out.extras().slice), (&n.extras().attrs, &n.extras().slice), "clip {clip}");
        let (mut attrs, mut slices) = (0, 0);
        out.walk(&mut |c| {
            attrs += usize::from(c.extras().attrs.is_some());
            slices += usize::from(c.extras().slice.is_some());
        });
        assert_eq!((attrs, slices), (1, 1), "clip {clip}");
    }
}

/// Type, a path and an image in a group whose Transform effect copies each of them in its place leave
/// their attributes and slice options on the group of their copies.
#[test]
fn members_copied_in_their_place_leave_their_attributes_on_the_group_of_copies() {
    if skip_without_craft_fonts() {
        return;
    }
    let mut path = Node::path(NodeId(52), shapes::rectangle(Rect::new(0.0, 100.0, 20.0, 120.0)), Appearance::default_art());
    // Two fills paint the copies apart, so each copy is an object.
    let fill = path.appearance.items[0].clone();
    path.appearance.items.push(fill);
    let image = vectorcraft_doc::ImageObject {
        key: "photo".into(),
        width: 20,
        height: 20,
        xf: Affine::translate((20.0, 150.0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut members = [type_node(51), path, Node::new(NodeId(53), NodeKind::Image(Box::new(image)))];
    for n in &mut members {
        let id = n.id;
        n.edit_attrs(|a| a.svg_id = Some(format!("member{}", id.0)));
        n.extras_mut().slice = Some(Box::default());
    }
    let mut g = Node::group(NodeId(50), members.into_iter().map(Arc::new).collect());
    g.appearance.effects = vec![fx("distort.transform", json!({"moveH": 200, "copies": 1}))];
    let baked = bake_document(&doc_with(g)).unwrap();
    for id in [51, 52, 53] {
        let member = baked.node(NodeId(id)).unwrap();
        assert!(matches!(member.kind, NodeKind::Group { .. }), "{id}: {member:?}");
        assert_eq!(member.children().unwrap().len(), 2, "{id}: the original and its copy");
        let (mut attrs, mut slices) = (vec![], vec![]);
        member.walk(&mut |c| {
            attrs.extend(c.extras().attrs.as_ref().and_then(|a| a.svg_id.clone()));
            slices.extend(c.extras().slice.is_some().then_some(c.id));
        });
        assert_eq!((attrs, slices), (vec![format!("member{id}")], vec![NodeId(id)]));
    }
}

/// The fills and strokes that Expand Appearance makes objects of leave the path's slice options on
/// their group.
#[test]
fn expanded_fills_and_strokes_leave_the_slice_on_their_group() {
    let mut n = Node::path(NodeId(50), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art());
    n.extras_mut().slice = Some(Box::default());
    let mut d = doc_with(n.clone());
    let out = expand_leaf(&mut d, &n, &mut |_: &mut Document, _: &PathData, _: FillRule, _: &StrokeLayer| None).unwrap();
    assert_eq!(out.children().unwrap().len(), 2, "the fill and the stroke");
    let mut holders = vec![];
    out.walk(&mut |c| holders.extend(c.extras().slice.is_some().then_some(c.id)));
    assert_eq!(holders, [NodeId(50)]);
}

/// A placement limit takes the copies that a fill's Transform effect makes of a path, and the brush art
/// of a stroke, when Expand Appearance makes objects of them: with room for one object less, there is
/// no art.
#[test]
fn expanded_fills_and_strokes_take_their_objects_from_a_placement_limit() {
    let mut copied = Node::path(NodeId(50), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art());
    copied.appearance.items.retain(|i| i.is_fill());
    let mut brushed = copied.clone();
    copied.appearance.fill_mut().unwrap().effects = vec![fx("distort.transform", json!({"moveH": 30, "copies": 9}))];
    let stroke = StrokeLayer { brush: Some("brush".into()), ..StrokeLayer::new(Paint::solid(Color::BLACK), 1.0) };
    brushed.appearance.items = vec![AppearanceItem::Stroke(stroke)];

    let mut d = doc_with(brushed.clone());
    let mut called = false;
    let mut brush = |_: &mut Document, _: &PathData, _: FillRule, _: &StrokeLayer| {
        called = true;
        None
    };
    let mut left = 0;
    let made = vectorcraft_doc::live::with_placement_work(&mut left, || {
        assert!(expand_leaf(&mut d, &brushed, &mut brush).is_none());
        ((), 0)
    });
    assert!(made.is_none());
    assert!(!called);

    let square = brushed.clone();
    // A compound path of ten squares, and a brush that paints a group of two.
    for (n, objects) in [(copied, 11), (brushed, 3)] {
        for (room, fits) in [(objects, true), (objects - 1, false)] {
            let mut d = doc_with(n.clone());
            let mut left = room;
            let made = vectorcraft_doc::live::with_placement_work(&mut left, || {
                let mut brush = |_: &mut Document, _: &PathData, _: FillRule, _: &StrokeLayer| {
                    Some(Node::group(NodeId(60), vec![Arc::new(square.clone()), Arc::new(square.clone())]))
                };
                (expand_leaf(&mut d, &n, &mut brush), 0)
            });
            let art = made.and_then(|(art, _)| art);
            assert_eq!(art.map(|art| art.count()), fits.then_some(objects), "room for {room}");
        }
    }
}

#[test]
fn type_with_its_own_transform_effect_copies_stays_type() {
    if skip_without_craft_fonts() {
        return;
    }
    let mut n = type_node(50);
    n.opacity = 0.5;
    n.appearance.effects = vec![fx("distort.transform", json!({"moveV": 50, "copies": 2})), fx("stylize.dropShadow", json!({}))];
    let d = bake_document(&doc_with(n)).unwrap();
    assert_eq!(type_origins(&d), [(20.0, 60.0), (20.0, 110.0), (20.0, 160.0)]);
    // One group keeps the object's transparency and its other effects; the copies are plain.
    let g = d.node(NodeId(50)).unwrap();
    assert!(matches!(g.kind, NodeKind::Group { .. }) && g.opacity == 0.5);
    assert_eq!(g.appearance.effects.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["stylize.dropShadow"]);
    for c in g.children().unwrap() {
        assert!(c.opacity == 1.0 && c.appearance.effects.is_empty() && c.id != g.id, "{c:?}");
    }
    // Hidden type stays hidden.
    let mut n = type_node(50);
    n.visible = false;
    n.appearance.effects = vec![fx("distort.transform", json!({"moveV": 50, "copies": 1}))];
    let d = bake_document(&doc_with(n)).unwrap();
    assert_eq!(type_origins(&d).len(), 2);
    assert!(!d.node(NodeId(50)).unwrap().visible);
}

/// Type whose copies carry Crop Marks alone stays type in each place, with the marks where the canvas
/// draws them. It is outlined when the marks of one copy reach those of another, when each copy
/// carries a shadow as well, on the object or on a member of the group or its fill, and in a clip
/// group.
#[test]
fn type_whose_copies_carry_crop_marks_stays_type() {
    if skip_without_craft_fonts() {
        return;
    }
    let boxes = |n: &Node| {
        let mut out = vec![];
        n.walk(&mut |m| {
            if m.name.as_deref() == Some(vectorcraft_doc::marks::TrimMarks::GROUP_NAME) {
                out.extend(m.geometric_bounds());
            }
        });
        out
    };
    let marked = |more: Vec<Effect>, moved: f64| {
        [vec![fx("cropMarks", json!({}))], more, vec![fx("distort.transform", json!({"moveV": moved, "copies": 1}))]].concat()
    };
    let shadow = || vec![fx("stylize.dropShadow", json!({}))];
    // An effect whose filter was deleted from the document paints nothing.
    let deleted = || vec![fx("svg.filter", json!({"xml": ""}))];
    let mut clipping = type_group(marked(vec![], 200.0));
    clipping.children_mut().unwrap().reverse();
    clipping.set_clips(true);
    let own = |effects: Vec<Effect>| {
        let mut n = type_node(50);
        n.appearance.effects = effects;
        n
    };
    // The square's shadow, on it or on its fill, falls over the marks of the copy below.
    let far = fx("stylize.dropShadow", json!({"x": 0, "y": 200, "blur": 0}));
    let with_square = |change: &dyn Fn(&mut Node)| {
        let mut n = type_group(marked(vec![], 200.0));
        change(Arc::make_mut(n.children_mut().unwrap().last_mut().unwrap()));
        n
    };
    let member = with_square(&|square| square.appearance.effects.push(far.clone()));
    let member_fill = with_square(&|square| square.appearance.items[0].effects_mut().push(far.clone()));
    for (case, n, stays) in [
        ("a group with a member's shadow", member, false),
        ("a group with the shadow of a member's fill", member_fill, false),
        ("type", own(marked(vec![], 200.0)), true),
        ("a group", type_group(marked(vec![], 200.0)), true),
        ("type, marks that meet", own(marked(vec![], 50.0)), false),
        ("a group, marks that meet", type_group(marked(vec![], 50.0)), false),
        ("type with a shadow", own(marked(shadow(), 200.0)), false),
        ("a group with a shadow", type_group(marked(shadow(), 200.0)), false),
        ("type with a deleted SVG filter", own(marked(deleted(), 200.0)), true),
        ("a group with a deleted SVG filter", type_group(marked(deleted(), 200.0)), true),
        ("a clip group", clipping, false),
    ] {
        let d = doc_with(n.clone());
        let canvas = if n.children().is_some() { evaluate_container(Some(&d), &n) } else { reshape(Some(&d), &n, None) };
        let want = boxes(&canvas.unwrap());
        // Baked for a writer, all pieces have ids of their own. Other bakes may leave the object's id on
        // the pieces of type that is outlined by itself.
        let shares_id = !stays && n.children().is_none();
        for (baked, unique) in [(bake_document(&d).unwrap(), !shares_id), (bake_document_placing_symbols(&d, true, ALL).unwrap(), true)] {
            assert_eq!(type_origins(&baked), if stays { vec![(20.0, 60.0), (20.0, 260.0)] } else { vec![] }, "{case}");
            let art = baked.node(n.id).unwrap();
            let drawn = boxes(art);
            assert_eq!((drawn.len(), want.len()), (2, 2), "{case}");
            for (a, b) in drawn.iter().zip(&want) {
                assert!((a.x0 - b.x0).abs() < 1e-6 && (a.y0 - b.y0).abs() < 1e-6, "{case}: {a:?}, not {b:?}");
                assert!((a.x1 - b.x1).abs() < 1e-6 && (a.y1 - b.y1).abs() < 1e-6, "{case}: {a:?}, not {b:?}");
            }
            let mut ids = std::collections::HashSet::new();
            art.walk(&mut |m| {
                assert!(ids.insert(m.id) || (!unique && m.id == n.id), "{case}: duplicate id {}", m.id);
                assert!(!has_crop_marks(m), "{case}: no Crop Marks effect is left");
            });
        }
    }
}

#[test]
fn type_under_other_geometry_effects_is_still_outlined() {
    for effects in [
        vec![fx("distort.transform", json!({"moveH": 30, "random": true}))],
        vec![fx("distort.transform", json!({"moveH": 30, "scaleH": 50}))],
        vec![fx("distort.transform", json!({"moveH": 30, "rotate": 10, "copies": 1}))],
        vec![fx("distort.transform", json!({"moveH": 30, "reflectX": true}))],
        vec![fx("distort.transform", json!({"moveH": 30})), fx("distort.roughen", json!({"size": 4}))],
        // Copies that would reach past the effect's limit, which stops them early.
        vec![fx("distort.transform", json!({"moveH": 1.0e7, "copies": 1000}))],
        // Copies that overlap, or land on each other.
        vec![fx("distort.transform", json!({"moveH": 5, "copies": 1}))],
        vec![fx("distort.transform", json!({"moveH": 100, "copies": 1})), fx("distort.transform", json!({"moveH": -100, "copies": 1}))],
    ] {
        let mut own = type_node(50);
        own.appearance.effects = effects.clone();
        for n in [type_group(effects.clone()), own] {
            let d = bake_document(&doc_with(n)).unwrap();
            assert!(type_origins(&d).is_empty(), "{effects:?}");
        }
    }
}

#[test]
fn type_whose_copies_paint_over_each_other_is_still_outlined() {
    if skip_without_craft_fonts() {
        return;
    }
    let moves = vec![fx("distort.transform", json!({"moveV": 40, "copies": 1}))];
    assert_eq!(type_origins(&bake_document(&doc_with(type_group(moves.clone()))).unwrap()).len(), 2);
    // A 20 pt stroke on the characters reaches the copy below.
    let mut stroked = type_node(50);
    if let NodeKind::Text(t) = &mut stroked.kind {
        t.runs[0].style.stroke = Paint::solid(Color::BLACK);
        t.runs[0].style.stroke_width = 20.0;
    }
    let mut g = type_group(moves);
    g.children_mut().unwrap()[0] = Arc::new(stroked);
    assert!(type_origins(&bake_document(&doc_with(g)).unwrap()).is_empty());
}

#[test]
fn type_with_a_look_of_its_own_in_a_moved_group_is_still_outlined() {
    if skip_without_craft_fonts() {
        return;
    }
    let moves = vec![fx("distort.transform", json!({"moveV": 40, "copies": 1}))];
    let mut translucent = type_node(50);
    translucent.opacity = 0.5;
    let mut underlined = type_node(50);
    if let NodeKind::Text(t) = &mut underlined.kind {
        t.runs[0].style.underline = true;
    }
    let mut shadowed = type_node(50);
    shadowed.appearance.effects.push(fx("stylize.dropShadow", json!({})));
    let mut gradient = type_node(50);
    if let NodeKind::Text(t) = &mut gradient.kind {
        t.runs[0].style.fill = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default())));
    }
    let mut reshaped = type_node(50);
    let mut fill = FillLayer::new(Paint::solid(Color::BLACK));
    fill.effects.push(fx("path.offsetPath", json!({"offset": 2})));
    reshaped.appearance.items.push(AppearanceItem::Fill(fill));
    // A stroke of the type object's own (beyond its characters').
    let mut stroked = type_node(50);
    stroked.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 1.0)));
    // Character strokes scale with type scaled by its transform, where the outlines keep theirs.
    let mut scaled = type_node(50);
    if let NodeKind::Text(t) = &mut scaled.kind {
        t.runs[0].style.stroke = Paint::solid(Color::BLACK);
        t.runs[0].style.stroke_width = 1.0;
        t.xf *= Affine::scale(2.0);
    }
    let mut turned = scaled.clone();
    if let NodeKind::Text(t) = &mut turned.kind {
        t.xf = Affine::translate((20.0, 60.0)) * Affine::rotate(0.5);
    }
    let far = vec![fx("distort.transform", json!({"moveH": 300, "copies": 1}))];
    for (t, kept) in [(turned, 2), (scaled, 0)] {
        let mut g = type_group(far.clone());
        g.children_mut().unwrap()[0] = Arc::new(t);
        assert_eq!(type_origins(&bake_document(&doc_with(g)).unwrap()).len(), kept);
    }
    for t in [translucent, underlined, shadowed, gradient, reshaped, stroked] {
        let mut g = type_group(moves.clone());
        g.children_mut().unwrap()[0] = Arc::new(t);
        assert!(type_origins(&bake_document(&doc_with(g)).unwrap()).is_empty());
    }
}

#[test]
fn type_in_a_moved_group_with_a_fill_of_its_own_is_still_outlined() {
    let moves = vec![fx("distort.transform", json!({"moveV": 100, "copies": 1}))];
    let fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)));
    let mut g = type_group(moves.clone());
    g.appearance.items.push(fill.clone());
    assert!(type_origins(&bake_document(&doc_with(g)).unwrap()).is_empty());
    // A group with a fill of its own inside the moved group.
    let mut inner = type_group(vec![]);
    inner.id = NodeId(53);
    inner.appearance.items.push(fill);
    let mut outer = Node::group(NodeId(54), vec![Arc::new(inner)]);
    outer.appearance.effects = moves;
    assert!(type_origins(&bake_document(&doc_with(outer)).unwrap()).is_empty());
}

/// A path in a group with a fill of its own that holds type keeps the place of its image, beside type that
/// stays type in a group that a Transform effect moves or copies.
#[test]
fn an_image_in_a_painted_group_beside_type_that_stays_type_keeps_its_place() {
    if skip_without_craft_fonts() {
        return;
    }
    for copies in [0, 1] {
        let fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)));
        let mut turned = Node::path(NodeId(55), shapes::rectangle(Rect::new(100.0, 100.0, 140.0, 120.0)), Appearance::default());
        turned.appearance.items = vec![fill.clone()];
        turned.appearance.effects = vec![fx(crate::RASTERIZE, json!({})), fx("distort.transform", json!({"rotate": 30}))];
        let mut painted = Node::group(NodeId(53), vec![Arc::new(type_node(54)), Arc::new(turned)]);
        painted.appearance.items.push(fill);
        let mut g = type_group(vec![fx("distort.transform", json!({"moveH": 300, "copies": copies}))]);
        g.children_mut().unwrap().push(Arc::new(painted));
        let art = drawn_container_before_raster(&doc_with(g.clone()), &g).unwrap();
        let (mut kept, mut images) = (0, vec![]);
        art.walk(&mut |n| {
            kept += usize::from(matches!(n.kind, NodeKind::Text(_)));
            if n.appearance.effects.iter().any(|e| e.id == crate::RASTERIZE) {
                images.push((n.id, n.appearance.effects.iter().map(|e| e.id.clone()).collect::<Vec<_>>()));
            }
        });
        let made = copies + 1;
        assert_eq!(kept, made, "the type that stays type, {copies} copies");
        let image = (NodeId(55), vec![crate::RASTERIZE.to_string(), "distort.transform".to_string()]);
        assert_eq!(images, vec![image; made], "{copies} copies");
    }
}

/// Stroked type in a group with a fill of its own, beside type that stays type in a group that a Transform
/// effect moves or copies, has its fill and the own fill on the contours of the font and its stroke on the
/// outside of the letters.
#[test]
fn a_painted_group_beside_type_that_stays_type_keeps_the_contours_of_its_type() {
    fn contours(n: &Node, out: &mut Vec<usize>) {
        match crate::reshape::leaf_geometry(n) {
            Some((path, _)) => out.push(path.subpaths.len()),
            None => n.children().into_iter().flatten().for_each(|c| contours(c, out)),
        }
    }
    if skip_without_craft_fonts() {
        return;
    }
    let style = CharStyle {
        size: 100.0,
        fill: Paint::solid(Color::BLACK),
        stroke: Paint::solid(Color::rgb(1.0, 0.0, 0.0)),
        stroke_width: 4.0,
        ..Default::default()
    };
    let crossed = vectorcraft_text::test_fonts::crossed_type(Point::new(100.0, 300.0), false, style).unwrap();
    let mut painted = Node::group(NodeId(53), vec![Arc::new(Node::new(NodeId(54), NodeKind::Text(Box::new(crossed))))]);
    painted.appearance.items.push(AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK))));
    let baked = |effect: serde_json::Value| {
        let mut g = type_group(vec![fx("distort.transform", effect)]);
        g.children_mut().unwrap().push(Arc::new(painted.clone()));
        let d = bake_document(&doc_with(g)).unwrap();
        let mut out = vec![];
        contours(&d.layers[0], &mut out);
        (type_origins(&d), out)
    };
    let (origins, out) = baked(json!({"moveH": 30}));
    assert_eq!(origins, [(50.0, 60.0)]);
    assert_eq!(out, [1, 4, 2, 4], "the square, the fill and the stroke of the type, and the own fill");
    // The copies of a path can be one path with the contours of each.
    let (origins, out) = baked(json!({"moveH": 300, "copies": 1}));
    assert_eq!(origins, [(20.0, 60.0), (320.0, 60.0)]);
    assert_eq!(out.iter().sum::<usize>(), 22, "the contours of the original and of its copy: {out:?}");
}

#[test]
fn type_in_a_moved_group_inside_a_moved_group_is_still_outlined() {
    // The inner copy lands back on the original.
    let mut inner = type_group(vec![fx("distort.transform", json!({"moveH": -200, "copies": 1}))]);
    inner.id = NodeId(53);
    let mut outer = Node::group(NodeId(54), vec![Arc::new(inner)]);
    outer.appearance.effects.push(fx("distort.transform", json!({"moveH": 200, "copies": 1})));
    assert!(type_origins(&bake_document(&doc_with(outer)).unwrap()).is_empty());
}

#[test]
fn type_whose_copies_hold_too_much_is_still_outlined() {
    if skip_without_craft_fonts() {
        return;
    }
    let spaced = |spaces: usize| {
        let mut n = type_node(50);
        if let NodeKind::Text(t) = &mut n.kind {
            t.runs[0].text = format!("a{}", " ".repeat(spaces));
        }
        Arc::new(n)
    };
    // 1001 copies of about 2,000 bytes stay type; of about 21,000 bytes each, past 20,000,000
    // bytes together, they are outlined.
    let copies = vec![fx("distort.transform", json!({"moveH": 100, "copies": 1000}))];
    for (spaces, kept) in [(1000, 1001), (20_000, 0)] {
        let mut g = type_group(copies.clone());
        g.children_mut().unwrap()[0] = spaced(spaces);
        assert_eq!(type_origins(&bake_document(&doc_with(g)).unwrap()).len(), kept, "{spaces} spaces");
    }
    // 1001 × 21 copies, past 10,000.
    let mut g = type_group(vec![
        fx("distort.transform", json!({"moveH": 100, "copies": 1000})),
        fx("distort.transform", json!({"moveV": 100, "copies": 20})),
    ]);
    g.children_mut().unwrap()[0] = spaced(0);
    assert!(type_origins(&bake_document(&doc_with(g)).unwrap()).is_empty());
}

#[test]
fn copies_are_apart_when_their_boxes_only_touch() {
    let b = Rect::new(0.0, 0.0, 10.0, 5.0);
    assert!(apart(&[Vec2::ZERO, Vec2::new(10.0, 0.0), Vec2::new(0.0, 5.0), Vec2::new(-10.0, -5.0)], b));
    assert!(!apart(&[Vec2::ZERO, Vec2::new(9.0, 4.0)], b));
    assert!(!apart(&[Vec2::new(100.0, 0.0), Vec2::new(30.0, 0.0), Vec2::new(100.0, 0.0)], b));
    assert!(!apart(&[Vec2::new(-1.0, -1.0), Vec2::new(8.5, 3.5)], b));
    // Offsets too far for the cells' range count as overlapping.
    assert!(!apart(&[Vec2::ZERO, Vec2::new(1.0e9, 0.0)], Rect::new(0.0, 0.0, 1.0e-9, 1.0)));
}

#[test]
fn type_in_a_pathfinder_group_inside_a_moved_group_is_still_outlined() {
    if skip_without_craft_fonts() {
        return;
    }
    let mut inner = type_group(vec![fx("pathfinder.add", json!({}))]);
    inner.id = NodeId(53);
    let mut outer = Node::group(NodeId(54), vec![Arc::new(inner)]);
    outer.appearance.effects.push(fx("distort.transform", json!({"moveV": 100, "copies": 1})));
    let d = bake_document(&doc_with(outer)).unwrap();
    assert!(type_origins(&d).is_empty());
    // The glyphs take part in Add: the result reaches past the 10 pt square.
    let b = d.node(NodeId(54)).and_then(|n| n.geometric_bounds()).unwrap();
    assert!(b.width() > 30.0, "{b:?}");
}

#[test]
fn type_is_copied_only_when_the_effect_makes_every_copy() {
    // A 10 pt line with `n` anchors.
    let line = |n: usize| {
        let pts: Vec<Point> = (0..n).map(|i| Point::new(i as f64 * 10.0 / n as f64, 0.0)).collect();
        PathData::new(vec![craft_geom::SubPath::polyline(&pts, false)])
    };
    let right = json!({"moveH": 10, "copies": 1000});
    let down = json!({"moveV": 10, "copies": 1});
    // 1000 copies of a path stay within 2,000,000 anchors up to 1998 anchors.
    assert_eq!(transform_offsets(std::slice::from_ref(&right), &line(1998)).map(|o| o.len()), Some(1001));
    assert!(transform_offsets(std::slice::from_ref(&right), &line(1999)).is_none());
    // A second effect copies every copy.
    assert_eq!(transform_offsets(&[right.clone(), down.clone()], &line(999)).map(|o| o.len()), Some(2002));
    assert!(transform_offsets(&[right, down], &line(1000)).is_none());
    // Copies stop before one reaches 1,000,000,000 pt from the origin.
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
    assert_eq!(transform_offsets(&[json!({"moveH": 1.0e7, "copies": 99})], &square).map(|o| o.len()), Some(100));
    assert!(transform_offsets(&[json!({"moveH": 1.0e7, "copies": 100})], &square).is_none());
    // An effect that also scales.
    assert!(transform_offsets(&[json!({"moveH": 10, "scaleH": 50})], &square).is_none());
}

#[test]
fn stacked_transform_offsets_check_reach_without_making_copies() {
    use crate::distort::{COPIES_MADE, MAX_REACH};

    let effects = [json!({"moveH": 10, "copies": 2}), json!({"moveH": 5, "moveV": 20, "copies": 1})];
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
    let expected = [Vec2::ZERO, Vec2::new(10.0, 0.0), Vec2::new(20.0, 0.0), Vec2::new(5.0, 20.0), Vec2::new(15.0, 20.0), Vec2::new(25.0, 20.0)];

    COPIES_MADE.set(0);
    assert_eq!(transform_offsets(&effects, &square).as_deref(), Some(expected.as_slice()));
    assert_eq!(COPIES_MADE.get(), 0);

    // The first effect leaves the right edge 1 pt inside the limit. The second moves it 5 pt farther.
    let near_limit = shapes::rectangle(Rect::new(MAX_REACH - 31.0, 0.0, MAX_REACH - 21.0, 10.0));
    assert!(transform_offsets(&effects[..1], &near_limit).is_some());
    assert!(transform_offsets(&effects, &near_limit).is_none());
    assert_eq!(COPIES_MADE.get(), 0);
}

/// A limit on copies stops a Transform effect before the path has more subpaths than the limit has
/// objects. Copies that are only placed stop there too.
#[test]
fn a_limit_on_copies_stops_an_effect_before_it_makes_them() {
    use crate::distort::{COPIES_MADE, transform};
    use vectorcraft_doc::live::with_placement_work_limiting_copies;

    let bounds = Rect::new(0.0, 0.0, 10.0, 10.0);
    let square = shapes::rectangle(bounds);
    for (copies, fits) in [(3, true), (4, false)] {
        let params = json!({"moveH": 20, "copies": copies});
        COPIES_MADE.set(0);
        let made = with_placement_work_limiting_copies(&mut 4, || (transform(&square, bounds, &params, 0).subpaths.len(), 0));
        assert_eq!((made, COPIES_MADE.get()), (fits.then_some((4, 0)), 3), "{copies} copies");
        let placed = with_placement_work_limiting_copies(&mut 4, || (transform_offsets(std::slice::from_ref(&params), &square).is_some(), 0));
        assert_eq!(placed, fits.then_some((true, 0)), "{copies} copies placed");
    }
}

/// The size with copies counts the points and the object of a square once for each time that its effects
/// and those of its group draw it.
#[test]
fn a_size_with_copies_multiplies_what_the_effects_draw() {
    let mut square = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
    let copying = |copies: usize| fx("distort.transform", json!({"moveH": 20, "copies": copies}));
    square.appearance.items = vec![AppearanceItem::Fill(FillLayer { effects: vec![copying(2)], ..FillLayer::new(Paint::solid(Color::BLACK)) })];
    assert_eq!(copied_size(&square), 3 * 5);
    let mut group = Node::group(NodeId(2), vec![Arc::new(square)]);
    assert_eq!(copied_size(&group), 1 + 15);
    group.appearance.effects = vec![copying(9), copying(1)];
    assert_eq!(copied_size(&group), 20 * 16);
    group.appearance.effects[0].visible = false;
    assert_eq!(copied_size(&group), 2 * 16);
}

/// A 10 pt square painted with a red to blue gradient and a Transform effect with 2 copies.
fn gradient_copies(id: u64) -> Node {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let mut n = Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(paint, Paint::None, 0.0));
    n.appearance.effects.push(fx("distort.transform", json!({"moveH": 30, "copies": 2})));
    n
}

/// The paths under `n` that paint a gradient fitted to their own 10 pt box, left to right.
fn gradient_pieces(n: &Node) -> Vec<f64> {
    let mut out = vec![];
    let mut walk = vec![n];
    while let Some(n) = walk.pop() {
        match n.children() {
            Some(ch) if !matches!(n.kind, NodeKind::Compound { .. }) => walk.extend(ch.iter().map(|c| &**c)),
            _ => {
                assert!(matches!(n.appearance.fill_paint(), Paint::Gradient(_)), "{n:?}");
                out.extend(n.geometric_bounds().map(|b| b.width()));
            }
        }
    }
    out
}

#[test]
fn exporting_a_path_with_a_transform_gives_each_copy_its_own_gradient() {
    let d = bake_document(&doc_with(gradient_copies(50))).unwrap();
    // Three squares of their own, not one path spanning all three.
    assert_eq!(gradient_pieces(d.node(NodeId(50)).unwrap()), vec![10.0; 3]);
}

/// Each copy of a compound clipping path fits its gradient by itself, and the export holds the
/// path's name, SVG id and text wrap options once.
#[test]
fn exporting_a_compound_clipping_path_gives_each_copy_its_own_gradient_and_keeps_one_identity() {
    let copies = gradient_copies(50);
    let square = Node::path(NodeId(51), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
    let mut clip = Node::new(NodeId(50), NodeKind::Compound { children: vec![Arc::new(square)], rule: FillRule::NonZero });
    clip.appearance = copies.appearance.clone();
    *clip.appearance.stroke_mut().unwrap() = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
    clip.name = Some("Frame".into());
    clip.edit_attrs(|a| a.svg_id = Some("frame".into()));
    clip.extras_mut().wrap = Some(Default::default());
    let art = Node::path(NodeId(52), shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 10.0)), Appearance::default());
    let d = doc_with(Node::new(NodeId(60), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true }));

    let baked = bake_document(&d).unwrap();
    let outer = baked.node(NodeId(60)).unwrap();
    let [inner, stroke] = outer.children().unwrap().as_slice() else { panic!("a clip group under the strokes: {outer:?}") };
    let [region, fill, _] = inner.children().unwrap().as_slice() else { panic!("the region, the fills and the art: {inner:?}") };
    assert_eq!(gradient_pieces(fill), vec![10.0; 3]);
    let across = |n: &Node| n.geometric_bounds().map(|b| (b.x0, b.x1));
    assert_eq!(across(stroke), Some((0.0, 70.0)), "the strokes paint every copy");
    assert_eq!(across(region), Some((0.0, 70.0)), "the region holds every copy");
    let (mut names, mut ids, mut wraps) = (vec![], vec![], 0);
    outer.walk(&mut |n| {
        names.extend(n.name.clone());
        ids.extend(n.extras().attrs.as_ref().and_then(|a| a.svg_id.clone()));
        wraps += usize::from(n.extras().wrap.is_some());
    });
    assert_eq!((names, ids, wraps), (vec!["Frame".to_string()], vec!["frame".to_string()], 1));
}

/// A black compound path, with id 50, of a 20 pt square at the origin and another 40 pt to its right, which
/// `change` changes.
fn two_squares(change: impl Fn(&mut Node)) -> Node {
    let square = |id, x: f64| Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 20.0, 20.0)), Appearance::default_art());
    let mut second = square(52, 40.0);
    change(&mut second);
    let children = vec![Arc::new(square(51, 0.0)), Arc::new(second)];
    let mut n = Node::new(NodeId(50), NodeKind::Compound { children, rule: FillRule::NonZero });
    n.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    n
}

/// A compound path draws the outlines of its paths as they are stored, whatever effects a path or its fill
/// has. An export holds them all, also that of a path that the effect would make a group.
#[test]
fn a_compound_path_keeps_the_outlines_of_paths_that_have_effects() {
    for (id, params) in [
        (crate::CROP_MARKS, json!({})),
        ("distort.transform", json!({"moveH": 30, "copies": 2})),
        ("threeD.rotate", json!({"rotateX": 30})),
        ("distort.zigZag", json!({"size": 5, "ridges": 4})),
    ] {
        for on_fill in [false, true] {
            let n = two_squares(|path| {
                let effects = if on_fill { path.appearance.items[0].effects_mut() } else { &mut path.appearance.effects };
                effects.push(fx(id, params.clone()));
            });
            let stored = n.stroke_path();
            let d = doc_with(n);
            let exported = bake_document(&d).unwrap_or(d);
            assert_eq!(exported.node(NodeId(50)).unwrap().stroke_path(), stored, "{id}, on a fill: {on_fill}");
        }
    }
}

/// The fill and stroke of a clipping compound path go around all its paths, one with Crop Marks included.
#[test]
fn a_clipping_compound_path_paints_the_outlines_of_paths_that_have_effects() {
    let mut clip = two_squares(|path| path.appearance.effects.push(fx(crate::CROP_MARKS, json!({}))));
    clip.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::WHITE), 2.0).into();
    let stored = clip.stroke_path();
    let art = Node::path(NodeId(53), shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 20.0)), Appearance::default_art());
    let d = doc_with(Node::new(NodeId(60), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true }));

    let baked = bake_document(&d).unwrap();
    let outer = baked.node(NodeId(60)).unwrap();
    let [inner, stroke] = outer.children().unwrap().as_slice() else { panic!("a clip group under the stroke: {outer:?}") };
    let [_, fill, _] = inner.children().unwrap().as_slice() else { panic!("the region, the fill and the art: {inner:?}") };
    assert_eq!((fill.stroke_path(), stroke.stroke_path()), (stored.clone(), stored));
}

/// A 10 × 10 square at (10, 40), with id `id`, that a Transform effect moves 100 pt right.
fn moved_square(id: u64) -> Node {
    let mut n = Node::path(NodeId(id), shapes::rectangle(Rect::new(10.0, 40.0, 20.0, 50.0)), Appearance::default_art());
    n.appearance.effects.push(fx("distort.transform", json!({"moveH": 100.0})));
    n
}

fn instance(id: u64, symbol: &str, xf: craft_geom::Affine) -> Node {
    Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf })
}

fn add_symbol(d: &mut Document, name: &str, art: Node) {
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
}

fn bounds(d: &Document, id: u64) -> Rect {
    d.node(NodeId(id)).and_then(|n| n.geometric_bounds()).unwrap_or_else(|| panic!("node {id} has bounds"))
}

fn near_rect(a: Rect, b: Rect) -> bool {
    [(a.x0, b.x0), (a.y0, b.y0), (a.x1, b.x1), (a.y1, b.y1)].iter().all(|(x, y)| (x - y).abs() < 1e-6)
}

/// Each instance draws its symbol's art with the art's effects applied where the instance places
/// it: an instance that doubles the art's size moves it the effect's 100 pt, as the canvas draws
/// it, not 200 pt. Plain baking leaves the instances and the symbols' art as they are.
#[test]
fn placing_symbols_bakes_their_art_where_each_instance_places_it() {
    use craft_geom::Affine;
    let mut d = doc_with(instance(900, "S", Affine::IDENTITY));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, instance(901, "S", Affine::translate((0.0, 100.0)) * Affine::scale(2.0))).unwrap();
    add_symbol(&mut d, "S", moved_square(800));
    assert!(bake_document(&d).is_none(), "nothing in the layers needs baking");
    let out = bake_document_placing_symbols(&d, true, ALL).unwrap();
    assert!(matches!(out.node(NodeId(900)).unwrap().kind, NodeKind::Group { .. }));
    assert!(near_rect(bounds(&out, 900), Rect::new(110.0, 40.0, 120.0, 50.0)), "{:?}", bounds(&out, 900));
    assert!(near_rect(bounds(&out, 901), Rect::new(120.0, 180.0, 140.0, 200.0)), "{:?}", bounds(&out, 901));
    assert_eq!(out.symbols[0].art.appearance.effects.len(), 1, "the symbol's art keeps its effect");
}

/// A document with an instance, id 900, of a symbol with a red square over part of a blue one. The
/// instance carries `before`, then Pathfinder › Add.
fn doc_with_united_instance(before: Vec<Effect>) -> Document {
    let mut n = instance(900, "Two", craft_geom::Affine::IDENTITY);
    n.appearance.effects = before;
    n.appearance.effects.push(fx("pathfinder.add", json!({})));
    let mut d = doc_with(n);
    let square = |id, x: f64, color| {
        let look = Appearance::basic(Paint::solid(color), Paint::None, 0.0);
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), look))
    };
    let squares = vec![square(801, 0.0, Color::rgb(0.0, 0.0, 1.0)), square(802, 5.0, Color::rgb(1.0, 0.0, 0.0))];
    add_symbol(&mut d, "Two", Node::group(NodeId(800), squares));
    d
}

/// A Pathfinder effect on a symbol instance does nothing on the canvas, and nothing once the export
/// gives the instance as its art: placed for the export, reshaped by a geometry effect, or copied
/// with its shadow by a Transform effect. The art keeps its separate colors.
#[test]
fn an_instances_pathfinder_effect_does_not_combine_its_baked_art() {
    let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    let mut d = doc_with_united_instance(vec![]);
    // Only a symbol whose art has something to bake is placed.
    Arc::make_mut(&mut d.symbols[0].art).appearance.effects.push(fx("distort.transform", json!({"moveH": 5})));
    let placed = bake_document_placing_symbols(&d, true, ALL);
    let bake = |before| bake_document(&doc_with_united_instance(before)).unwrap();
    let copies = vec![fx("stylize.dropShadow", json!({})), fx("distort.transform", json!({"moveH": 30, "copies": 1}))];
    let offset = vec![fx("path.offsetPath", json!({"offset": 1.0}))];
    for (what, d, times) in [("placed", placed.unwrap(), 1), ("reshaped", bake(offset), 1), ("copied", bake(copies), 2)] {
        assert_eq!(path_fills(&d), [blue, red].repeat(times), "{what}");
    }
}

/// Each copy that a Transform effect makes of a symbol instance carries the shadow listed before
/// it, also with a Pathfinder effect listed between the two.
#[test]
fn an_instances_copies_carry_its_shadow_past_a_pathfinder_effect() {
    let mut d = doc_with_united_instance(vec![fx("stylize.dropShadow", json!({}))]);
    let copying = fx("distort.transform", json!({"moveH": 30, "rotate": 90, "copies": 1}));
    d.node_mut(NodeId(900)).unwrap().appearance.effects.push(copying);
    let mut shadows = 0;
    bake_document(&d).unwrap().walk(|n| shadows += n.appearance.effects.iter().filter(|e| e.id == "stylize.dropShadow").count());
    assert_eq!(shadows, 2);
}

/// The art of an instance with a geometry and a Pathfinder effect, given to Pathfinder operations
/// and compound shapes, and that of an instance with a Pathfinder effect bent by an envelope, holds
/// no Pathfinder effect.
#[test]
fn an_instances_shape_art_and_bent_art_hold_no_pathfinder_effect() {
    let united = |n: &Node| {
        let mut found = false;
        n.walk(&mut |n| found |= crate::has_pathfinder(n));
        found
    };
    let d = doc_with_united_instance(vec![fx("path.offsetPath", json!({"offset": 1.0}))]);
    let hook = |n: &Node| crate::outline_object(Some(&d), n);
    let art = crate::shape_art(Some(&d), d.node(NodeId(900)).unwrap(), Some(&hook)).unwrap();
    assert!(!united(&art), "{art:?}");

    let d = doc_with_united_instance(vec![]);
    let hook = |n: &Node| crate::outline_object(Some(&d), n);
    let kind = vectorcraft_doc::live::EnvelopeKind::TopObject { path: shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 40.0)), corners: None, axes: None };
    let content = [Arc::new(d.node(NodeId(900)).unwrap().clone())];
    let bent = vectorcraft_doc::live::envelope_expand(&content, &kind, 50.0, Some(&hook));
    let mut paths = 0;
    for n in &bent {
        assert!(!united(n), "{n:?}");
        n.walk(&mut |n| paths += usize::from(matches!(n.kind, NodeKind::Path { .. })));
    }
    assert_eq!(paths, 2);
}

/// The art placed for an export of a symbol whose art's root is hidden is visible, as the canvas
/// draws it, and the symbol keeps its own art as it is.
#[test]
fn placing_symbols_shows_art_whose_root_is_hidden() {
    use craft_geom::Affine;
    let mut d = doc_with(instance(900, "S", Affine::IDENTITY));
    let mut art = moved_square(800);
    art.visible = false;
    add_symbol(&mut d, "S", art);
    let out = bake_document_placing_symbols(&d, true, ALL).unwrap();
    let mut hidden = 0;
    out.node(NodeId(900)).unwrap().walk(&mut |n| hidden += usize::from(!n.visible));
    assert!(!is_instance(&out, 900));
    assert_eq!(hidden, 0, "every object of the placed art shows");
    assert!(!out.symbols[0].art.visible, "the symbol's art keeps its root hidden");
}

/// An instance of a symbol whose art holds an instance of another symbol with effects draws that
/// art with its effects too.
#[test]
fn placing_symbols_reaches_the_art_of_nested_instances() {
    use craft_geom::Affine;
    let mut d = doc_with(instance(900, "Outer", Affine::IDENTITY));
    add_symbol(&mut d, "Inner", moved_square(800));
    add_symbol(&mut d, "Outer", Node::group(NodeId(801), vec![Arc::new(instance(802, "Inner", Affine::translate((0.0, 100.0))))]));
    let out = bake_document_placing_symbols(&d, true, ALL).unwrap();
    assert!(near_rect(bounds(&out, 900), Rect::new(110.0, 140.0, 120.0, 150.0)), "{:?}", bounds(&out, 900));
}

#[test]
fn face_readers_ignore_guide_paint() {
    let mut guide = moved_square(800);
    let mut d = doc_with(guide.clone());
    let reads = |d: &Document, n: &Node| draws_with(d, n, (false, false), &|_, ap, _| !ap.items.is_empty(), 0, &mut HashMap::new());
    assert!(reads(&d, &guide));

    let NodeKind::Path { guide: is_guide, .. } = &mut guide.kind else { panic!("the square is a path") };
    *is_guide = true;
    assert!(!reads(&d, &guide));
    add_symbol(&mut d, "Guide", guide.clone());
    let group = Node::group(NodeId(801), vec![Arc::new(guide)]);
    assert!(!reads(&d, &group));
    assert!(!reads(&d, &instance(802, "Guide", craft_geom::Affine::IDENTITY)));
}

/// A group's Outline Stroke effect reads character strokes even when only a later run has one.
#[test]
fn face_readers_find_the_stroke_of_a_later_text_run() {
    let doc = Document::new(400.0, 400.0);
    let group = |stroke| {
        let mut text = TextObject::point(Point::new(0.0, 40.0), "A", CharStyle::default());
        let style = CharStyle { stroke, stroke_width: 6.0, ..Default::default() };
        text.runs.push(vectorcraft_doc::TextRun::new("B", style));
        let text = Node::new(NodeId(800), NodeKind::Text(Box::new(text)));
        let mut group = Node::group(NodeId(801), vec![Arc::new(text)]);
        group.appearance.effects.push(fx("path.outlineStroke", json!({})));
        group
    };
    assert!(!reads_other_paint(&doc, &group(Paint::None)));
    assert!(reads_other_paint(&doc, &group(Paint::solid(Color::BLACK))));
}

#[test]
fn face_readers_count_symbol_paint_only_within_the_instance_limit() {
    let deep = instance(900, &format!("s{MAX_DEPTH}"), Affine::IDENTITY);
    let mut d = doc_with(deep.clone());
    add_symbol(&mut d, "s0", moved_square(800));
    for level in 1..=MAX_DEPTH {
        let art = instance(800 + level as u64, &format!("s{}", level - 1), Affine::IDENTITY);
        add_symbol(&mut d, &format!("s{level}"), art);
    }
    let reads = |n: &Node| draws_with(&d, n, (false, false), &|_, ap, _| !ap.items.is_empty(), 0, &mut HashMap::new());
    assert!(!reads(&deep));

    let shallower = instance(901, &format!("s{}", MAX_DEPTH - 1), Affine::IDENTITY);
    let group = Node::group(NodeId(902), vec![Arc::new(deep), Arc::new(shallower)]);
    assert!(reads(&group));
}

/// The objects that Expand Appearance leaves in `n` when a Rotate around `n` builds faces from it.
fn face_readers(d: &Document, n: &Node) -> Vec<u64> {
    face_readers_of(d, n, false)
}

/// [`face_readers`] for a 3D effect that builds solids if `solids`.
fn face_readers_of(d: &Document, n: &Node, solids: bool) -> Vec<u64> {
    let mut out = HashSet::new();
    list_face_readers(d, n, solids, &mut out);
    let mut ids: Vec<u64> = out.into_iter().map(|id| id.0).collect();
    ids.sort_unstable();
    ids
}

#[test]
fn an_effect_that_faces_leave_out_makes_its_object_a_face_reader() {
    let held = [
        "stylize.dropShadow",
        "blur.gaussian",
        "adjust.hueSaturation",
        "cropMarks",
        crate::VECTOR_BEVEL,
        crate::addons::halftone::HALFTONE,
        crate::EXTRUDE,
    ];
    for (id, expected) in held.map(|id| (id, vec![800_u64])).into_iter().chain([("path.offsetPath", vec![])]) {
        let mut n = moved_square(800);
        n.appearance.effects.push(fx(id, json!({})));
        let d = doc_with(n.clone());
        assert_eq!(face_readers(&d, &n), expected, "{id}");
        // A group whose own effect reshapes the object makes art of it, and a plain group does not.
        let mut group = Node::group(NodeId(801), vec![Arc::new(n.clone())]);
        assert_eq!(face_readers(&d, &group), expected, "{id} in a plain group");
        group.appearance.effects.push(fx("path.offsetPath", json!({"offset": 2.0})));
        let joined: Vec<u64> = expected.iter().copied().chain((!expected.is_empty()).then_some(801)).collect();
        assert_eq!(face_readers(&d, &group), joined, "{id} in a group with an effect");
        n.appearance.effects.last_mut().unwrap().visible = false;
        assert!(face_readers(&d, &n).is_empty(), "{id}, hidden");
    }
}

/// The faces take the effects of a path and none of those on its fills and strokes.
#[test]
fn an_effect_on_a_fill_makes_its_path_a_face_reader() {
    for visible in [true, false] {
        let mut n = Node::path(NodeId(800), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let effect = Effect { visible, ..fx("path.offsetPath", json!({"offset": 2.0})) };
        n.appearance.items.iter_mut().find(|i| i.is_fill()).unwrap().effects_mut().push(effect);
        let d = doc_with(n.clone());
        assert_eq!(face_readers(&d, &n), if visible { vec![800_u64] } else { vec![] }, "visible: {visible}");
    }
}

/// Expanding an instance with an effect makes art of its symbol, which has a shadow the faces leave out.
/// An instance without effects stays an instance.
#[test]
fn a_shadow_in_a_symbol_makes_an_instance_with_an_effect_a_face_reader() {
    for (shadow, moved, expected) in [(true, true, vec![802_u64]), (true, false, vec![]), (false, true, vec![])] {
        let mut art = moved_square(800);
        if shadow {
            art.appearance.effects.push(fx("stylize.dropShadow", json!({})));
        }
        let mut placed = instance(802, "Dot", Affine::IDENTITY);
        if moved {
            placed.appearance.effects.push(fx("distort.transform", json!({"moveH": 5.0})));
        }
        let mut d = doc_with(placed.clone());
        add_symbol(&mut d, "Dot", art);
        assert_eq!(face_readers(&d, &placed), expected, "shadow: {shadow}, effect: {moved}");
    }
}

/// Under a 3D effect that builds solids, a path is a face reader when expanding it makes an object of each
/// of its fills and strokes. A basic path expands only in art made of a symbol instance or a live object.
#[test]
fn a_path_that_splits_into_its_fills_and_strokes_is_a_face_reader_of_solids() {
    let path = |items: &Appearance| Node::path(NodeId(800), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), items.clone());
    let moved = || fx("distort.transform", json!({"moveH": 5.0}));
    let basic = Appearance::default_art();
    let mut two_fills = basic.clone();
    two_fills.items.insert(0, two_fills.items[0].clone());
    two_fills.items.pop();
    let mut hidden_fill = two_fills.clone();
    let AppearanceItem::Fill(lower) = &mut hidden_fill.items[0] else { panic!("a fill") };
    lower.visible = false;
    let with_effect = Appearance { effects: vec![moved()], ..basic.clone() };
    for (what, items, expected) in [
        ("two fills", &two_fills, vec![800_u64]),
        ("a hidden fill under a fill", &hidden_fill, vec![]),
        ("a fill and a stroke", &basic, vec![]),
        ("a fill and a stroke with an effect", &with_effect, vec![800]),
    ] {
        let n = path(items);
        let d = doc_with(n.clone());
        assert_eq!(face_readers_of(&d, &n, true), expected, "{what}");
        assert!(face_readers_of(&d, &n, false).is_empty(), "{what}, Rotate");
    }

    let spec = Box::new(vectorcraft_doc::BlendSpec::default());
    let mut other = path(&basic);
    other.id = NodeId(801);
    let blend = Node::new(NodeId(802), NodeKind::Blend { children: vec![Arc::new(path(&basic)), Arc::new(other)], spec });
    for (what, mut n, expected) in [("instance", instance(802, "Dot", Affine::IDENTITY), vec![802_u64]), ("blend", blend, vec![800, 801, 802])] {
        let mut d = doc_with(n.clone());
        add_symbol(&mut d, "Dot", path(&basic));
        assert!(face_readers_of(&d, &n, true).is_empty(), "{what} without effects stays live");
        n.appearance.effects.push(moved());
        assert_eq!(face_readers_of(&d, &n, true), expected, "{what}");
        assert!(face_readers_of(&d, &n, false).is_empty(), "{what}, Rotate");
    }
}

/// A fill that Don't Fill Open Paths hides gives no solid, so an open path with it and a stroke has one paint.
/// A hidden member of a blend counts, as the blend's steps can show it.
#[test]
fn face_readers_go_by_the_fills_and_members_that_draw() {
    let open = |closed: bool| {
        let mut path = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        path.subpaths[0].closed = closed;
        let mut n = Node::path(NodeId(800), path, Appearance::default_art());
        n.appearance.effects.push(fx("distort.transform", json!({"moveH": 5.0})));
        n
    };
    for (closed, hides, expected) in [(false, true, vec![]), (false, false, vec![800_u64]), (true, true, vec![800])] {
        let n = open(closed);
        let mut d = doc_with(n.clone());
        d.setup.dont_fill_open_paths = hides;
        assert_eq!(face_readers_of(&d, &n, true), expected, "closed: {closed}, hidden fills: {hides}");
    }

    let mut blurred = moved_square(801);
    blurred.appearance.effects.push(fx("blur.gaussian", json!({"radius": 2.0})));
    blurred.visible = false;
    let keys = vec![Arc::new(blurred), Arc::new(moved_square(802))];
    let blend = Node::new(NodeId(803), NodeKind::Blend { children: keys.clone(), spec: Box::default() });
    for (n, expected) in [(Node::group(NodeId(803), keys), vec![]), (blend, vec![801_u64, 803])] {
        assert_eq!(face_readers(&doc_with(n.clone()), &n), expected);
    }
}

/// A hidden group in a blend key counts when Expand Appearance is given the group itself.
#[test]
fn face_readers_include_hidden_members_of_a_group_inside_a_blend() {
    let mut blurred = moved_square(800);
    blurred.appearance.effects.push(fx("blur.gaussian", json!({"radius": 2.0})));
    blurred.visible = false;
    let mut group = Node::group(NodeId(801), vec![Arc::new(blurred)]);
    group.visible = false;
    let d = doc_with(group.clone());
    assert!(face_readers_of(&d, &group, false).is_empty());

    let key = Node::group(NodeId(802), vec![Arc::new(group.clone())]);
    let children = vec![Arc::new(key), Arc::new(moved_square(803))];
    let d = doc_with(Node::new(NodeId(804), NodeKind::Blend { children, spec: Box::default() }));
    assert_eq!(face_readers_of(&d, &group, false), [800]);
}

/// Type with a fill and a stroke of its own splits into them under a 3D effect that builds solids. In an
/// envelope that becomes art it becomes one object, as the faces have it.
#[test]
fn type_with_a_fill_and_a_stroke_is_a_face_reader_of_solids_outside_an_envelope() {
    let mut blank = type_node(800);
    let NodeKind::Text(t) = &mut blank.kind else { panic!("type") };
    t.runs[0].style.fill = Paint::None;
    blank.appearance = Appearance::default_art().into();
    let d = doc_with(blank.clone());
    assert_eq!(face_readers_of(&d, &blank, true), [800]);
    assert!(face_readers_of(&d, &blank, false).is_empty(), "Rotate draws the fill and the stroke");

    let path = shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 40.0));
    let kind = vectorcraft_doc::live::EnvelopeKind::TopObject { path, corners: None, axes: None };
    let mut envelope = Node::new(
        NodeId(801),
        NodeKind::Envelope {
            content: vec![Arc::new(blank.clone())],
            kind: Box::new(kind),
            frame: Box::new(craft_geom::Affine::IDENTITY),
            options: Default::default(),
            fidelity: 50.0,
            editing: false,
        },
    );
    envelope.appearance.effects.push(fx("distort.transform", json!({"moveH": 5.0})));
    let mut group = Node::group(NodeId(802), vec![Arc::new(blank)]);
    group.appearance.effects.push(fx("distort.transform", json!({"moveH": 5.0})));
    for (what, n, expected) in [("envelope", envelope, vec![]), ("group", group, vec![800_u64, 802])] {
        assert_eq!(face_readers_of(&doc_with(n.clone()), &n, true), expected, "{what}");
    }
}

/// The faces draw a brushed stroke without its brush, and expanding the path makes its brush art.
#[test]
fn a_brushed_stroke_makes_its_path_a_face_reader() {
    for (brush, visible, expected) in [(Some("Brush"), true, vec![800_u64]), (Some("Brush"), false, vec![]), (None, true, vec![])] {
        let mut n = Node::path(NodeId(800), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let stroke = n.appearance.items.iter_mut().find_map(|i| if let AppearanceItem::Stroke(s) = i { Some(s) } else { None }).unwrap();
        (stroke.brush, stroke.visible) = (brush.map(Into::into), visible);
        let d = doc_with(n.clone());
        assert_eq!(face_readers(&d, &n), expected, "brush: {brush:?}, visible: {visible}");
    }
}

/// A compound shape supplies the stroke for its operands, including paths inside an operand group.
#[test]
fn only_the_compound_shapes_own_brush_makes_it_a_face_reader() {
    let mut path = moved_square(800);
    path.appearance.stroke_mut().unwrap().brush = Some("Brush".into());
    let operand = Node::group(NodeId(801), vec![Arc::new(path.clone())]);
    let mut shape = compound_shape(Node::group(NodeId(802), vec![Arc::new(operand)]));
    let d = doc_with(shape.clone());
    assert!(face_readers_of(&d, &shape, false).is_empty());
    assert!(face_readers_of(&d, &path, false).is_empty());

    shape.appearance = path.appearance;
    assert_eq!(face_readers_of(&doc_with(shape.clone()), &shape, false), [802]);
}

/// Compound operands in a symbol supply geometry. A raster effect on an operand can still make the
/// instance a face reader.
#[test]
fn compound_operands_in_symbols_do_not_split_solids_or_draw_brushes() {
    let mut placed = instance(802, "Dot", Affine::IDENTITY);
    placed.appearance.effects.push(fx("distort.transform", json!({"moveH": 5.0})));
    for (brush, solids, shadow, expected) in [(false, true, false, vec![]), (true, false, false, vec![]), (true, true, true, vec![802_u64])] {
        let mut path = moved_square(800);
        path.appearance.stroke_mut().unwrap().brush = brush.then(|| "Brush".into());
        if shadow {
            path.appearance.effects.push(fx("stylize.dropShadow", json!({})));
        }
        let art = compound_shape(Node::group(NodeId(801), vec![Arc::new(path)]));
        let mut d = doc_with(placed.clone());
        add_symbol(&mut d, "Dot", art);
        assert_eq!(face_readers_of(&d, &placed, solids), expected, "brush: {brush}, solids: {solids}, shadow: {shadow}");
    }
}

/// The paints of type in a compound shape do not draw, so type in two colors is a face reader only outside one.
#[test]
fn type_in_two_colors_is_a_face_reader_only_outside_a_compound_shape() {
    let mut text = type_node(800);
    let NodeKind::Text(t) = &mut text.kind else { panic!("type") };
    let style = CharStyle { size: 24.0, fill: Paint::solid(Color::rgb8(255, 0, 0)), ..Default::default() };
    t.runs.push(vectorcraft_doc::TextRun::new("B", style));
    text.appearance.effects.push(fx("distort.transform", json!({"moveH": 5.0})));
    let group = Node::group(NodeId(801), vec![Arc::new(text)]);
    let shape = compound_shape(group.clone());
    for solids in [false, true] {
        assert_eq!(face_readers_of(&doc_with(group.clone()), &group, solids), [800], "solids: {solids}");
        assert!(face_readers_of(&doc_with(shape.clone()), &shape, solids).is_empty(), "solids: {solids}");
    }
}

/// A 10 pt square with id `id`, masked by `art` (the mask enabled unless `disabled`).
fn masked_square(id: u64, art: Node, disabled: bool) -> Node {
    let mut n = Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let mut mask = vectorcraft_doc::OpacityMask::new(art, false);
    mask.disabled = disabled;
    n.extras_mut().mask = Some(Box::new(mask));
    n
}

/// Whether the art of `n`'s opacity mask is still a symbol instance, and its bounds when it is not.
fn mask_art(n: &Node) -> (bool, Option<Rect>) {
    let art = &n.extras().mask.as_ref().unwrap_or_else(|| panic!("node {:?} has a mask", n.id)).art;
    (matches!(art.kind, NodeKind::SymbolInstance { .. }), art.geometric_bounds())
}

/// An instance in the art of an enabled opacity mask is placed and baked like any other, so the
/// mask masks with the art the instance draws, and the masked object stays as it is (a clipping
/// path stays one); one in a disabled mask, in the mask of an object the export leaves out, or in
/// a ruler guide's mask, stays as it is.
#[test]
fn placing_symbols_reaches_instances_in_opacity_masks() {
    use craft_geom::Affine;
    let mut d = doc_with(masked_square(700, instance(900, "S", Affine::IDENTITY), false));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 1, masked_square(701, instance(901, "S", Affine::IDENTITY), true)).unwrap();
    let mut hidden = masked_square(702, instance(902, "S", Affine::IDENTITY), false);
    hidden.visible = false;
    d.insert(Some(layer), 2, hidden).unwrap();
    let mut clipping = masked_square(703, instance(903, "S", Affine::IDENTITY), false);
    if let NodeKind::Path { clipping: c, .. } = &mut clipping.kind {
        *c = true;
    }
    d.insert(Some(layer), 3, Node::group(NodeId(704), vec![Arc::new(clipping)])).unwrap();
    let mut guide = Node::new(NodeId(705), NodeKind::RulerGuide { vertical: false, pos: 5.0, angle: 0.0, artboard: None });
    guide.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(instance(905, "S", Affine::IDENTITY), false)));
    d.insert(Some(layer), 4, guide).unwrap();
    add_symbol(&mut d, "S", moved_square(800));
    let out = bake_document_placing_symbols(&d, true, ALL).unwrap();
    for id in [700, 703] {
        let (still, b) = mask_art(out.node(NodeId(id)).unwrap());
        assert!(!still && b.is_some_and(|b| near_rect(b, Rect::new(110.0, 40.0, 120.0, 50.0))), "{id}: {b:?}");
    }
    assert!(matches!(out.node(NodeId(703)).unwrap().kind, NodeKind::Path { clipping: true, .. }), "the clipping path stays one");
    assert!(mask_art(out.node(NodeId(701)).unwrap()).0, "a disabled mask's instance stays");
    assert!(mask_art(out.node(NodeId(702)).unwrap()).0, "a hidden object's mask's instance stays");
    assert!(mask_art(out.node(NodeId(705)).unwrap()).0, "a ruler guide's mask's instance stays");
}

/// A symbol whose art holds an instance only in an opacity mask's art is placed too, and the
/// instance in its mask is placed with it.
#[test]
fn placing_symbols_reaches_instances_in_the_masks_of_symbol_art() {
    use craft_geom::Affine;
    let mut d = doc_with(instance(900, "Outer", Affine::IDENTITY));
    add_symbol(&mut d, "Inner", moved_square(800));
    add_symbol(&mut d, "Outer", masked_square(803, instance(802, "Inner", Affine::IDENTITY), false));
    let out = bake_document_placing_symbols(&d, true, ALL).unwrap();
    assert!(!is_instance(&out, 900), "the outer instance is placed");
    let mut found = None;
    out.node(NodeId(900)).unwrap().walk(&mut |n| {
        if n.id == NodeId(803) {
            found = Some(mask_art(n));
        }
    });
    let (still, b) = found.unwrap_or_else(|| panic!("the masked square is in the placed art"));
    assert!(!still && b.is_some_and(|b| near_rect(b, Rect::new(110.0, 40.0, 120.0, 50.0))), "{b:?}");
}

/// The bounds of [`moved_square`] once its effect is baked.
const MOVED: Rect = Rect::new(110.0, 40.0, 120.0, 50.0);

/// Whether the art of the opacity mask of the object with id `id` in `d` is [`moved_square`] with its
/// effect baked.
fn mask_moved(d: &Document, id: u64) -> bool {
    mask_art(d.node(NodeId(id)).unwrap()).1.is_some_and(|b| near_rect(b, MOVED))
}

/// An export that writes opacity masks bakes the live art of the enabled ones on the objects it
/// writes, also of a mask inside another one's art. The art of a disabled mask, and of the mask of a
/// hidden object or a ruler guide, stays as it is, and so does all of it in other exports and in
/// plain baking.
#[test]
fn exports_that_write_masks_bake_their_live_art() {
    let mut d = doc_with(masked_square(700, moved_square(800), false));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 1, masked_square(701, moved_square(801), true)).unwrap();
    d.insert(Some(layer), 2, Node { visible: false, ..masked_square(702, moved_square(802), false) }).unwrap();
    let inner = masked_square(704, moved_square(803), false);
    d.insert(Some(layer), 3, masked_square(703, Node::group(NodeId(705), vec![Arc::new(inner)]), false)).unwrap();
    let mut guide = Node::new(NodeId(706), NodeKind::RulerGuide { vertical: false, pos: 5.0, angle: 0.0, artboard: None });
    guide.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(moved_square(804), false)));
    d.insert(Some(layer), 4, guide).unwrap();
    assert!(bake_document(&d).is_none(), "plain baking leaves masks as they are");
    assert!(bake_document_placing_symbols(&d, true, WrittenLayers { masks: false, ..ALL }).is_none(), "the export writes no masks");
    let out = bake_document_placing_symbols(&d, true, ALL).unwrap();
    assert!(mask_moved(&out, 700));
    for id in [701, 702, 706] {
        assert!(!mask_moved(&out, id), "{id} stays as it is");
    }
    let outer = &out.node(NodeId(703)).unwrap().extras().mask.as_ref().unwrap().art;
    let inner = &outer.children().unwrap()[0];
    assert!(mask_art(inner).1.is_some_and(|b| near_rect(b, MOVED)), "the mask in the mask's art");
}

/// A mask draws the root of its art even when that is hidden, so the root's live art and its patterns
/// are baked, also as a symbol instance. It stays hidden. A hidden member of the root is not drawn, so
/// a pattern that only it uses stays as it is.
#[test]
fn exports_that_write_masks_bake_a_hidden_mask_root() {
    use craft_geom::Affine;
    let hidden = |n: Node| Node { visible: false, ..n };
    for root in [moved_square(800), instance(800, "S", Affine::IDENTITY)] {
        let mut d = doc_with(masked_square(700, hidden(root), false));
        add_symbol(&mut d, "S", moved_square(801));
        let out = bake_document_placing_symbols(&d, true, ALL).unwrap();
        assert!(mask_moved(&out, 700));
        assert!(!out.node(NodeId(700)).unwrap().extras().mask.as_ref().unwrap().art.visible, "the root stays hidden");
    }
    for (what, visible) in [("a hidden root", true), ("a hidden member", false)] {
        let member = Node { visible, ..patterned(702, "Tile") };
        let mut d = doc_with(masked_square(700, hidden(Node::group(NodeId(701), vec![Arc::new(member)])), false));
        d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(moved_square(800))]));
        assert_eq!(bake_document_placing_symbols(&d, true, ALL).is_some_and(|d| tile_moved(&d, "Tile")), visible, "the pattern of {what}");
    }
}

/// An instance of a symbol whose art has a mask with live art is placed for an export that writes
/// masks, with the mask's art baked, and stays an instance for another one.
#[test]
fn exports_that_write_masks_place_symbols_with_live_masks() {
    let mut d = doc_with(instance(900, "Masked", craft_geom::Affine::IDENTITY));
    add_symbol(&mut d, "Masked", masked_square(803, moved_square(800), false));
    assert!(bake_document_placing_symbols(&d, true, WrittenLayers { masks: false, ..ALL }).is_none());
    let out = bake_document_placing_symbols(&d, true, ALL).unwrap();
    assert!(!is_instance(&out, 900));
    let placed = find(out.node(NodeId(900)).unwrap(), 803).unwrap();
    assert!(mask_art(placed).1.is_some_and(|b| near_rect(b, MOVED)));
}

/// Objects that share a mask still share its art once it is baked, and each one takes what the art's
/// distorted Repeaters generate from the allowance: with room for one of them, the second mask's
/// Repeater stays live.
#[test]
fn objects_that_share_a_mask_share_its_baked_art_and_each_pay_for_it() {
    let share = |art: Node| {
        let mut d = doc_with(masked_square(700, art, false));
        let layer = d.layers[0].id;
        let mask = d.node(NodeId(700)).unwrap().extras().mask.clone();
        let mut second = masked_square(701, moved_square(801), false);
        second.extras_mut().mask = mask;
        d.insert(Some(layer), 1, second).unwrap();
        d
    };
    let art = |d: &Document, id| d.node(NodeId(id)).unwrap().extras().mask.as_ref().unwrap().art.clone();
    let out = bake_document_placing_symbols(&share(moved_square(800)), true, ALL).unwrap();
    assert!(mask_moved(&out, 700) && Arc::ptr_eq(&art(&out, 700), &art(&out, 701)));
    let d = share(distorted_repeater(800));
    let budget = RepeaterBudget::enter();
    let before = REPEATER_LEFT.with(std::cell::Cell::get).unwrap();
    assert!(bake_object(&mut d.clone(), &distorted_repeater(800)).is_some());
    let cost = before - REPEATER_LEFT.with(std::cell::Cell::get).unwrap();
    assert!(cost > 0);
    for (room, want) in [(cost, [false, true]), (2 * cost, [false, false])] {
        REPEATER_LEFT.with(|c| c.set(Some(room)));
        let out = bake(&d, Some((true, u64::MAX, ALL))).unwrap();
        assert_eq!([700, 701].map(|id| matches!(art(&out, id).kind, NodeKind::Repeat(_))), want, "room for {room}, {cost} each");
    }
    drop(budget);
}

/// Two distorted Repeaters share a mask that holds one too. The first is past what they may generate
/// and stays live; the second is baked, with the copies of the Repeater in its mask.
#[test]
fn a_mask_shared_with_a_repeater_that_does_not_fit_keeps_its_art() {
    let mask = Box::new(vectorcraft_doc::OpacityMask::new(distorted_repeater(800), false));
    let masked = |mut n: Node| {
        n.extras_mut().mask = Some(mask.clone());
        n
    };
    let mut d = doc_with(masked(distorted_repeater_over(900, 500.0)));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 1, masked(distorted_repeater(910))).unwrap();
    let budget = RepeaterBudget::enter();
    let before = REPEATER_LEFT.with(std::cell::Cell::get).unwrap();
    assert!(bake_object(&mut d.clone(), &distorted_repeater(910)).is_some());
    let cost = before - REPEATER_LEFT.with(std::cell::Cell::get).unwrap();
    // Room for the mask of the first and for the second with its mask, not for the 25 times as many
    // copies of the first.
    REPEATER_LEFT.with(|c| c.set(Some(6 * cost)));
    let out = bake(&d, Some((true, u64::MAX, ALL))).unwrap();
    drop(budget);
    let node = |id| out.node(NodeId(id)).unwrap();
    assert!(matches!(node(900).kind, NodeKind::Repeat(_)), "the first does not fit");
    assert!(!matches!(node(910).kind, NodeKind::Repeat(_)), "the second is baked");
    let art = &node(910).extras().mask.as_ref().unwrap().art;
    assert!(!matches!(art.kind, NodeKind::Repeat(_)) && art.count() > 2, "the mask holds its Repeater's copies: {art:?}");
}

/// The steps of a blend can show its hidden members, so an export bakes the masks of those and the
/// tiles of the patterns they use.
#[test]
fn exports_bake_the_masks_and_tiles_of_the_hidden_members_of_a_blend() {
    let hidden = |n: Node| Node { visible: false, ..n };
    let blend = |key: Node| NodeKind::Blend { children: vec![Arc::new(moved_square(720)), Arc::new(key)], spec: Default::default() };
    let still = |key: Node| NodeKind::Blend { children: vec![Arc::new(patterned(720, "None")), Arc::new(key)], spec: Default::default() };
    let key = || hidden(masked_square(700, moved_square(800), false));
    let baked = |kind| bake_document_placing_symbols(&doc_with(Node::new(NodeId(710), kind)), true, ALL).unwrap();
    assert!(mask_moved(&baked(still(key())), 700));
    // The effect on its other key makes the blend its steps, which have no masks. The hidden key is
    // left out of the export then, and so is its mask.
    let out = baked(blend(key()));
    assert!(matches!(out.node(NodeId(710)).unwrap().kind, NodeKind::Group { .. }) && !mask_moved(&out, 700));
    out.walk(|n| assert_eq!(n.extras().mask.is_some(), n.id == NodeId(700) && !n.visible, "{n:?}"));
    // Also in a hidden group that is a key; a hidden blend is left out with all of it.
    let group = |key: Node| hidden(Node::group(NodeId(730), vec![Arc::new(hidden(key))]));
    for (key, shown, used) in
        [(hidden(patterned(700, "Tile")), true, true), (group(patterned(700, "Tile")), true, true), (hidden(patterned(700, "Tile")), false, false)]
    {
        let mut d = doc_with(Node { visible: shown, ..Node::new(NodeId(710), still(key)) });
        d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(moved_square(800))]));
        assert_eq!(bake_document_placing_symbols(&d, true, ALL).is_some_and(|d| tile_moved(&d, "Tile")), used);
    }
    // An envelope that is a key shows its content as the blend's keys show it: not what is hidden there.
    for visible in [true, false] {
        let mut d = doc_with(Node::new(NodeId(710), still(envelope(Node { visible, ..patterned(700, "Tile") }, false))));
        d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(moved_square(800))]));
        assert_eq!(bake_document_placing_symbols(&d, true, ALL).is_some_and(|d| tile_moved(&d, "Tile")), visible);
    }
    // A blend with one key has no steps, so its hidden key does not show.
    for (visible, used) in [(true, true), (false, false)] {
        let key = Node { visible, ..patterned(700, "Tile") };
        let lone = NodeKind::Blend { children: vec![Arc::new(key)], spec: Default::default() };
        let mut d = doc_with(Node::new(NodeId(710), lone));
        d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(moved_square(800))]));
        let out = bake_document_placing_symbols(&d, true, ALL);
        assert_eq!(out.is_some_and(|d| tile_moved(&d, "Tile")), used, "a lone key, shown: {visible}");
    }
}

/// Pieces of art baked one after another within one allowance share it: with room for one Repeater,
/// the second stays live, and nothing is left of what the first one generated.
#[test]
fn art_baked_within_an_allowance_shares_it() {
    let mut d = Document::new(400.0, 400.0);
    d.raise_next_id(10_000);
    let mut left = ArtAllowance::new(vectorcraft_doc::live::MAX_GENERATED);
    assert!(bake_art_within(&mut d, &distorted_repeater(900), &mut left).is_some());
    let cost = vectorcraft_doc::live::MAX_GENERATED - left.repeaters;
    assert!(cost > 0);
    let mut left = ArtAllowance::new(cost);
    assert!(bake_art_within(&mut d, &distorted_repeater(900), &mut left).is_some());
    assert_eq!(left.repeaters, 0);
    assert!(bake_art_within(&mut d, &distorted_repeater(910), &mut left).is_none(), "no room for the second");
    assert_eq!(REPEATER_LEFT.with(std::cell::Cell::get), None, "the allowance ends with the call");

    // So do the copies that effects make outside Repeaters.
    let before = made::LIMIT.replace(80);
    let mut left = ArtAllowance::new(0);
    let fit = [920, 930].map(|id| bake_art_within(&mut d, &copied_square(id, 50), &mut left).is_some());
    made::LIMIT.set(before);
    assert_eq!(fit, [true, false], "the copies of one square fit");
    assert_eq!(made::Counts::now(), made::Counts::default(), "the counts end with the call");
}

/// Until it is dropped, art is baked as in an export that places the instances of symbol "S", up to 1,000
/// objects, and writes all layers.
fn place_symbol_s() -> Restore {
    let placing = Placing {
        symbols: HashSet::from(["S".to_string()]),
        repeaters: vec![],
        symbol_ids: HashSet::new(),
        clip_slices: true,
        most_nodes: 1_000,
        layers: ALL.into(),
        masks: Default::default(),
        graphics: Default::default(),
        inline_moves: Default::default(),
        symbol_names: Default::default(),
        graphic_objects: Default::default(),
        live_masks: Default::default(),
        in_tiles: Default::default(),
        clip_elements: Default::default(),
    };
    Restore(PLACING.with(|p| p.replace(Some(Rc::new(placing)))), 0, 0, 1, false, false, false, DRAWN_HEIGHTS.take())
}

/// A mask baked where there is no room for a symbol's art in it is baked again for an object that
/// comes where there is: the art kept for the mask is one with nothing left out.
#[test]
fn a_mask_with_an_instance_left_out_is_not_kept() {
    use craft_geom::Affine;
    let mut d = doc_with(masked_square(700, instance(900, "S", Affine::IDENTITY), false));
    let layer = d.layers[0].id;
    let mask = d.node(NodeId(700)).unwrap().extras().mask.clone();
    let mut second = masked_square(701, moved_square(801), false);
    second.extras_mut().mask = mask;
    d.insert(Some(layer), 1, second).unwrap();
    add_symbol(&mut d, "S", moved_square(800));
    // No room for the art: both masks keep the instance, and nothing is kept for them.
    let out = bake(&d, Some((true, 0, ALL)));
    assert!(out.is_none_or(|out| [700, 701].iter().all(|id| mask_art(out.node(NodeId(*id)).unwrap()).0)));
    let out = bake(&d, Some((true, u64::MAX, ALL))).unwrap();
    assert!(mask_moved(&out, 700) && mask_moved(&out, 701));
    let most = d.symbols[0].art.count_with_masks() as u64;
    let _restore = place_symbol_s();
    let art = d.node(NodeId(700)).unwrap().extras().mask.as_ref().unwrap().art.clone();
    PLACED_NODES.with(|c| c.set(1_001 - most));
    assert!(baked_mask_art(&mut d, &art).is_none(), "no room");
    PLACED_NODES.with(|c| c.set(0));
    assert!(baked_mask_art(&mut d, &art).is_some(), "room");
}

/// The instances of a symbol whose only live art is in the mask of an object that the export leaves
/// out are not placed. The root of a symbol's art and the hidden keys of a blend are drawn.
#[test]
fn a_symbol_is_placed_for_the_masks_that_are_written() {
    let masked = |visible| Arc::new(Node { visible, ..masked_square(810, moved_square(811), false) });
    let blend = |children| Node::new(NodeId(820), NodeKind::Blend { children, spec: Default::default() });
    let plain = || Arc::new(patterned(812, "None"));
    for (what, art, placed) in [
        ("shown", Node::group(NodeId(800), vec![masked(true)]), true),
        ("hidden", Node::group(NodeId(800), vec![masked(false)]), false),
        ("the hidden root", Node::clone(&masked(false)), true),
        ("a hidden key", Node::group(NodeId(800), vec![Arc::new(blend(vec![plain(), masked(false)]))]), true),
    ] {
        let mut d = doc_with(patterned(700, "None"));
        add_symbol(&mut d, "S", art);
        assert_eq!(drawn_symbols(&d, ALL).contains("S"), placed, "{what}");
        assert!(drawn_symbols(&d, WrittenLayers { masks: false, ..ALL }).is_empty(), "{what}, without masks");
    }
}

/// The art of a mask that objects share is looked into once: with two objects sharing the mask at each
/// of 50 levels, looking into it for each object would not end.
#[test]
fn masks_shared_at_many_levels_are_looked_into_once() {
    for (innermost, live) in [(moved_square(800), true), (patterned(800, "None"), false)] {
        let mut art = innermost;
        for i in 0..50 {
            let one = masked_square(1000 + 2 * i, art, false);
            let two = Node { id: NodeId(1001 + 2 * i), ..one.clone() };
            art = Node::group(NodeId(2000 + i), vec![Arc::new(one), Arc::new(two)]);
        }
        let mut d = doc_with(patterned(700, "None"));
        add_symbol(&mut d, "S", art.clone());
        assert_eq!(drawn_symbols(&d, ALL).len(), usize::from(live));
        assert_eq!(draws_tiles(&art, &mut HashSet::new()), !live);
        assert_eq!(Placing { most_nodes: 1_000, ..placing_no_symbols(ALL) }.bakes_in(&art, true), live);
    }
}

/// The state of an export of `layers` from a document without symbols to place.
fn placing_no_symbols(layers: WrittenLayers) -> Placing {
    Placing {
        symbols: HashSet::new(),
        repeaters: vec![],
        symbol_ids: HashSet::new(),
        clip_slices: true,
        most_nodes: u64::MAX,
        layers: layers.into(),
        masks: Default::default(),
        graphics: Default::default(),
        inline_moves: Default::default(),
        symbol_names: Default::default(),
        graphic_objects: Default::default(),
        live_masks: Default::default(),
        in_tiles: Default::default(),
        clip_elements: Default::default(),
    }
}

/// A 10 pt square with id `id`, filled with pattern `name`.
fn patterned(id: u64, name: &str) -> Node {
    let fill = Appearance::basic(vectorcraft_doc::pattern::pattern_paint(name), Paint::None, 0.0);
    Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), fill)
}

/// Whether the tile of pattern `name` of `d` is [`moved_square`] with its effect baked.
fn tile_moved(d: &Document, name: &str) -> bool {
    d.pattern(name).unwrap().art[0].geometric_bounds().is_some_and(|b| near_rect(b, MOVED))
}

/// An export that writes pattern tiles bakes the live art of the patterns that its art uses: in an
/// object, in another pattern's tile, in an enabled mask it writes, in a symbol, in a graphic in type
/// and in a brush. The tiles of a pattern that nothing uses, or only a hidden object or fill, a stroke
/// without a width, a disabled mask or the fill of a Repeater's boundary, stay as they are, and so do
/// all of them in other exports and in plain baking.
#[test]
fn exports_that_write_tiles_bake_the_live_art_of_the_patterns_they_use() {
    use craft_geom::Affine;
    let tiled = |n: Node| {
        let mut d = doc_with(n);
        d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(moved_square(800))]));
        d.patterns.push(vectorcraft_doc::PatternDef::new("Outer", vec![Arc::new(patterned(810, "Tile"))]));
        add_symbol(&mut d, "S", patterned(820, "Tile"));
        d
    };
    let mut text = TextObject::point(Point::new(10.0, 40.0), "A", CharStyle::default());
    text.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("S"), CharStyle::default()));
    let repeater = |art: Node, boundary: Node, clipped: bool| {
        let mut spec = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(art)], Arc::new(boundary));
        let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.clipped = clipped;
        Node::new(NodeId(700), NodeKind::Repeat(spec))
    };
    let masked = || masked_square(702, patterned(703, "Tile"), false);
    let stroked = |id: u64, width: f64| {
        let mut n = patterned(id, "None");
        n.appearance = Appearance::basic(Paint::None, vectorcraft_doc::pattern::pattern_paint("Tile"), width).into();
        n
    };
    let characters = |width: f64| {
        let stroke = vectorcraft_doc::pattern::pattern_paint("Tile");
        let style = CharStyle { stroke, stroke_width: width, ..Default::default() };
        Node::new(NodeId(700), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 40.0), "A", style))))
    };
    let frame = |width: f64| {
        let mut t = TextObject::point(Point::new(10.0, 40.0), "A", CharStyle::default());
        t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)) };
        t.type_path_paint = Some(Box::new(Appearance::basic(Paint::None, vectorcraft_doc::pattern::pattern_paint("Tile"), width)));
        Node::new(NodeId(700), NodeKind::Text(Box::new(t)))
    };
    let hidden_fill = |id: u64| {
        let mut n = patterned(id, "Tile");
        n.appearance.fill_mut().unwrap().visible = false;
        n
    };
    let blend = |a: Node, b: Node| Node::new(NodeId(700), NodeKind::Blend { children: vec![Arc::new(a), Arc::new(b)], spec: Default::default() });
    for (what, n, used) in [
        ("a stroke", stroked(700, 1.0), true),
        ("a stroke without a width", stroked(700, 0.0), false),
        ("a stroke of characters", characters(1.0), true),
        ("a stroke of characters without a width", characters(0.0), false),
        ("a stroke of a type path", frame(1.0), true),
        ("a stroke of a type path without a width", frame(0.0), false),
        ("a hidden fill", hidden_fill(700), false),
        ("a hidden fill in a blend", blend(hidden_fill(701), patterned(702, "None")), true),
        ("a Repeater's copies", repeater(patterned(701, "Tile"), patterned(702, "None"), false), true),
        ("a Repeater's boundary", repeater(patterned(701, "None"), patterned(702, "Tile"), false), false),
        ("a clipped Repeater's boundary", repeater(patterned(701, "None"), patterned(702, "Tile"), true), false),
        ("the mask of a boundary", repeater(patterned(701, "None"), masked(), false), false),
        ("the mask of a clipped Repeater's boundary", repeater(patterned(701, "None"), masked(), true), true),
        ("an object", patterned(700, "Tile"), true),
        ("another tile", patterned(700, "Outer"), true),
        ("a mask", masked_square(700, patterned(701, "Tile"), false), true),
        ("a symbol", instance(700, "S", Affine::IDENTITY), true),
        ("a graphic in type", Node::new(NodeId(700), NodeKind::Text(Box::new(text))), true),
        ("a hidden object", Node { visible: false, ..patterned(700, "Tile") }, false),
        ("a disabled mask", masked_square(700, patterned(701, "Tile"), true), false),
        ("nothing", masked_square(700, patterned(701, "None"), false), false),
    ] {
        let d = tiled(n);
        assert!(bake_document(&d).is_none(), "{what}: plain baking leaves tiles as they are");
        assert!(bake_document_placing_symbols(&d, true, WrittenLayers { tiles: false, ..ALL }).is_none(), "{what}: the export writes no tiles");
        let out = bake_document_placing_symbols(&d, true, ALL);
        assert_eq!(out.as_ref().is_some_and(|d| tile_moved(d, "Tile")), used, "{what}");
        assert_eq!(out.is_some(), used, "{what}: a document with nothing to bake is not copied");
    }
    // An export that leaves masks out does not use the patterns in them.
    let masked = tiled(masked_square(700, patterned(701, "Tile"), false));
    assert!(bake_document_placing_symbols(&masked, true, WrittenLayers { masks: false, ..ALL }).is_none());
    let mut brushed = tiled(patterned(700, "None"));
    brushed.unknown.insert("brushes".into(), json!([{"art": {"fill": {"pattern": "Tile"}}}]));
    assert!(bake_document_placing_symbols(&brushed, true, ALL).is_some_and(|d| tile_moved(&d, "Tile")), "a brush");
    let mut noted = tiled(patterned(700, "None"));
    noted.unknown.insert("notes".into(), json!(["Tile"]));
    assert!(bake_document_placing_symbols(&noted, true, ALL).is_none(), "the name in other data");
}

/// Writers draw tiles nested four deep and paint the ones inside as one color, so the art of a fifth
/// tile stays as it is, unless a use that is nested less draws it.
#[test]
fn tiles_past_the_nesting_limit_are_not_baked() {
    let names = ["T1", "T2", "T3", "T4", "T5"];
    let nested = |objects: &[Node]| {
        let mut d = doc_with(Node::group(NodeId(700), objects.iter().cloned().map(Arc::new).collect()));
        for (i, name) in names.iter().enumerate() {
            let id = 800 + 10 * i as u64;
            let mut art = vec![Arc::new(moved_square(id))];
            art.extend(names.get(i + 1).map(|next| Arc::new(patterned(id + 1, next))));
            d.patterns.push(vectorcraft_doc::PatternDef::new(name, art));
        }
        let out = bake_document_placing_symbols(&d, true, ALL).unwrap();
        names.iter().filter(|name| tile_moved(&out, name)).count()
    };
    assert_eq!(nested(&[patterned(701, "T1")]), 4);
    assert_eq!(nested(&[patterned(701, "T1"), patterned(702, "T5")]), 5);
    assert_eq!(nested(&[patterned(701, "T5"), patterned(702, "T1")]), 5);
}

/// A pattern draws as deep as its deepest use, also when that is in more tiles than one use and less
/// deep than another that is too many tiles in to draw it.
#[test]
fn a_tile_counts_its_deepest_use_that_is_drawn() {
    let level = |uses: &[usize]| {
        let objects = [
            // In the tile of a pattern, 20 groups down.
            patterned(701, "Middle"),
            patterned(702, "Outer"),
            // In the third tile, 30 groups down: "Child" would be the fifth.
            patterned(703, "Deep1"),
        ];
        let used = uses.iter().map(|&i| Arc::new(objects[i].clone())).collect();
        let mut d = doc_with(Node::group(NodeId(700), used));
        let mut pattern = |name: &str, art: Node| d.patterns.push(vectorcraft_doc::PatternDef::new(name, vec![Arc::new(art)]));
        pattern("Outer", patterned(801, "Child"));
        pattern("Child", moved_square(802));
        pattern("Middle", in_groups(1000, 20, patterned(1100, "Outer")));
        pattern("Deep1", patterned(803, "Deep2"));
        pattern("Deep2", patterned(804, "Deep3"));
        pattern("Deep3", in_groups(2000, 30, patterned(2100, "Outer")));
        drawn_levels(&d, true).get(&(true, "Child")).copied()
    };
    assert_eq!(level(&[2]), None);
    assert!(level(&[1]).is_some() && level(&[1]) < level(&[0]));
    assert_eq!([level(&[0, 1, 2]), level(&[2, 1, 0])], [level(&[0]); 2]);
}

/// The tiles in a symbol's art past the drawn depth do not count where that art is so deep. The deepest
/// of the other instances counts, whatever else is less deep and in any order.
#[test]
fn a_tile_counts_where_a_less_deep_instance_draws_it() {
    use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;
    let near = instance(2001, "S", craft_geom::Affine::IDENTITY);
    // S's art is 31 levels deeper in D than its own instance's.
    let middle = instance(2002, "D", craft_geom::Affine::IDENTITY);
    // A's instance is 3 deep, and A to D each hold the next 31 objects down: S's art is at the limit,
    // 3 + 4 × 31 + 1 = MAX_DRAWN_DEPTH.
    let deep = instance(701, "A", craft_geom::Affine::IDENTITY);
    let levels = |objects: &[&Node]| {
        let mut d = doc_with(Node::group(NodeId(700), objects.iter().map(|&n| Arc::new(n.clone())).collect()));
        for (i, (name, next)) in [("A", "B"), ("B", "C"), ("C", "D"), ("D", "S")].into_iter().enumerate() {
            let base = 1000 * (i as u64 + 1);
            add_symbol(&mut d, name, in_groups(base, 30, instance(base + 100, next, craft_geom::Affine::IDENTITY)));
        }
        add_symbol(&mut d, "S", patterned(800, "Tile"));
        d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(moved_square(810))]));
        let levels = drawn_levels(&d, true);
        [levels.get(&(false, "S")).copied(), levels.get(&(true, "Tile")).copied()]
    };
    assert_eq!(levels(&[&deep]), [Some(MAX_DRAWN_DEPTH), None]);
    let [near_tile, middle_tile] = [&near, &middle].map(|n| levels(&[n])[1]);
    assert!(near_tile.is_some() && near_tile < middle_tile, "{near_tile:?}, {middle_tile:?}");
    for objects in [[&near, &deep], [&deep, &near]] {
        assert_eq!(levels(&objects), [Some(MAX_DRAWN_DEPTH), near_tile]);
    }
    for objects in [[&near, &deep, &middle], [&middle, &near, &deep], [&middle, &deep, &near], [&deep, &middle, &near]] {
        assert_eq!(levels(&objects), [Some(MAX_DRAWN_DEPTH), middle_tile]);
    }
}

/// An object at 0% opacity draws nothing, so what its pattern's tiles hold is not baked. The steps of a
/// blend can show its keys.
#[test]
fn tiles_of_clear_objects_are_not_baked() {
    let moved = |blend: bool, opacity: f32| {
        let clear = Node { opacity, ..patterned(701, "Tile") };
        let children = vec![Arc::new(clear), Arc::new(moved_square(702))];
        let kind = if blend { NodeKind::Blend { children, spec: Default::default() } } else { NodeKind::Group { children, clip: false } };
        let mut d = doc_with(Node::new(NodeId(700), kind));
        d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(moved_square(800))]));
        tile_moved(&bake_document_placing_symbols(&d, true, ALL).unwrap(), "Tile")
    };
    assert_eq!([moved(false, 1.0), moved(false, 0.0), moved(true, 0.0)], [true, false, true]);
}

/// The live art in the mask of an object in a pattern's tile, and the symbol instances in the tile,
/// are baked too. An export without masks leaves such an instance in a mask of the tile as it is.
#[test]
fn exports_that_write_tiles_bake_the_masks_and_symbols_in_them() {
    let holding = |art: Node| {
        let mut d = doc_with(patterned(700, "Tile"));
        d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(art)]));
        add_symbol(&mut d, "S", moved_square(800));
        d
    };
    let tile = |art: Node| bake_document_placing_symbols(&holding(art), true, ALL).unwrap().patterns[0].art[0].clone();
    let masked = masked_square(813, instance(814, "S", craft_geom::Affine::IDENTITY), false);
    assert!(bake_document_placing_symbols(&holding(masked.clone()), true, WrittenLayers { masks: false, ..ALL }).is_none());
    assert!(!mask_art(&tile(masked)).0);
    assert!(mask_art(&tile(masked_square(810, moved_square(811), false))).1.is_some_and(|b| near_rect(b, MOVED)));
    let placed = tile(instance(812, "S", craft_geom::Affine::IDENTITY));
    assert!(matches!(placed.kind, NodeKind::Group { .. }) && placed.geometric_bounds().is_some_and(|b| near_rect(b, MOVED)));
}

/// The layers take what distorted Repeaters may generate before the tiles do: with room for one
/// Repeater, the one in the layer is baked and the one in the tile stays live.
#[test]
fn the_layers_take_the_repeater_allowance_before_the_tiles() {
    let mut d = doc_with(distorted_repeater(900));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 1, patterned(700, "Tile")).unwrap();
    d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(distorted_repeater(910))]));
    let budget = RepeaterBudget::enter();
    let before = REPEATER_LEFT.with(std::cell::Cell::get).unwrap();
    assert!(bake_object(&mut d.clone(), &distorted_repeater(900)).is_some());
    let cost = before - REPEATER_LEFT.with(std::cell::Cell::get).unwrap();
    for (room, tile_live) in [(cost, true), (2 * cost, false)] {
        REPEATER_LEFT.with(|c| c.set(Some(room)));
        let out = bake(&d, Some((true, u64::MAX, ALL))).unwrap();
        assert!(!matches!(out.node(NodeId(900)).unwrap().kind, NodeKind::Repeat(_)), "room for {room}");
        assert_eq!(matches!(out.patterns[0].art[0].kind, NodeKind::Repeat(_)), tile_live, "room for {room}, {cost} each");
    }
    drop(budget);
}

/// Only the patterns whose tiles find too little left of the shared limit are named, and none when a tile has room.
#[test]
fn patterns_with_an_incomplete_tile_are_named() {
    let mut d = doc_with(distorted_repeater(900));
    let layer = d.layers[0].id;
    for (at, name) in [(1, "Tile"), (2, "Plain")] {
        d.insert(Some(layer), at, patterned(700 + at as u64, name)).unwrap();
    }
    d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(distorted_repeater(910))]));
    d.patterns.push(vectorcraft_doc::PatternDef::new("Plain", vec![Arc::new(moved_square(800))]));
    let named = |d: &Document, room: usize| -> Vec<String> {
        let before = (group_effects_left_out(), crate::incomplete_bakes());
        let mut names: Vec<_> = with_repeater_allowance(room, || resources_left_incomplete(d, ALL)).patterns.into_iter().collect();
        names.sort_unstable();
        assert_eq!((group_effects_left_out(), crate::incomplete_bakes()), before);
        names
    };
    let mut alone = d.clone();
    alone.remove(NodeId(900)).unwrap();
    let room = (1..1000).find(|room| named(&alone, *room).is_empty()).expect("room for one Repeater");
    assert_eq!(named(&alone, room - 1), ["Tile"], "too little room");
    assert_eq!(named(&d, room), ["Tile"], "the Repeater in the layer takes the room");
    assert_eq!(named(&d, 2 * room), [""; 0], "room for both");
}

/// Of two placed files that share the limit, the one that finds too little left is named, and none when both have
/// room. The Repeater in the layer comes after both.
#[test]
fn placed_files_with_an_incomplete_effect_are_named() {
    let mut d = doc_with(distorted_repeater(900));
    let layer = d.layers[0].id;
    for (at, key) in [(1, "incomplete-low"), (2, "incomplete-high")] {
        let n = placed_repeater(&mut d, key, 700 + at as u64, Affine::IDENTITY);
        d.insert(Some(layer), at, n).unwrap();
    }
    let named = |room: usize| -> Vec<String> {
        let mut names: Vec<_> = with_repeater_allowance(room, || resources_left_incomplete(&d, ALL)).files.into_iter().collect();
        names.sort_unstable();
        names
    };
    let cost = repeater_cost(&d, &distorted_repeater(900));
    assert_eq!(named(0), ["incomplete-high", "incomplete-low"], "no room");
    assert_eq!(named(cost), ["incomplete-high"], "room for one");
    assert_eq!(named(2 * cost), [""; 0], "room for both files");
}

/// Placed files take from the Repeater allowance before the replacement layers.
#[test]
fn replacement_layers_report_their_own_incomplete_effects() {
    let mut d = doc_with(distorted_repeater(900));
    let repeater_layers = d.layers.clone();
    let layer = d.layers[0].id;
    for (at, key) in [(1, "first"), (2, "second")] {
        let file = placed_repeater(&mut d, key, 700 + at as u64, Affine::IDENTITY);
        d.insert(Some(layer), at, file).unwrap();
    }
    let mut files_only = d.clone();
    files_only.remove(NodeId(900)).unwrap();
    let cost = repeater_cost(&d, &distorted_repeater(900));
    let incomplete = |layers, room| with_repeater_allowance(room, || layers_left_incomplete(&d, layers, ALL));
    assert_eq!(with_repeater_allowance(cost, || resources_left_incomplete(&d, ALL)).files, HashSet::from(["second".to_owned()]));
    assert!(incomplete(repeater_layers.clone(), cost));
    assert!(!incomplete(files_only.layers, cost));
    assert!(!incomplete(repeater_layers, 3 * cost));
}

/// A symbol whose art holds an instance of itself is placed until the depth limit, and the export
/// ends.
#[test]
fn placing_a_symbol_that_holds_itself_stops() {
    use craft_geom::Affine;
    let mut d = doc_with(instance(900, "Loop", Affine::IDENTITY));
    add_symbol(
        &mut d,
        "Loop",
        Node::group(NodeId(801), vec![Arc::new(moved_square(800)), Arc::new(instance(802, "Loop", Affine::translate((0.0, 1.0))))]),
    );
    let out = bake_document_placing_symbols(&d, true, ALL).unwrap();
    let mut lefts = vec![];
    out.node(NodeId(900)).unwrap().walk(&mut |n| {
        if let Some(b) = n.path_data().and_then(|p| p.bounds()) {
            assert!(n.appearance.has_drawn_fill() || n.appearance.has_drawn_stroke(), "every placed square draws: {b:?}");
            lefts.push(b.x0);
        }
    });
    assert!(lefts.len() > 1 && lefts.iter().all(|x| (x - 110.0).abs() < 1e-6), "{lefts:?}");
    let mut depth = 0;
    let mut n = out.node(NodeId(900)).unwrap();
    while let Some(next) = n.children().and_then(|ch| ch.last()) {
        n = next;
        depth += 1;
    }
    assert!(depth <= 3 * (vectorcraft_doc::depth::MAX_DEPTH + 1), "{depth}");
}

/// A dynamic symbol instance's own paint for an object of the art applies before the object's
/// effects are baked: a fill whose own Transform effect makes the square a group of pieces still
/// paints in the instance's red, and its sibling keeps the symbol's paint.
#[test]
fn placing_symbols_keeps_dynamic_instances_changes() {
    use craft_geom::Affine;
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let mut square = Node::path(NodeId(800), shapes::rectangle(Rect::new(10.0, 40.0, 20.0, 50.0)), Appearance::default_art());
    if let Some(AppearanceItem::Fill(f)) = square.appearance.items.iter_mut().find(|i| matches!(i, AppearanceItem::Fill(_))) {
        f.effects.push(fx("distort.transform", json!({"moveH": 100.0})));
    }
    let sibling = Node::path(NodeId(801), shapes::rectangle(Rect::new(10.0, 60.0, 20.0, 70.0)), Appearance::default_art());
    let mut inst = instance(900, "D", Affine::IDENTITY);
    inst.extras_mut().symbol_overrides = vec![vectorcraft_doc::SymbolOverride { path: vec![0], fill: Some(red.clone()), ..Default::default() }];
    let mut d = doc_with(inst);
    add_symbol(&mut d, "D", Node::group(NodeId(802), vec![Arc::new(square), Arc::new(sibling)]));
    d.symbols[0].dynamic = true;
    let out = bake_document_placing_symbols(&d, true, ALL).unwrap();
    let mut fills = vec![];
    out.node(NodeId(900)).unwrap().walk(&mut |n| {
        if n.path_data().is_some()
            && let Some(b) = n.geometric_bounds()
        {
            fills.push((b.x0.round(), b.y0.round(), n.appearance.fill_paint()));
        }
    });
    assert!(fills.contains(&(110.0, 40.0, red)), "{fills:?}");
    assert!(fills.contains(&(10.0, 60.0, Paint::solid(Color::WHITE))), "{fills:?}");
}

/// An instance whose fill stains its symbol's art places the art in its stained colors, with the
/// art's effects applied after the stain: a Transform moves the stained square and an Invert
/// inverts the stained color.
#[test]
fn placing_symbols_keeps_the_instances_stain() {
    use craft_geom::Affine;
    let blue = Color::rgb8(30, 90, 220);
    let mut inst = instance(900, "Mark", Affine::IDENTITY);
    inst.appearance = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0).into();
    inst.appearance.items.retain(|i| i.is_fill());
    if let AppearanceItem::Fill(f) = &mut inst.appearance.items[0] {
        f.opacity = 0.5;
    }
    let square =
        Node::path(NodeId(800), shapes::rectangle(Rect::new(10.0, 40.0, 20.0, 50.0)), Appearance::basic(Paint::solid(blue), Paint::None, 0.0));
    let stained = vectorcraft_doc::symbol_overrides::instance_art(&square, &inst).appearance.fill_paint().color().unwrap();
    assert_ne!(stained.to_hex(), blue.to_hex());
    let [r, g, b] = stained.to_rgb();
    let inverted = Color::rgb(1.0 - r, 1.0 - g, 1.0 - b);
    for (id, params, want) in [("distort.transform", json!({"moveH": 100.0}), stained), (crate::addons::color::INVERT, json!({}), inverted)] {
        let mut art = square.clone();
        art.appearance.effects.push(fx(id, params));
        let mut d = doc_with(inst.clone());
        add_symbol(&mut d, "Mark", art);
        let out = bake_document_placing_symbols(&d, true, ALL).unwrap();
        assert!(!is_instance(&out, 900), "{id}: the instance is placed");
        let mut fills = vec![];
        out.node(NodeId(900)).unwrap().walk(&mut |n| {
            if n.path_data().is_some() {
                fills.extend(n.appearance.fill_paint().color().map(|c| c.to_hex()));
            }
        });
        assert_eq!(fills, [want.to_hex()], "{id}");
    }
}

/// Every layer written (template layers are never written), with its masks and pattern tiles.
const ALL: WrittenLayers = WrittenLayers { hidden: true, non_printing: true, hidden_objects: false, masks: true, tiles: true };

fn is_instance(d: &Document, id: u64) -> bool {
    d.node(NodeId(id)).is_some_and(|n| matches!(n.kind, NodeKind::SymbolInstance { .. }))
}

/// The art placed for an export is counted as baked: the copies an effect makes count, so an
/// instance whose baked art passes what is left of the budget stays an instance, and the budget
/// holds the baked art of the instances placed, exactly.
#[test]
fn placing_symbols_counts_the_baked_art() {
    use craft_geom::Affine;
    let mut d = doc_with(instance(900, "S", Affine::IDENTITY));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, instance(901, "S", Affine::translate((0.0, 100.0)))).unwrap();
    add_symbol(&mut d, "S", gradient_copies(800));
    let all = bake(&d, Some((true, u64::MAX, ALL))).unwrap();
    let each = all.node(NodeId(900)).map_or(0, |n| n.count_with_masks() as u64);
    assert!(each > 2, "the instance's group, and the copies as objects of their own: {each}");
    assert_eq!(all.node(NodeId(901)).map(|n| n.count_with_masks() as u64), Some(each));
    let fits = bake(&d, Some((true, 2 * each, ALL))).unwrap();
    assert!(!is_instance(&fits, 900) && !is_instance(&fits, 901));
    let short = bake(&d, Some((true, 2 * each - 1, ALL))).unwrap();
    assert_eq!(usize::from(is_instance(&short, 900)) + usize::from(is_instance(&short, 901)), 1, "one instance stays as it is");
}

/// The baked art of an instance placed inside another's art is counted once: a budget of exactly
/// the outer instance's baked art places both.
#[test]
fn placing_symbols_counts_nested_art_once() {
    use craft_geom::Affine;
    let mut d = doc_with(instance(900, "Outer", Affine::IDENTITY));
    add_symbol(&mut d, "Inner", gradient_copies(800));
    add_symbol(&mut d, "Outer", Node::group(NodeId(801), vec![Arc::new(instance(802, "Inner", Affine::IDENTITY))]));
    let all = bake(&d, Some((true, u64::MAX, ALL))).unwrap();
    let total = all.node(NodeId(900)).map_or(0, |n| n.count_with_masks() as u64);
    let exact = bake(&d, Some((true, total, ALL))).unwrap();
    assert!(!is_instance(&exact, 900) && !is_instance(&exact, 802), "both are placed within {total}");
    let short = bake(&d, Some((true, total - 1, ALL))).unwrap();
    assert!(is_instance(&short, 900), "the outer instance stays as it is");
}

/// While an instance's art bakes, the art's own objects are held in the budget: an instance
/// nested in it whose art does not fit in what is left stays as it is, and the outer instance is
/// placed around it.
#[test]
fn placing_symbols_holds_the_outer_art_while_it_bakes() {
    use craft_geom::Affine;
    let mut d = doc_with(instance(900, "Outer", Affine::IDENTITY));
    add_symbol(&mut d, "Inner", Node::group(NodeId(803), vec![Arc::new(gradient_copies(800))]));
    let mut art: Vec<Arc<Node>> = (0..5)
        .map(|i| Arc::new(Node::path(NodeId(810 + i), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art())))
        .collect();
    art.push(Arc::new(instance(802, "Inner", Affine::IDENTITY)));
    let outer = Node::group(NodeId(801), art);
    // The outer instance's group around its art, with the inner instance left as it is.
    let around = 1 + outer.count_with_masks() as u64;
    add_symbol(&mut d, "Outer", outer);
    let all = bake(&d, Some((true, u64::MAX, ALL))).unwrap();
    let inner = all.node(NodeId(802)).map_or(0, |n| n.count_with_masks() as u64);
    assert!(inner > 2 && inner <= around, "the inner art alone fits: {inner} <= {around}");
    let out = bake(&d, Some((true, around, ALL))).unwrap();
    assert!(!is_instance(&out, 900) && is_instance(&out, 802), "the outer instance is placed around the inner one");
}

/// Art baked for an instance and then left out, because it passes the budget, still counts: an
/// instance after it whose art would fit in the budget alone stays as it is, and a budget with
/// room for both places both.
#[test]
fn placing_symbols_counts_the_art_it_drops() {
    use craft_geom::Affine;
    let mut d = doc_with(instance(901, "Small", Affine::IDENTITY));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, instance(900, "Big", Affine::IDENTITY)).unwrap();
    add_symbol(&mut d, "Big", gradient_copies(800));
    add_symbol(&mut d, "Small", moved_square(810));
    let all = bake(&d, Some((true, u64::MAX, ALL))).unwrap();
    let count = |id: u64| all.node(NodeId(id)).map_or(0, |n| n.count_with_masks() as u64);
    let (big, small) = (count(900), count(901));
    assert!(small < big, "{small} < {big}");
    let short = bake(&d, Some((true, big - 1, ALL))).unwrap();
    assert!(is_instance(&short, 900), "the big art passes {}", big - 1);
    assert!(is_instance(&short, 901), "the big art's {big} objects count, so the small art does not fit");
    let both = bake(&d, Some((true, big + small, ALL))).unwrap();
    assert!(!is_instance(&both, 900) && !is_instance(&both, 901));
}

/// Instances the export does not write are not placed and do not count against the budget: with
/// room for one instance's baked art, hidden instances, an instance in a hidden group, one on a
/// template layer, one on a layer that does not print and one on a hidden layer (when the export
/// leaves those layers out) come first and stay as they are, and the visible instance after them
/// is placed. An export that writes those layers places their instances first.
#[test]
fn placing_symbols_skips_instances_the_export_leaves_out() {
    use craft_geom::Affine;
    let mut d = doc_with(instance(900, "S", Affine::IDENTITY));
    add_symbol(&mut d, "S", gradient_copies(800));
    let each = bake(&d, Some((true, u64::MAX, ALL))).unwrap().node(NodeId(900)).map_or(0, |n| n.count_with_masks() as u64);
    let layer = d.layers[0].id;
    let mut hidden = instance(901, "S", Affine::IDENTITY);
    hidden.visible = false;
    let mut group = Node::group(NodeId(902), vec![Arc::new(instance(903, "S", Affine::IDENTITY))]);
    group.visible = false;
    for (i, n) in [hidden, group].into_iter().enumerate() {
        d.insert(Some(layer), i, n).unwrap();
    }
    let mut left_out = vec![];
    for (id, template, printable, visible) in [(910, true, true, true), (920, false, false, true), (930, false, true, false)] {
        let mut l = Node::layer(NodeId(id), &format!("L{id}"), vectorcraft_doc::LayerColor::Preset(0));
        if let NodeKind::Layer { template: t, printable: p, .. } = &mut l.kind {
            *t = template;
            *p = printable;
        }
        l.visible = visible;
        if let Some(ch) = l.children_mut() {
            ch.push(Arc::new(instance(id + 1, "S", Affine::IDENTITY)));
        }
        left_out.push(Arc::new(l));
    }
    d.layers.splice(0..0, left_out);
    let out = bake(&d, Some((true, each, WrittenLayers::default()))).unwrap();
    assert!(!is_instance(&out, 900), "the visible instance is placed within {each}");
    for id in [901, 903, 911, 921, 931] {
        assert!(is_instance(&out, id), "{id} stays as it is");
    }
    // An export that writes the layers that do not print, or the hidden layers, places that
    // layer's instance first; the template layer's instance is never placed.
    for (layers, first) in
        [(WrittenLayers { non_printing: true, ..WrittenLayers::default() }, 921), (WrittenLayers { hidden: true, ..WrittenLayers::default() }, 931)]
    {
        let out = bake(&d, Some((true, each, layers))).unwrap();
        assert!(!is_instance(&out, first) && is_instance(&out, 900) && is_instance(&out, 911), "{layers:?}");
    }
    // An export that writes hidden objects (SVG keeping hidden layers) places the hidden instance
    // first, and the instance in the hidden group would come next; the hidden layer's instance
    // stays, since that layer is still left out.
    let out = bake(&d, Some((true, each, WrittenLayers { hidden_objects: true, ..WrittenLayers::default() }))).unwrap();
    assert!(!is_instance(&out, 901), "the hidden instance is placed");
    for id in [900, 903, 911, 921, 931] {
        assert!(is_instance(&out, id), "{id} stays as it is");
    }
    // An export that writes the hidden layer with the hidden objects in it, and no other hidden art,
    // places the instance in that layer and the visible one.
    let by_layer = |l: &Node| WrittenLayers { hidden: !l.visible, hidden_objects: !l.visible, ..WrittenLayers::default() };
    let out = bake_document_placing_symbols_by_layer(&d, true, &by_layer).unwrap();
    for (id, stays) in [(900, false), (901, true), (903, true), (911, true), (921, true), (931, false)] {
        assert_eq!(is_instance(&out, id), stays, "{id}, by layer");
    }
}

/// `leaf` in `levels` groups, with ids from `id` up.
fn in_groups(id: u64, levels: u64, leaf: Node) -> Node {
    (0..levels).fold(leaf, |n, i| Node::group(NodeId(id + i), vec![Arc::new(n)]))
}

/// Run `f` on a thread with a stack of `bytes`, and give what it returns.
fn with_stack<T: Send>(bytes: usize, f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|s| {
        let thread = std::thread::Builder::new().stack_size(bytes).spawn_scoped(s, f).unwrap();
        thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

/// `d`'s objects of kind `is`, in its layers and the opacity masks there.
fn count_drawn(d: &Document, is: fn(&NodeKind) -> bool) -> usize {
    fn count(n: &Node, is: fn(&NodeKind) -> bool) -> usize {
        let mask = n.extras().mask.as_ref().map_or(0, |m| count(&m.art, is));
        usize::from(is(&n.kind)) + mask + n.children().into_iter().flatten().map(|c| count(c, is)).sum::<usize>()
    }
    d.layers.iter().map(|l| count(l, is)).sum()
}

/// The deepest document that can be drawn is baked in 900 KB of stack: the main thread has 1 MB on Windows, and
/// the app takes some of that before it bakes. Each object around another one keeps its frames on the stack.
#[test]
fn placing_symbols_down_to_the_drawn_depth_fits_a_small_stack() {
    use craft_geom::Affine;
    use vectorcraft_doc::depth::{DrawnHeights, MAX_DRAWN_DEPTH};
    let plain = |id: u64, n: Node| in_groups(id, 1, n);
    let painted = |id: u64, n: Node| {
        let mut group = in_groups(id, 1, n);
        group.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
        group
    };
    let masked = |id: u64, n: Node| masked_square(id, n, false);
    let bent = |id: u64, n: Node| {
        let mut around = envelope(n, false);
        around.id = NodeId(id);
        around
    };
    let united = |id: u64, n: Node| {
        let mut group = in_groups(id, 1, n);
        group.appearance.effects.push(fx("pathfinder.add", json!({})));
        group
    };
    let as_it_is = |_: u64, n: Node| n;
    let reshaped = |_: u64, mut n: Node| {
        n.appearance.effects.push(fx("path.offsetPath", json!({"offset": 1.0})));
        n
    };
    type Around<'a> = &'a dyn Fn(u64, Node) -> Node;
    // What is around each object in the symbols, what becomes of each instance there, how many groups E has
    // and which objects stay live. An envelope is one piece of art with all that it holds, so when that is a
    // level too deep, the instance on the layer stays.
    let cases: [(&str, Around, Around, u64, &[u64]); 7] = [
        ("groups", &plain, &as_it_is, 1, &[]),
        ("groups with a fill of their own", &painted, &as_it_is, 1, &[]),
        ("opacity masks", &masked, &as_it_is, 1, &[]),
        ("envelopes", &bent, &as_it_is, 0, &[]),
        ("envelopes whose art is a level too deep", &bent, &as_it_is, 1, &[900]),
        ("groups with a Pathfinder effect", &united, &as_it_is, 1, &[]),
        ("groups and reshaped instances", &plain, &reshaped, 1, &[]),
    ];
    for (what, around, placed, groups, left) in cases {
        // The instance on the layer is 2 deep, A to D each hold the next 31 objects down, and E holds a square
        // in a group: 2 + 4 × 31 + 2 = MAX_DRAWN_DEPTH.
        let mut d = doc_with(placed(900, instance(900, "A", Affine::IDENTITY)));
        for (i, (name, next)) in [("A", "B"), ("B", "C"), ("C", "D"), ("D", "E")].into_iter().enumerate() {
            let base = 1000 * (i as u64 + 1);
            let art = (0..30).fold(placed(base + 100, instance(base + 100, next, Affine::IDENTITY)), |n, i| around(base + i, n));
            add_symbol(&mut d, name, art);
        }
        add_symbol(&mut d, "E", in_groups(5000, groups, moved_square(5100)));
        assert_eq!(DrawnHeights::of(&d).deepest(&d.layers[0], 1) + 1, MAX_DRAWN_DEPTH + groups as usize, "{what}");
        let out = with_stack(900 << 10, || bake_document_placing_symbols(&d, true, ALL).unwrap());
        let mut live = vec![];
        for layer in &out.layers {
            vectorcraft_doc::swatches::walk_with_masks(layer, &mut |n| {
                if matches!(n.kind, NodeKind::SymbolInstance { .. } | NodeKind::Envelope { .. }) {
                    live.push(n.id.0);
                }
            });
        }
        assert_eq!(live, left, "{what}: the other instances are placed, and the other envelopes are their art");
        let drawn = count_drawn(&out, |kind| matches!(kind, NodeKind::Path { path, .. } if !path.is_empty()));
        assert_eq!(drawn > 0, left.is_empty(), "{what}: the square in E is drawn");
    }
}

/// Placed art is drawn no deeper than the document may draw: an instance whose art's effects add
/// a level past it stays an instance, and the instances around it are placed.
#[test]
fn placing_symbols_keeps_the_baked_art_within_the_drawn_depth() {
    use craft_geom::Affine;
    use vectorcraft_doc::depth::{DrawnHeights, MAX_DRAWN_DEPTH};
    // The instance on the layer is 2 deep; A to D each hold the next 31 objects down, and E's
    // square is 2 deep in its art: 2 + 4 × 31 + 2 = MAX_DRAWN_DEPTH.
    let mut d = doc_with(instance(900, "A", Affine::IDENTITY));
    for (i, (name, next)) in [("A", "B"), ("B", "C"), ("C", "D"), ("D", "E")].into_iter().enumerate() {
        let base = 1000 * (i as u64 + 1);
        add_symbol(&mut d, name, in_groups(base, 30, instance(base + 100, next, Affine::IDENTITY)));
    }
    add_symbol(&mut d, "E", in_groups(5000, 1, gradient_copies(5100)));
    assert!(!d.too_deep(None));
    assert_eq!(DrawnHeights::of(&d).deepest(&d.layers[0], 1), MAX_DRAWN_DEPTH);
    let out = bake_document_placing_symbols(&d, true, ALL).unwrap();
    // E's square becomes a group of copies, a level past the cap: E's instance stays.
    assert!(is_instance(&out, 4100), "E's instance stays as it is");
    assert!(!is_instance(&out, 900) && !is_instance(&out, 3100), "A to D are placed");
    assert!(DrawnHeights::of(&out).deepest(&out.layers[0], 1) <= MAX_DRAWN_DEPTH);
    // Without the chain above it, E's art is placed.
    let mut shallow = doc_with(instance(900, "E", Affine::IDENTITY));
    add_symbol(&mut shallow, "E", in_groups(5000, 1, gradient_copies(5100)));
    assert!(!is_instance(&bake_document_placing_symbols(&shallow, true, ALL).unwrap(), 900));
}

/// The art of a pattern's tile is drawn under the object it paints: an instance in the tile whose
/// art would pass the drawn depth there stays an instance.
#[test]
fn placing_symbols_in_a_tile_counts_the_depth_of_the_object_it_paints() {
    use craft_geom::Affine;
    use vectorcraft_doc::depth::{DrawnHeights, MAX_DRAWN_DEPTH};
    // The painted square is 2 deep and the tile's instance 3; A to D each hold the next 31 objects
    // down, and E's square is its art: 3 + 4 × 31 + 1 = MAX_DRAWN_DEPTH.
    let mut d = doc_with(patterned(700, "Tile"));
    d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(instance(900, "A", Affine::IDENTITY))]));
    for (i, (name, next)) in [("A", "B"), ("B", "C"), ("C", "D"), ("D", "E")].into_iter().enumerate() {
        let base = 1000 * (i as u64 + 1);
        add_symbol(&mut d, name, in_groups(base, 30, instance(base + 100, next, Affine::IDENTITY)));
    }
    add_symbol(&mut d, "E", gradient_copies(5100));
    assert_eq!(DrawnHeights::of(&d).deepest(&d.layers[0], 1), MAX_DRAWN_DEPTH);
    let out = bake_document_placing_symbols(&d, true, ALL).unwrap();
    let tile = &out.patterns[0].art[0];
    // E's square becomes a group of copies, a level past the cap.
    assert!(find(tile, 4100).is_some_and(|n| matches!(n.kind, NodeKind::SymbolInstance { .. })), "E's instance stays as it is");
    assert!(find(tile, 3100).is_some_and(|n| matches!(n.kind, NodeKind::Group { .. })), "D's instance is placed");
    assert!(DrawnHeights::of(&out).deepest(&out.layers[0], 1) <= MAX_DRAWN_DEPTH);
}

/// Art baked for an instance and then left out because it draws too deep still counts when the
/// baked art of a later instance is checked: that art fits before its effects add copies, but
/// not once they do.
#[test]
fn placing_symbols_counts_art_dropped_for_depth_against_later_baked_art() {
    use craft_geom::Affine;
    // The chain of placing_symbols_keeps_the_baked_art_within_the_drawn_depth, then F, whose
    // square becomes a group of copies once baked.
    let mut d = doc_with(instance(900, "A", Affine::IDENTITY));
    for (i, (name, next)) in [("A", "B"), ("B", "C"), ("C", "D"), ("D", "E")].into_iter().enumerate() {
        let base = 1000 * (i as u64 + 1);
        add_symbol(&mut d, name, in_groups(base, 30, instance(base + 100, next, Affine::IDENTITY)));
    }
    add_symbol(&mut d, "E", in_groups(5000, 1, gradient_copies(5100)));
    add_symbol(&mut d, "F", gradient_copies(6000));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 1, instance(901, "F", Affine::IDENTITY)).unwrap();
    let all = bake(&d, Some((true, u64::MAX, ALL))).unwrap();
    assert!(is_instance(&all, 4100) && !is_instance(&all, 900) && !is_instance(&all, 901));
    let count = |d: &Document, id: u64| d.node(NodeId(id)).map_or(0, |n| n.count_with_masks() as u64);
    let (a, f) = (count(&all, 900), count(&all, 901));
    // E's baked art, as placed where nothing above it draws deep.
    let mut shallow = doc_with(instance(4100, "E", Affine::IDENTITY));
    add_symbol(&mut shallow, "E", in_groups(5000, 1, gradient_copies(5100)));
    let e = count(&bake(&shallow, Some((true, u64::MAX, ALL))).unwrap(), 4100);
    assert!(f > 2, "F's copies are objects of their own: {f}");
    let short = bake(&d, Some((true, a + e + f - 1, ALL))).unwrap();
    assert!(!is_instance(&short, 900) && is_instance(&short, 4100), "A to D are placed, E is not");
    assert!(is_instance(&short, 901), "E's dropped {e} objects count, so F's baked {f} do not fit");
    let room = bake(&d, Some((true, a + e + f, ALL))).unwrap();
    assert!(!is_instance(&room, 900) && !is_instance(&room, 901));
}

/// Instance `id` of `symbol` with a geometry effect, so baking it reshapes its art.
fn offset_instance(id: u64, symbol: &str) -> Node {
    let mut n = instance(id, symbol, craft_geom::Affine::IDENTITY);
    n.appearance.effects.push(fx("path.offsetPath", json!({"offset": 1.0})));
    n
}

/// `n` baked as an instance inside another instance's art, with `spent` objects of nested symbol
/// art already baked: the baked object, and the objects counted after it, art baked and dropped
/// included.
fn bake_nested(d: &mut Document, n: &Node, spent: u64) -> (Option<Node>, u64) {
    INSTANCE_DEPTH.with(|c| c.set(1));
    NESTED_NODES.with(|c| c.set(spent));
    NESTED_DROPPED.with(|c| c.set(0));
    let out = bake_node(d, n);
    INSTANCE_DEPTH.with(|c| c.set(0));
    (out, NESTED_NODES.with(|c| c.replace(0)).saturating_add(NESTED_DROPPED.with(|c| c.replace(0))))
}

/// The object with id `id` in `n`'s subtree.
fn find(n: &Node, id: u64) -> Option<&Node> {
    if n.id == NodeId(id) {
        return Some(n);
    }
    n.children().into_iter().flatten().find_map(|c| find(c, id))
}

/// Is `n` an object other than a symbol instance?
fn baked(n: Option<&Node>) -> bool {
    n.is_some_and(|n| !matches!(n.kind, NodeKind::SymbolInstance { .. }))
}

/// An instance inside the art of another that is drawn before the effects around it reshape its art
/// counts toward the nested symbol art of the export, for an instance on its own and for one in a group
/// with an effect. Past that limit it stays an instance, also when the art around it bakes.
#[test]
fn instances_drawn_inside_the_art_of_others_count_toward_the_exports_limit() {
    let mut d = Document::new(400.0, 400.0);
    let square = Node::path(NodeId(803), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    add_symbol(&mut d, "Inner", Node::group(NodeId(804), vec![Arc::new(square)]));
    add_symbol(&mut d, "Outer", Node::group(NodeId(801), vec![Arc::new(offset_instance(802, "Inner"))]));
    let alone = offset_instance(900, "Outer");
    let mut group = Node::group(NodeId(950), vec![Arc::new(alone.clone())]);
    group.appearance.effects.push(fx("distort.transform", json!({"scaleH": 50, "scaleV": 50})));
    for (what, n) in [("alone", alone), ("in a group", group)] {
        let mut counted = |spent: u64| {
            NESTED_NODES.set(spent);
            NESTED_DROPPED.set(0);
            let counting = COUNTING.replace(true);
            let out = bake_node(&mut d, &n).unwrap_or_else(|| panic!("{what} is baked"));
            COUNTING.set(counting);
            assert!(baked(find(&out, 900)), "{what}: {out:?}");
            let inner = find(&out, 802);
            assert!(inner.is_some(), "{what}: the inner instance is gone: {out:?}");
            (baked(inner), NESTED_NODES.replace(0))
        };
        let (drawn, spent) = counted(0);
        assert!(drawn && spent >= 3, "{what}: {spent} objects of the inner art count");
        let max = crate::SYMBOL_ART_MAX_NODES;
        assert_eq!(counted(max - spent), (true, max), "{what}: room for all of it");
        assert_eq!(counted(max), (false, max), "{what}: no room");
    }
}

/// `n` with a color adjustment that makes its colors red.
fn shifted_to_red(n: Node) -> Node {
    with_effects(n, &[("adjust.shiftToColor", json!({"color": "#ff0000", "amount": 100, "preserveLightness": false}))])
}

/// `n` with a color adjustment that turns red to green.
fn hue_turned(n: Node) -> Node {
    with_effects(n, &[("adjust.hueSaturation", json!({"hue": 120}))])
}

/// The color adjustment of an instance or a group is baked into the art of the symbols nested in it, at
/// any depth, after the adjustment that a nested instance has itself: blue shifted to red is green once
/// the hue around it turns by 120 degrees.
#[test]
fn a_color_adjustment_is_baked_into_the_art_of_nested_instances() {
    let place = |id: u64, symbol: &str| instance(id, symbol, Affine::IDENTITY);
    let grouped = |n: Node| Node::group(NodeId(900), vec![Arc::new(n)]);
    for (what, n) in [
        ("an instance", hue_turned(place(900, "Outer"))),
        ("an instance around it", hue_turned(place(900, "Outermost"))),
        ("a group", hue_turned(grouped(shifted_to_red(place(901, "Square"))))),
        ("a group of a nested one", hue_turned(grouped(place(901, "Outermost")))),
    ] {
        let mut d = doc_with(n);
        add_symbol(&mut d, "Square", blue_square(800, 10.0));
        add_symbol(&mut d, "Outer", Node::group(NodeId(810), vec![Arc::new(shifted_to_red(place(811, "Square")))]));
        add_symbol(&mut d, "Outermost", Node::group(NodeId(820), vec![Arc::new(place(821, "Outer"))]));
        let out = bake_document(&d).unwrap();
        let mut found = vec![];
        out.node(NodeId(900)).unwrap().walk(&mut |c| match &c.kind {
            NodeKind::Path { .. } => found.push(c.appearance.fill_paint().color().unwrap().to_hex()),
            NodeKind::SymbolInstance { symbol, .. } => found.push(symbol.clone()),
            _ => {}
        });
        assert_eq!(found, ["#00ff00"], "{what}");
    }
}

/// The steps between a symbol instance and a path mix the paints that their keys have and are then
/// adjusted once, whichever key is nearer: by the group around the blend, after the keys' own adjustments.
#[test]
fn the_steps_between_an_instance_and_a_path_are_adjusted_once() {
    let red = || Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let plain = instance(901, "Square", Affine::IDENTITY);
    let stained = Node { appearance: red().into(), ..plain.clone() };
    let path = Node::path(NodeId(902), shapes::rectangle(Rect::new(200.0, 10.0, 220.0, 30.0)), red());
    let grouped = |id: u64, n: &Node| Node::group(NodeId(id), vec![Arc::new(n.clone())]);
    let (green, blue) = ("#00ff00", "#0000ff");
    for (what, blend, want) in [
        // The blue art of the instance without a fill turns red.
        ("an instance without a fill", three_steps(&plain, &path), ["#ff0000", green, green, green, green]),
        ("a red instance", three_steps(&stained, &path), [green; 5]),
        ("a red instance in a group", three_steps(&grouped(903, &stained), &grouped(904, &path)), [green; 5]),
        ("a group and a path", three_steps(&grouped(903, &stained), &path), [green; 5]),
        ("adjusted keys", three_steps(&hue_turned(stained.clone()), &hue_turned(path.clone())), [blue; 5]),
    ] {
        let mut d = doc_with(hue_turned(Node::group(NodeId(900), vec![Arc::new(blend)])));
        add_symbol(&mut d, "Square", blue_square(800, 10.0));
        let out = bake_document(&d).unwrap();
        let mut found = vec![];
        out.node(NodeId(900)).unwrap().walk(&mut |c| {
            if matches!(c.kind, NodeKind::Path { .. }) {
                found.push(c.appearance.fill_paint().color().unwrap().to_hex());
            }
        });
        assert_eq!(found, want, "{what}");
    }
}

/// A recolored instance inside the art of another counts toward the nested symbol art of the export, and
/// stays an instance once that is full. One in the art of its own symbol is left as an instance at the
/// depth limit.
#[test]
fn recolored_nested_instances_keep_to_the_limits_on_nested_art() {
    let mut d = Document::new(400.0, 400.0);
    add_symbol(&mut d, "Square", Node::group(NodeId(801), vec![Arc::new(blue_square(800, 10.0))]));
    let n = hue_turned(instance(811, "Square", Affine::IDENTITY));
    let max = crate::SYMBOL_ART_MAX_NODES;
    let (out, spent) = bake_nested(&mut d, &n, 0);
    assert!(baked(out.as_ref()) && spent >= 2, "{spent} objects count: {out:?}");
    assert!(baked(bake_nested(&mut d, &n, max - spent).0.as_ref()), "room for all of it");
    assert!(!baked(bake_nested(&mut d, &n, max).0.as_ref()), "no room");

    let mut d = doc_with(hue_turned(instance(900, "Cycle", Affine::IDENTITY)));
    let members = vec![Arc::new(blue_square(800, 10.0)), Arc::new(instance(802, "Cycle", Affine::IDENTITY))];
    add_symbol(&mut d, "Cycle", Node::group(NodeId(801), members));
    let out = bake_document(&d).unwrap();
    let (mut squares, mut instances) = (0, 0);
    out.node(NodeId(900)).unwrap().walk(&mut |c| {
        squares += usize::from(matches!(c.kind, NodeKind::Path { .. }));
        instances += usize::from(matches!(c.kind, NodeKind::SymbolInstance { .. }));
    });
    assert_eq!(instances, 1, "the innermost one stays");
    assert!((1..=vectorcraft_doc::depth::MAX_DEPTH + 1).contains(&squares), "{squares} squares");
}

/// An instance inside the art of another whose art either limit refuses before it is made takes nothing
/// from the other limit: one the group's total has no room for leaves the export's count as it was, and
/// one the export has no room for leaves the group's total to the next instance. One whose mask is not
/// drawn, with no more members to visit, leaves both as they were.
#[test]
fn an_instance_that_one_limit_refuses_takes_nothing_from_the_other() {
    let mut d = Document::new(400.0, 400.0);
    let square = Node::path(NodeId(803), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    add_symbol(&mut d, "Inner", Node::group(NodeId(804), vec![Arc::new(square)]));
    let inner = offset_instance(802, "Inner");
    let nodes = crate::reshape::instance_art_nodes(&d, &inner).unwrap();
    let made = crate::reshape::own_effects_art(Some(&d), &inner).unwrap().count_with_masks() as u64;
    let room = made.max(nodes);
    assert!(2 * nodes > room, "{nodes} and {made} objects: not enough room for two");
    // Is `n` drawn as a member, inside the art of another symbol, with `spent` nested objects counted?
    let drawn_member = |n: &Node, spent: u64| {
        NESTED_NODES.set(spent);
        NESTED_DROPPED.set(0);
        let counting = COUNTING.replace(true);
        let mut group = Node::group(NodeId(950), vec![Arc::new(n.clone())]);
        crate::group::in_symbols(&["Outer".to_string()], || crate::group::members_as_drawn(Some(&d), &mut group));
        COUNTING.set(counting);
        let member = find(&group, 802);
        assert!(member.is_some(), "the instance is gone: {group:?}");
        (baked(member), NESTED_NODES.replace(0))
    };
    let drawn = |spent: u64| drawn_member(&inner, spent);
    assert_eq!(crate::group::with_placed_room(nodes - 1, || drawn(5)), (false, 5), "no room in the group");
    let max = crate::SYMBOL_ART_MAX_NODES;
    let (refused, next) = crate::group::with_placed_room(room, || (drawn(max), drawn(0)));
    assert_eq!(refused, (false, max), "no room in the export");
    assert!(next.0 && next.1 >= nodes, "the next instance has its room: {next:?}");
    let mut shade = Node::path(NodeId(805), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    shade.appearance.effects.push(fx("path.offsetPath", json!({"offset": 1.0})));
    let mut masked = inner.clone();
    masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask { linked: true, ..vectorcraft_doc::OpacityMask::new(shade, true) }));
    let (refused, next) = crate::group::with_placed_room(room, || {
        // The one visit left is for the instance itself.
        (crate::group::with_members_left(1, || drawn_member(&masked, 5)), drawn(0))
    });
    assert_eq!(refused, (false, 5), "the mask has no visits left");
    assert!(next.0 && next.1 >= nodes, "the next instance has its room after it: {next:?}");
}

/// The instances in the repeats with effects of a group that keeps its type share one total: with room
/// for the art of one of them, the other stays an instance, and the type stays type either way.
#[test]
fn the_instances_in_the_live_members_of_a_group_that_keeps_its_type_share_one_total() {
    if skip_without_craft_fonts() {
        return;
    }
    let mut d = Document::new(400.0, 400.0);
    let square = Node::path(NodeId(803), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    add_symbol(&mut d, "Inner", Node::group(NodeId(804), vec![Arc::new(square)]));
    let inner = offset_instance(802, "Inner");
    let nodes = crate::reshape::instance_art_nodes(&d, &inner).unwrap();
    let made = crate::reshape::own_effects_art(Some(&d), &inner).unwrap().count_with_masks() as u64;
    assert!(nodes > 0);
    let repeat = |id: u64| {
        let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(inner.clone())], 0.0, 0.0);
        if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
            (*rows, *cols) = (1, 1);
        }
        let mut n = Node::new(NodeId(id), NodeKind::Repeat(grid));
        n.appearance.effects.push(fx("distort.transform", json!({"scaleH": 50, "scaleV": 50})));
        Arc::new(n)
    };
    let mut group = Node::group(NodeId(950), vec![Arc::new(type_node(60)), repeat(951), repeat(952)]);
    group.appearance.effects.push(fx("distort.transform", json!({"moveH": 200})));
    // How many type objects and how many instances are left in the group.
    let left = |room: u64| {
        let art = crate::group::starting_with_placed_room(room, || container_keeping_type(&d, &group)).expect("the group keeps its type");
        let (mut text, mut instances) = (0, 0);
        art.walk(&mut |c| {
            text += usize::from(matches!(c.kind, NodeKind::Text(_)));
            instances += usize::from(matches!(c.kind, NodeKind::SymbolInstance { .. }));
        });
        (text, instances)
    };
    assert_eq!(left(crate::SYMBOL_ART_MAX_NODES), (1, 0), "room for both");
    assert_eq!(left(made.max(nodes) + nodes - 1), (1, 1), "room for one");
}

/// In a group that keeps its type, type whose own Transform effect turns its Rasterize image keeps the
/// place of that image, as on the canvas: its art has the Transform effects after the Rasterize effect.
#[test]
fn rasterized_type_beside_type_that_stays_type_keeps_the_place_of_its_image() {
    if skip_without_craft_fonts() {
        return;
    }
    let d = Document::new(400.0, 400.0);
    let mut rastered = type_node(61);
    rastered.appearance.effects = vec![fx(crate::RASTERIZE, json!({})), fx("distort.transform", json!({"rotate": 90}))];
    let mut group = Node::group(NodeId(950), vec![Arc::new(type_node(60)), Arc::new(rastered)]);
    group.appearance.effects.push(fx("distort.transform", json!({"moveH": 200})));
    let art = drawn_container_before_raster(&d, &group).expect("the group is drawn");
    let (mut kept, mut images) = (0, vec![]);
    art.walk(&mut |c| {
        kept += usize::from(c.id == NodeId(60) && matches!(c.kind, NodeKind::Text(_)));
        if c.appearance.effects.iter().any(|e| e.id == crate::RASTERIZE) {
            images.push(c.appearance.effects.iter().map(|e| e.id.clone()).collect::<Vec<_>>());
        }
    });
    assert_eq!(kept, 1, "the plain type stays type");
    let [image] = images.as_slice() else { panic!("one image, not {images:?}") };
    assert_eq!(image[..2], [crate::RASTERIZE, "distort.transform"]);
}

/// A blend, a repeat and an envelope that the generation budget refuses stay as they are beside type
/// that a Transform effect on the group, or on the group around it, moves. The copies that a Transform
/// effect makes have no such object.
#[test]
fn live_objects_that_are_refused_beside_moved_type_stay_live() {
    use vectorcraft_doc::live::{is_live, with_generation_budget};

    if skip_without_craft_fonts() {
        return;
    }
    let square = |id: u64, x: f64| {
        let path = shapes::rectangle(Rect::new(x, 100.0, x + 10.0, 110.0));
        Arc::new(Node::path(NodeId(id), path, Appearance::default_art()))
    };
    let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(1), ..Default::default() };
    let blend = NodeKind::Blend { children: vec![square(901, 0.0), square(902, 100.0)], spec: Box::new(spec) };
    let repeat = NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(vec![square(903, 0.0)], 5.0, 5.0));
    let warp = vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
    let envelope = NodeKind::Envelope {
        content: vec![square(904, 0.0)],
        kind: Box::new(warp),
        frame: Box::new(Affine::IDENTITY),
        options: Default::default(),
        fidelity: 0.0,
        editing: false,
    };
    let d = Document::new(400.0, 400.0);
    for (what, kind) in [("blend", blend), ("repeat", repeat), ("envelope", envelope)] {
        let live = Arc::new(Node::new(NodeId(951), kind));
        let inner = Node::group(NodeId(950), vec![Arc::new(type_node(60)), Arc::clone(&live)]);
        let around = Node::group(NodeId(952), vec![Arc::new(inner.clone())]);
        // The live objects left in the art, and how far each type object in it has moved.
        let art = |group: &Node, copies: usize| {
            let mut group = group.clone();
            group.appearance.effects.push(fx("distort.transform", json!({"moveH": 200, "copies": copies})));
            let art = with_generation_budget(0, || container_keeping_type(&d, &group)).expect("the group keeps its type");
            let (mut kept, mut moves) = (vec![], vec![]);
            art.walk(&mut |c| {
                if let NodeKind::Text(t) = &c.kind {
                    moves.push(t.xf.as_coeffs()[4].round() as i64 - 20);
                } else if is_live(c) {
                    kept.push(c.clone());
                }
            });
            (kept, moves)
        };
        for group in [&inner, &around] {
            let (kept, moves) = art(group, 0);
            assert_eq!(kept, std::slice::from_ref(live.as_ref()), "{what}");
            assert_eq!(moves, [200], "{what}");
        }
        let (kept, moves) = art(&inner, 1);
        assert_eq!((kept.len(), moves.len()), (0, 2), "{what}: the type and its copy");
    }
}

/// The art of an instance in the Repeat of a group whose type is outlined counts once toward an
/// export's limit on nested symbol art, as it does in the group without the type: the group is
/// evaluated a second time after no type in it could stay type.
#[test]
fn nested_symbol_art_beside_type_that_is_outlined_counts_once() {
    let mut d = Document::new(400.0, 400.0);
    let square = Node::path(NodeId(803), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    add_symbol(&mut d, "Inner", Node::group(NodeId(804), vec![Arc::new(square.clone())]));
    let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(offset_instance(802, "Inner"))], 0.0, 0.0);
    if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
        (*rows, *cols) = (1, 1);
    }
    let mut repeat = Node::new(NodeId(951), NodeKind::Repeat(grid));
    repeat.appearance.effects.push(fx("distort.transform", json!({"scaleH": 50, "scaleV": 50})));
    let mut counted = |beside: Node| {
        // A group with an effect of its own outlines the type in it.
        let mut inner = Node::group(NodeId(952), vec![Arc::new(beside)]);
        inner.appearance.effects.push(fx("path.offsetPath", json!({"offset": 1.0})));
        let mut group = Node::group(NodeId(950), vec![Arc::new(inner), Arc::new(repeat.clone())]);
        group.appearance.effects.push(fx("distort.transform", json!({"moveH": 200})));
        let (out, counted) = counting_nested(|| {
            INSTANCE_DEPTH.set(1);
            let out = bake_node(&mut d, &group);
            INSTANCE_DEPTH.set(0);
            out
        });
        assert!(out.is_some(), "the group is baked");
        counted
    };
    let once = counted(square);
    assert!(once.0 > 0 && once.1 == 0, "{once:?}");
    assert_eq!(counted(type_node(60)), once);
}

/// The art of an instance in the Repeat of a group that keeps its type counts as much toward an
/// export's limit on nested symbol art when the group's copies carry crop marks, or crop marks go
/// around all of them, as without crop marks: the group's art is made once more only to find the marks.
#[test]
fn nested_symbol_art_beside_copies_with_crop_marks_counts_once() {
    if skip_without_craft_fonts() {
        return;
    }
    let mut d = Document::new(800.0, 400.0);
    let square = Node::path(NodeId(803), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    add_symbol(&mut d, "Inner", Node::group(NodeId(804), vec![Arc::new(square)]));
    let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(offset_instance(802, "Inner"))], 0.0, 0.0);
    if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
        (*rows, *cols) = (1, 1);
    }
    let mut repeat = Node::new(NodeId(951), NodeKind::Repeat(grid));
    repeat.appearance.effects.push(fx("distort.transform", json!({"scaleH": 50, "scaleV": 50})));
    // Without crop marks, with them on each copy, and with them around both copies.
    let mut counted = |around: usize| {
        let mut group = Node::group(NodeId(950), vec![Arc::new(type_node(60)), Arc::new(repeat.clone())]);
        let crop_marks = || fx(crate::CROP_MARKS, json!({}));
        group.appearance.effects = vec![fx("distort.transform", json!({"moveH": 400, "copies": 1}))];
        match around {
            2 => group.appearance.effects.insert(0, crop_marks()),
            1 => group.appearance.effects.push(crop_marks()),
            _ => {}
        }
        let (out, counted) = counting_nested(|| {
            INSTANCE_DEPTH.set(1);
            let out = bake_node(&mut d, &group);
            INSTANCE_DEPTH.set(0);
            out
        });
        let (mut text, mut marks) = (0, 0);
        out.expect("the group is baked").walk(&mut |c| {
            text += usize::from(matches!(c.kind, NodeKind::Text(_)));
            marks += usize::from(c.name.as_deref() == Some(vectorcraft_doc::marks::TrimMarks::GROUP_NAME));
        });
        assert_eq!((text, marks), (2, around), "both copies stay type");
        counted
    };
    let plain = counted(0);
    assert!(plain.0 > 0 && plain.1 == 0, "{plain:?}");
    assert_eq!(counted(2), plain, "marks on each copy");
    assert_eq!(counted(1), plain, "marks around both copies");
}

/// Clip group 704 whose clipping path is `region`, clipping instance 705 of the symbol "Drawn".
fn clipping_to(region: Node) -> Node {
    let clipped = instance(705, "Drawn", craft_geom::Affine::IDENTITY);
    let mut group = Node::group(NodeId(704), vec![Arc::new(region), Arc::new(clipped)]);
    group.set_clips(true);
    group
}

/// The first clip group in object `id` of `d`.
fn clip_group(d: &Document, id: u64) -> Node {
    let mut found = None;
    d.node(NodeId(id)).unwrap().walk(&mut |n| {
        if found.is_none() && n.clips() {
            found = Some(n.clone());
        }
    });
    found.unwrap_or_else(|| panic!("object {id} holds a clip group"))
}

/// The region a clip group clips to is the same in an export as on the canvas when its clipping path
/// is a group of a square and a symbol instance: an instance with a Transform effect of its own, one
/// of a symbol whose art has an effect, and one in a group with a live Pathfinder. So it is with the
/// clip group on a layer, with a Transform effect of its own and in the art of a symbol. The clipped
/// instance becomes art each time.
#[test]
fn an_instance_in_a_clipping_path_adds_nothing_to_the_exported_region() {
    use craft_geom::Affine;
    let square = Rect::new(0.0, 0.0, 10.0, 10.0);
    let region_box = |clip: &Node| crate::clip_outline(clip).unwrap().0.bounding_box();
    let transform = || fx("distort.transform", json!({"moveH": 100.0}));
    for case in ["own effect", "symbol with an effect", "Pathfinder"] {
        let mut member = instance(701, if case == "own effect" { "Plain" } else { "Drawn" }, Affine::IDENTITY);
        if case == "own effect" {
            member.appearance.effects.push(transform());
        }
        let path = Node::path(NodeId(700), shapes::rectangle(square), Appearance::default_art());
        let mut region = Node::group(NodeId(703), vec![Arc::new(path), Arc::new(member)]);
        if case == "Pathfinder" {
            region.appearance.effects.push(fx("pathfinder.add", json!({})));
        }
        assert!(near_rect(region_box(&region), square), "{case}: the canvas clips to the square");
        for place in ["layer", "moved clip group", "symbol"] {
            let mut group = clipping_to(region.clone());
            let mut want = square;
            if place == "moved clip group" {
                group.appearance.effects.push(transform());
                want = want + Vec2::new(100.0, 0.0);
            }
            let (mut d, id) = if place == "symbol" {
                let mut d = doc_with(instance(900, "Holder", Affine::IDENTITY));
                add_symbol(&mut d, "Holder", group);
                (d, 900)
            } else {
                (doc_with(group), 704)
            };
            add_symbol(&mut d, "Drawn", moved_square(800));
            add_symbol(&mut d, "Plain", Node::path(NodeId(801), shapes::rectangle(Rect::new(50.0, 0.0, 60.0, 90.0)), Appearance::default_art()));
            let out = bake_document_placing_symbols(&d, true, ALL).unwrap();
            let group = clip_group(&out, id);
            let clip = &group.children().unwrap()[0];
            assert!(near_rect(region_box(clip), want), "{case}, {place}: {:?}", region_box(clip));
            // A Pathfinder leaves only its result.
            let member = find(clip, 701);
            assert_eq!(member.is_some(), case != "Pathfinder", "{case}, {place}");
            assert!(!baked(member), "{case}, {place}: the instance in the clipping path stays");
            assert!(baked(find(&group, 705)), "{case}, {place}: the clipped instance becomes art");
        }
    }
}

/// A placed document whose read file is a 40 by 20 pt artboard showing only a 10 by 5 pt box, with
/// its frame's top left corner at (`x`, 0). The read file is cached under `key`, which each test
/// chooses for itself.
fn placed_with_small_art(key: &str, id: u64, x: f64) -> Node {
    let p = vectorcraft_doc::PlacedDocument {
        link: vectorcraft_doc::LinkInfo::new("/art/small.vectorcraft"),
        key: key.into(),
        bounding: false,
        page_box: Default::default(),
        width: 40.0,
        height: 20.0,
        xf: craft_geom::Affine::translate((x, 0.0)),
        placement: Default::default(),
    };
    let art = Node::path(NodeId(1), shapes::rectangle(Rect::new(10.0, 5.0, 20.0, 10.0)), Appearance::default_art());
    let read = (Document::new(40.0, 20.0), Node::group(NodeId(0), vec![Arc::new(art)]), Rect::new(0.0, 0.0, 40.0, 20.0));
    // An export finds the read by the buffer that `doc_with` stores.
    vectorcraft_doc::placed_document::prime(&p, crate::tests::empty_file().bytes, read);
    Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(p)))
}

/// The region a clip group clips to is the same in an export as on the canvas when its clipping path
/// is a group of a square and a placed document: the placed document's frame counts, not its
/// smaller art. So it is with a Transform effect of the placed document's own, with one of the
/// group, which also holds a blend of placed documents, with a live Pathfinder, with none of these,
/// and with a Transform effect of the clip group.
#[test]
fn a_placed_document_in_a_clipping_path_exports_the_region_of_its_frame() {
    let region_box = |clip: &Node| crate::clip_outline(clip).unwrap().0.bounding_box();
    let transform = || fx("distort.transform", json!({"moveH": 100.0}));
    for (case, want) in [
        ("plain", Rect::new(0.0, 0.0, 90.0, 20.0)),
        ("own effect", Rect::new(0.0, 0.0, 190.0, 20.0)),
        ("group effect", Rect::new(100.0, 0.0, 190.0, 20.0)),
        ("blend in a group with an effect", Rect::new(100.0, 0.0, 290.0, 20.0)),
        ("Pathfinder", Rect::new(0.0, 0.0, 90.0, 20.0)),
    ] {
        let mut member = placed_with_small_art("clip-frame-export", 701, 50.0);
        if case == "own effect" {
            member.appearance.effects.push(transform());
        } else if case.starts_with("blend") {
            let children = vec![Arc::new(member), Arc::new(placed_with_small_art("clip-frame-export", 702, 150.0))];
            member = Node::new(NodeId(706), NodeKind::Blend { children, spec: Default::default() });
        }
        let square = Node::path(NodeId(700), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let mut region = Node::group(NodeId(703), vec![Arc::new(member), Arc::new(square)]);
        if case.contains("group") {
            region.appearance.effects.push(transform());
        } else if case == "Pathfinder" {
            region.appearance.effects.push(fx("pathfinder.add", json!({})));
        }
        assert!(near_rect(region_box(&region), want), "{case}, canvas: {:?}", region_box(&region));
        for moved in [false, true] {
            let mut group = clipping_to(region.clone());
            let mut want = want;
            if moved {
                group.appearance.effects.push(transform());
                want = want + Vec2::new(100.0, 0.0);
            }
            let mut d = doc_with(group);
            add_symbol(&mut d, "Drawn", moved_square(800));
            let out = bake_document(&d).unwrap_or(d);
            let art = crate::expand_live_deep(Some(&out), &clip_group(&out, 704));
            let clip = &art.children().unwrap()[0];
            assert!(near_rect(region_box(clip), want), "{case}, moved {moved}: {:?}", region_box(clip));
        }
    }
}

/// A compound shape in a clipping path cuts out the frames of the placed documents in a member whose
/// shape mode is Subtract, alone and in a blend, on the canvas and in an export.
#[test]
fn a_compound_shape_that_clips_subtracts_the_frames_of_placed_documents() {
    let region_box = |clip: &Node| crate::clip_outline(clip).unwrap().0.bounding_box();
    for blend in [false, true] {
        let mut member = placed_with_small_art("clip-frame-subtract", 701, 50.0);
        if blend {
            let children = vec![Arc::new(member), Arc::new(placed_with_small_art("clip-frame-subtract", 702, 150.0))];
            member = Node::new(NodeId(706), NodeKind::Blend { children, spec: Default::default() });
        }
        member.extras_mut().shape_mode = vectorcraft_doc::ShapeMode::Subtract;
        let square = Node::path(NodeId(700), shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 20.0)), Appearance::default_art());
        let mut region = Node::group(NodeId(703), vec![Arc::new(square), Arc::new(member)]);
        region.extras_mut().compound_shape = true;
        let want = Rect::new(0.0, 0.0, 50.0, 20.0);
        assert!(near_rect(region_box(&region), want), "blend {blend}, canvas: {:?}", region_box(&region));
        let out = bake_document(&doc_with(clipping_to(region))).unwrap();
        let art = crate::expand_live_deep(Some(&out), &clip_group(&out, 704));
        let clip = &art.children().unwrap()[0];
        assert!(near_rect(region_box(clip), want), "blend {blend}, exported: {:?}", region_box(clip));
    }
}

/// The area `clip` clips to.
fn region_area(clip: &Node) -> f64 {
    crate::clip_outline(clip).unwrap().0.area().abs()
}

/// A repeat that clips and holds a compound shape clips to the area that shape leaves and to the
/// frame of the placed document beside it, whose Transform effect scales the frame once. A placed
/// document that a clip group in the compound shape clips takes part as its art, as it does without
/// the repeat.
#[test]
fn a_placed_document_beside_a_compound_shape_in_a_clipping_repeat_clips_by_its_frame() {
    let rect = |id: u64, x: f64| Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, 90.0, 20.0)), Appearance::default_art());
    let mut cut = rect(711, 45.0);
    cut.extras_mut().shape_mode = vectorcraft_doc::ShapeMode::Subtract;
    let mut shape = Node::group(NodeId(712), vec![Arc::new(rect(710, 0.0)), Arc::new(cut)]);
    shape.extras_mut().compound_shape = true;
    let mut placed = placed_with_small_art("clip-frame-beside-shape", 701, 200.0);
    placed.appearance.effects.push(fx("distort.transform", json!({"scaleH": 50.0, "scaleV": 50.0})));
    let repeated = |n: Node| {
        let mut cell = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(n)], 0.0, 0.0);
        if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut cell.kind {
            (*rows, *cols) = (1, 1);
        }
        Node::new(NodeId(713), NodeKind::Repeat(cell))
    };
    let got = region_area(&repeated(Node::group(NodeId(703), vec![Arc::new(shape), Arc::new(placed)])));
    // 45 x 20 of the shape, and the 40 x 20 frame at half its size.
    assert!((got - 1_100.0).abs() < 0.1, "{got}");
    let mut clipping = Node::group(NodeId(714), vec![Arc::new(rect(715, 80.0)), Arc::new(placed_with_small_art("clip-frame-clipped", 716, 0.0))]);
    clipping.set_clips(true);
    clipping.extras_mut().shape_mode = vectorcraft_doc::ShapeMode::Subtract;
    let mut shape = Node::group(NodeId(717), vec![Arc::new(rect(718, 0.0)), Arc::new(clipping)]);
    shape.extras_mut().compound_shape = true;
    // Without the 10 x 20 clipping path and the 10 x 5 art of the 40 x 20 document.
    for (what, clip) in [("alone", shape.clone()), ("in a repeat", repeated(shape.clone()))] {
        let got = region_area(&clip);
        assert!((got - 1_550.0).abs() < 0.1, "{what}: {got}");
    }
    // An envelope that bends nothing far.
    let envelope = NodeKind::Envelope {
        content: vec![Arc::new(shape)],
        kind: Box::new(vectorcraft_doc::live::EnvelopeKind::Warp {
            style: "arc".into(),
            bend: 1.0,
            h: 0.0,
            v: 0.0,
            horizontal: true,
            version: vectorcraft_doc::live::WARP_NET,
        }),
        frame: Box::new(craft_geom::Affine::IDENTITY),
        options: Default::default(),
        fidelity: 100.0,
        editing: false,
    };
    let got = region_area(&Node::new(NodeId(719), envelope));
    assert!((got - 1_550.0).abs() < 100.0, "in an envelope: {got}");
}

/// The area where an Intertwine raises a member is no shape of a compound shape that clips, also when
/// the Intertwine holds a placed document: subtracted from a 90 x 20 pt rectangle, it leaves the 50 pt that
/// its members do not cover. An envelope around the compound shape marks the raised copy as well.
#[test]
fn an_intertwine_with_a_placed_document_leaves_raised_areas_out_of_a_clipping_compound_shape() {
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions, WARP_NET};
    let rect = |id: u64, x0: f64, x1: f64| Node::path(NodeId(id), shapes::rectangle(Rect::new(x0, 0.0, x1, 20.0)), Appearance::default_art());
    let region = |raised: bool| {
        let mut square = rect(702, 60.0, 70.0);
        if raised {
            square.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(20.0, -10.0, 65.0, 30.0))));
        }
        let children = vec![Arc::new(square), Arc::new(placed_with_small_art("clip-frame-intertwine", 701, 50.0))];
        let mut woven = Node::new(NodeId(706), NodeKind::Intertwine { children });
        woven.extras_mut().shape_mode = vectorcraft_doc::ShapeMode::Subtract;
        let mut region = Node::group(NodeId(703), vec![Arc::new(rect(700, 0.0, 90.0)), Arc::new(woven)]);
        region.extras_mut().compound_shape = true;
        region
    };
    for raised in [false, true] {
        let got = region_area(&region(raised));
        assert!((got - 1_000.0).abs() < 0.1, "raised {raised}: {got}");
        let envelope = NodeKind::Envelope {
            content: vec![Arc::new(region(raised))],
            kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: WARP_NET }),
            frame: Box::new(craft_geom::Affine::IDENTITY),
            options: EnvelopeOptions::default(),
            fidelity: 50.0,
            editing: false,
        };
        let framed = Node::new(NodeId(707), envelope).with_placed_frames(None).unwrap();
        let mut marked = 0;
        framed.walk(&mut |n| marked += usize::from(n.extras().raised_copy));
        assert_eq!(marked, usize::from(raised), "in an envelope");
    }
}

/// Area type beside a placed document in a clipping envelope with an effect clips by its glyphs in an
/// export, as on the canvas: the paint of its frame is not part of the region.
#[test]
fn painted_area_type_beside_a_clipping_placed_document_clips_by_its_glyphs() {
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
    use vectorcraft_doc::text::{CharStyle, TextKind, TextObject};
    use vectorcraft_text::test_fonts::{HEIGHT_FAMILY, height_font};
    vectorcraft_text::FontDb::global().add_font(height_font(true).unwrap());
    let style = CharStyle { font_family: HEIGHT_FAMILY.into(), size: 20.0, ..Default::default() };
    let mut area = TextObject::point(Point::new(0.0, 40.0), "II", style);
    area.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 30.0, 300.0, 200.0)) };
    area.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
    let placed = placed_with_small_art("clip-frame-beside-type", 701, 0.0);
    let content = vec![Arc::new(placed), Arc::new(Node::new(NodeId(702), NodeKind::Text(Box::new(area))))];
    let mut envelope = Node::new(
        NodeId(703),
        NodeKind::Envelope {
            content,
            kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 10.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
            frame: Box::new(craft_geom::Affine::IDENTITY),
            options: EnvelopeOptions::default(),
            fidelity: 50.0,
            editing: false,
        },
    );
    envelope.appearance.effects.push(fx("distort.transform", json!({"moveH": 100.0})));
    let region = |clip: &Node| crate::clip_outline(clip).unwrap().0;
    let want = region(&envelope);
    let out = bake_document(&doc_with(clipping_to(envelope))).unwrap();
    let art = crate::expand_live_deep(Some(&out), &clip_group(&out, 704));
    let got = region(&art.children().unwrap()[0]);
    let (g, w) = (got.bounding_box(), want.bounding_box());
    assert!([(g.x0, w.x0), (g.y0, w.y0), (g.x1, w.x1), (g.y1, w.y1)].iter().all(|(a, b)| (a - b).abs() < 0.05), "exported {g:?}, canvas {w:?}");
    assert!((got.area().abs() - want.area().abs()).abs() < 5.0, "exported {}, canvas {}", got.area(), want.area());
}

/// An Outline Stroke effect without a width on type beside a placed document gives the region of the
/// characters' strokes, 6 pt wide here, in a clipping group with an effect, on the canvas and in an
/// export.
#[test]
fn outline_stroke_on_type_beside_a_clipping_placed_document_takes_the_characters_stroke() {
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
    use vectorcraft_doc::text::CharStyle;
    use vectorcraft_text::test_fonts::{HEIGHT_FAMILY, height_font};
    vectorcraft_text::FontDb::global().add_font(height_font(true).unwrap());
    let stroke = Paint::solid(Color::BLACK);
    let style = CharStyle { font_family: HEIGHT_FAMILY.into(), size: 20.0, stroke, stroke_width: 6.0, ..Default::default() };
    let clipping = |outlined: bool| {
        let mut text = Node::new(NodeId(702), NodeKind::Text(Box::new(TextObject::point(Point::new(0.0, 60.0), "II", style.clone()))));
        if outlined {
            text.appearance.effects.push(fx("path.outlineStroke", json!({})));
        }
        let content = vec![Arc::new(placed_with_small_art("clip-frame-outlined-type", 701, 0.0)), Arc::new(text)];
        let kind = NodeKind::Envelope {
            content,
            kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 10.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
            frame: Box::new(craft_geom::Affine::IDENTITY),
            options: EnvelopeOptions::default(),
            fidelity: 50.0,
            editing: false,
        };
        let mut group = Node::group(NodeId(706), vec![Arc::new(Node::new(NodeId(703), kind))]);
        group.appearance.effects.push(fx("distort.transform", json!({"moveH": 100.0})));
        group
    };
    let region = |clip: &Node| crate::clip_outline(clip).unwrap().0.bounding_box();
    let (letters, canvas) = (region(&clipping(false)), region(&clipping(true)));
    assert!(canvas.y1 > letters.y1 + 2.0, "half of 6 pt, not of 1 pt, below the letters: {canvas:?}, letters {letters:?}");
    let out = bake_document(&doc_with(clipping_to(clipping(true)))).unwrap();
    let art = crate::expand_live_deep(Some(&out), &clip_group(&out, 704));
    let exported = region(&art.children().unwrap()[0]);
    let (e, c) = (exported, canvas);
    assert!([(e.x0, c.x0), (e.y0, c.y0), (e.x1, c.x1), (e.y1, c.y1)].iter().all(|(a, b)| (a - b).abs() < 0.05), "exported {e:?}, canvas {c:?}");
}

/// A Transform effect on a placed document in a repeat moves its frame in the exported region, as it
/// moves a path of that shape, also when the repeat has a Transform effect of its own.
#[test]
fn the_effects_of_a_placed_document_in_a_clipping_repeat_reach_its_frame() {
    let transform = |x: f64| fx("distort.transform", json!({"moveH": x}));
    let region = |mut source: Node, own: bool| {
        source.appearance.effects.push(transform(100.0));
        let mut repeat = grid(source);
        if own {
            repeat.appearance.effects.push(transform(30.0));
        }
        let mut d = doc_with(clipping_to(Node::group(NodeId(703), vec![Arc::new(repeat)])));
        add_symbol(&mut d, "Drawn", moved_square(810));
        let out = bake_document(&d).unwrap();
        let art = crate::expand_live_deep(Some(&out), &clip_group(&out, 704));
        crate::clip_outline(&art.children().unwrap()[0]).unwrap().0.bounding_box()
    };
    for own in [false, true] {
        let frame = Node::path(NodeId(701), shapes::rectangle(Rect::new(50.0, 0.0, 90.0, 20.0)), Appearance::default());
        let (got, want) = (region(placed_with_small_art("clip-frame-repeat", 701, 50.0), own), region(frame, own));
        assert!(near_rect(got, want), "own effect {own}: {got:?}, a path of the frame gives {want:?}");
    }
}

/// An instance in the opacity mask of an object in a clipping path becomes the art it draws, as an
/// instance in any other mask does.
#[test]
fn placing_symbols_reaches_instances_in_the_masks_of_a_clipping_path() {
    let member = masked_square(700, instance(702, "Drawn", craft_geom::Affine::IDENTITY), false);
    let mut d = doc_with(clipping_to(Node::group(NodeId(703), vec![Arc::new(member)])));
    add_symbol(&mut d, "Drawn", moved_square(800));
    let out = bake_document_placing_symbols(&d, true, ALL).unwrap();
    let group = clip_group(&out, 704);
    let (still, b) = mask_art(find(&group, 700).unwrap());
    assert!(!still && b.is_some_and(|b| near_rect(b, Rect::new(110.0, 40.0, 120.0, 50.0))), "{b:?}");
}

/// An envelope baked in a clipping path keeps an instance among its contents as it is, while the
/// linked opacity mask that bends with them holds the instance's art, as it does anywhere else.
#[test]
fn an_envelope_in_a_clipping_path_bends_the_instances_in_a_linked_mask() {
    let masked = masked_square(700, instance(702, "Plain", craft_geom::Affine::IDENTITY), false);
    let envelope = Node::new(
        NodeId(703),
        NodeKind::Envelope {
            content: vec![Arc::new(masked), Arc::new(instance(701, "Plain", craft_geom::Affine::IDENTITY))],
            kind: Box::new(vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
            frame: Box::new(craft_geom::Affine::IDENTITY),
            options: Default::default(),
            fidelity: 50.0,
            editing: false,
        },
    );
    let mut d = Document::new(400.0, 400.0);
    add_symbol(&mut d, "Plain", Node::path(NodeId(801), shapes::rectangle(Rect::new(2.0, 2.0, 8.0, 8.0)), Appearance::default_art()));
    let art = with_clipping_path(true, || crate::expanded_live_group(Some(&d), &envelope));
    let [square, member] = art.children().unwrap().as_slice() else { panic!("the square and the instance: {art:?}") };
    assert!(matches!(member.kind, NodeKind::SymbolInstance { .. }), "{member:?}");
    let mut instances = 0;
    square.extras().mask.as_ref().unwrap().art.walk(&mut |n| instances += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. })));
    assert_eq!(instances, 0, "the mask holds the instance's art");
}

/// The instance with an effect of its own in an envelope that has an effect too stays as it is in a
/// clipping path.
#[test]
fn an_envelope_with_an_effect_in_a_clipping_path_keeps_an_instance_with_its_own() {
    let square = Node::path(NodeId(700), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let mut envelope = Node::new(
        NodeId(703),
        NodeKind::Envelope {
            content: vec![Arc::new(square), Arc::new(offset_instance(701, "Plain"))],
            kind: Box::new(vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
            frame: Box::new(craft_geom::Affine::IDENTITY),
            options: Default::default(),
            fidelity: 50.0,
            editing: false,
        },
    );
    envelope.appearance.effects.push(fx("distort.transform", json!({"moveH": 100.0})));
    let mut d = Document::new(400.0, 400.0);
    add_symbol(&mut d, "Plain", Node::path(NodeId(801), shapes::rectangle(Rect::new(2.0, 2.0, 8.0, 8.0)), Appearance::default_art()));
    let art = with_clipping_path(true, || crate::reshape::reshape(Some(&d), &envelope, None)).expect("the envelope's art");
    let mut instances = 0;
    art.walk(&mut |n| instances += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. })));
    assert_eq!(instances, 1, "the clipping path keeps the instance");
}

/// An instance baked inside another instance's art counts the art it bakes to, the copies its
/// symbol's effects make included: art that fits exactly takes the last of the budget, and art
/// whose symbol fits but whose baked art does not leaves the instance as it is and still counts.
#[test]
fn nested_reshape_counts_baked_art() {
    let mut d = Document::new(400.0, 400.0);
    add_symbol(&mut d, "Inner", gradient_copies(800));
    let n = offset_instance(900, "Inner");
    let source = d.symbols[0].art.count() as u64;
    let (all, spent) = bake_nested(&mut d, &n, 0);
    let baked = all.map_or(0, |m| m.count() as u64);
    assert!(baked > source + 1, "the copies are objects of their own: {baked} > {source} + 1");
    assert_eq!(spent, baked, "the baked art is counted in place of the symbol's art");
    let max = crate::SYMBOL_ART_MAX_NODES;
    let (exact, spent) = bake_nested(&mut d, &n, max - baked);
    assert!(exact.is_some(), "{baked} objects fit in {baked}");
    assert_eq!(spent, max);
    let (short, spent) = bake_nested(&mut d, &n, max - baked + 1);
    assert!(short.is_none(), "the symbol's {source} objects fit, the {baked} baked ones do not");
    assert_eq!(spent, max + 1, "the art baked for the instance left as it is still counts");
}

/// An instance left as it is because its baked art does not fit still counts the art baked for
/// it: an instance after it is left as it is too, before its art bakes.
#[test]
fn nested_reshape_refusal_keeps_its_work_counted() {
    let mut d = Document::new(400.0, 400.0);
    add_symbol(&mut d, "Big", gradient_copies(800));
    add_symbol(&mut d, "Small", moved_square(810));
    let (big, small) = (offset_instance(900, "Big"), offset_instance(901, "Small"));
    let count = |d: &mut Document, n: &Node| bake_nested(d, n, 0).0.map_or(0, |m| m.count() as u64);
    let (b, s) = (count(&mut d, &big), count(&mut d, &small));
    assert!(s < b, "{s} < {b}");
    let first = crate::SYMBOL_ART_MAX_NODES - b + 1;
    let (refused, spent) = bake_nested(&mut d, &big, first);
    assert!(refused.is_none(), "the big art passes the budget");
    assert_eq!(spent, first + b, "the big art baked and dropped counts");
    let (later, after) = bake_nested(&mut d, &small, spent);
    assert!(later.is_none(), "the small art does not fit after the dropped art");
    assert_eq!(after, spent, "the small instance is refused before it bakes");
}

/// Sibling instances inside other instances' art whose baked art each passes what is left: the
/// first is baked and dropped, and its art counts, so the others are left as they are before
/// their art bakes. With room for all of them, every one is baked.
#[test]
fn nested_reshape_refused_siblings_bake_once() {
    let mut d = Document::new(400.0, 400.0);
    add_symbol(&mut d, "Big", gradient_copies(800));
    let one = offset_instance(900, "Big");
    let b = bake_nested(&mut d, &one, 0).0.map_or(0, |m| m.count() as u64);
    let siblings: Vec<Arc<Node>> = (0..16).map(|i| Arc::new(offset_instance(1000 + i, "Big"))).collect();
    let group = Node::group(NodeId(999), siblings);
    let first = crate::SYMBOL_ART_MAX_NODES - b + 1;
    let (refused, spent) = bake_nested(&mut d, &group, first);
    let refused = refused.unwrap_or_else(|| group.clone());
    assert!((0..16).all(|i| !baked(find(&refused, 1000 + i))), "no sibling fits: {refused:?}");
    assert_eq!(spent, first + b, "only the first sibling's art is baked and counted: {spent}");
    let (room, spent) = bake_nested(&mut d, &group, 0);
    let room = room.unwrap_or_else(|| panic!("the siblings are baked"));
    assert!((0..16).all(|i| baked(find(&room, 1000 + i))), "every sibling is baked");
    assert_eq!(spent, 16 * b);
}

/// An instance inside another instance's art whose own art holds a reshaped instance counts that
/// instance's baked art once: a budget of exactly the outer art's baked objects bakes both, and
/// with one object less the art baked and dropped still counts.
#[test]
fn nested_reshape_counts_successful_descendants_once() {
    let mut d = Document::new(400.0, 400.0);
    add_symbol(&mut d, "Inner", gradient_copies(800));
    let square = Node::path(NodeId(803), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    add_symbol(&mut d, "Outer", Node::group(NodeId(801), vec![Arc::new(offset_instance(802, "Inner")), Arc::new(square)]));
    let outer = offset_instance(900, "Outer");
    let (all, spent) = bake_nested(&mut d, &outer, 0);
    let all = all.unwrap_or_else(|| panic!("the outer instance is baked"));
    assert!(baked(find(&all, 802)), "the inner instance is baked: {all:?}");
    let total = all.count() as u64;
    assert_eq!(spent, total);
    let max = crate::SYMBOL_ART_MAX_NODES;
    let (exact, spent) = bake_nested(&mut d, &outer, max - total);
    let exact = exact.unwrap_or_else(|| panic!("{total} objects fit in {total}"));
    assert!(baked(find(&exact, 802)), "the inner instance is baked too");
    assert_eq!(spent, max);
    let (short, spent) = bake_nested(&mut d, &outer, max - total + 1);
    assert!(short.as_ref().is_none_or(|m| !baked(find(m, 802))), "with one object less, not both are baked");
    assert!(spent > max, "the art baked and dropped counts: {spent}");
    assert!(spent <= max - total + 1 + 2 * total, "at most the outer and the inner art are dropped: {spent}");
}

/// Repeater `id` whose boundary's Transform effect moves its copies.
fn distorted_repeater(id: u64) -> Node {
    distorted_repeater_over(id, 100.0)
}

/// [`distorted_repeater`] with a square boundary of `side` pt.
fn distorted_repeater_over(id: u64, side: f64) -> Node {
    let source = Node::path(NodeId(id + 1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    distorted_repeater_of(id, source, side, fx("distort.transform", json!({"moveH": 20})))
}

/// Repeater `id` of `source` in a square boundary of `side` pt, whose `effect` applies to the copies.
fn distorted_repeater_of(id: u64, source: Node, side: f64, effect: Effect) -> Node {
    let boundary = Node::path(NodeId(id + 2), shapes::rectangle(Rect::new(0.0, 0.0, side, side)), Appearance::default_art());
    let mut spec = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(source)], Arc::new(boundary));
    let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    grid.distorted = true;
    let effects = vec![effect];
    grid.boundary_distortion = Some(Box::new(vectorcraft_doc::repeater::BoundaryDistortion { outline: None, effects }));
    Node::new(NodeId(id), NodeKind::Repeat(spec))
}

/// On export, the group that a distorted Repeater becomes holds its live objects as they are, and the
/// images in them share one total when the boundary's effects are applied: with room for the art of one
/// image, the others keep their own effect.
#[test]
fn the_images_in_the_live_members_of_an_exported_distorted_repeater_share_one_total() {
    let d = Document::new(400.0, 400.0);
    let image = |id: u64| {
        let pixels = vectorcraft_doc::ImageObject {
            key: "k".into(),
            width: 10,
            height: 10,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let mut n = Node::new(NodeId(id), NodeKind::Image(Box::new(pixels)));
        n.appearance.effects.push(fx("path.offsetPath", json!({"offset": 1.0})));
        n
    };
    let repeat = |id: u64| {
        let mut spec = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(image(id + 1))], 0.0, 0.0);
        if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut spec.kind {
            (*rows, *cols) = (1, 1);
        }
        let mut n = Node::new(NodeId(id), NodeKind::Repeat(spec));
        n.appearance.effects.push(fx("distort.transform", json!({"scaleH": 50, "scaleV": 50})));
        Arc::new(n)
    };
    let mut repeater = distorted_repeater(900);
    let NodeKind::Repeat(spec) = &mut repeater.kind else { panic!("a Repeater") };
    spec.source[0] = Arc::new(Node::group(NodeId(901), vec![repeat(910), repeat(920)]));
    let group = crate::expanded_live_group(Some(&d), &repeater);
    let mut live = 0;
    group.walk(&mut |c| live += usize::from(matches!(c.kind, NodeKind::Repeat(_))));
    assert!(live >= 2, "{live} live objects in the copies");
    // How many images are drawn, and how many geometry effects are left on objects.
    let left = |room: u64| {
        let art = crate::group::starting_with_placed_room(room, || evaluate_container(Some(&d), &group)).expect("the boundary's effects");
        let (mut images, mut effects) = (0, 0);
        art.walk(&mut |c| {
            images += usize::from(matches!(c.kind, NodeKind::Image(_)));
            effects += crate::reshape::geometry_effects(c).len();
        });
        (images, effects)
    };
    let nodes = crate::reshape::image_art_nodes(&image(1));
    let made = crate::reshape::own_effects_art(Some(&d), &image(1)).unwrap().count_with_masks() as u64;
    assert!(nodes > 0);
    assert_eq!(left(crate::SYMBOL_ART_MAX_NODES), (live, 0), "room for all");
    assert_eq!(left(made.max(nodes) + nodes - 1), (live, live - 1), "room for one");
}

/// The distorted Repeaters of one bake share the objects they may generate, whichever effects of
/// their own they have: with room for one of them, the second stays live.
#[test]
fn distorted_repeaters_with_effects_of_their_own_share_the_allowance() {
    let own = [None, Some(fx("distort.transform", json!({"moveV": 5}))), Some(fx("adjust.brightnessContrast", json!({"brightness": 50})))];
    for effect in own {
        let repeater = |id| {
            let mut n = distorted_repeater(id);
            n.appearance.effects.extend(effect.clone());
            n
        };
        let mut d = doc_with(repeater(900));
        let layer = d.layers[0].id;
        d.insert(Some(layer), 1, repeater(910)).unwrap();
        let budget = RepeaterBudget::enter();
        let before = REPEATER_LEFT.with(std::cell::Cell::get).unwrap();
        assert!(bake_object(&mut d.clone(), &repeater(900)).is_some());
        let cost = before - REPEATER_LEFT.with(std::cell::Cell::get).unwrap();
        assert!(cost > 0, "{effect:?}");
        REPEATER_LEFT.with(|c| c.set(Some(cost)));
        let out = bake(&d, None).unwrap();
        let live = [900, 910].map(|id| matches!(out.node(NodeId(id)).unwrap().kind, NodeKind::Repeat(_)));
        assert_eq!(live, [false, true], "{effect:?}");
        drop(budget);
    }
}

/// Clipping paths with distorted Repeaters share the export allowance, including under a group's geometry effects.
#[test]
fn distorted_repeater_clips_share_the_allowance() {
    let repeater = |id| {
        let mut n = distorted_repeater(id);
        let NodeKind::Repeat(spec) = &mut n.kind else { panic!("a Repeater") };
        Arc::make_mut(&mut spec.source[0]).appearance.effects.push(fx("distort.transform", json!({"moveV": 5})));
        n
    };
    for grouped in [false, true] {
        let clipping_path = |id| {
            let repeat = repeater(id + 1);
            if grouped {
                let mut group = Node::group(NodeId(id + 5), vec![Arc::new(repeat)]);
                group.appearance.effects.push(fx("distort.transform", json!({"moveH": 5})));
                group
            } else {
                repeat
            }
        };
        let clip = |id| {
            let art = Node::path(NodeId(id + 4), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
            Node::new(NodeId(id), NodeKind::Group { children: vec![Arc::new(clipping_path(id)), Arc::new(art)], clip: true })
        };
        let mut d = doc_with(clip(900));
        let layer = d.layers[0].id;
        d.insert(Some(layer), 1, clip(910)).unwrap();
        let budget = RepeaterBudget::enter();
        let before = REPEATER_LEFT.with(std::cell::Cell::get).unwrap();
        assert!(crate::clip::clip_for_bake(&clipping_path(900)).is_some());
        let cost = before - REPEATER_LEFT.with(std::cell::Cell::get).unwrap();
        assert!(cost > 0);
        REPEATER_LEFT.with(|c| c.set(Some(cost)));
        let out = bake(&d, None).unwrap();
        assert!(matches!(out.node(NodeId(901)).unwrap().kind, NodeKind::Path { .. }));
        assert!(matches!(out.node(NodeId(911)).unwrap().kind, NodeKind::Repeat(_)));
        assert!(found(&out, &out.layers[0]));
        assert_eq!(REPEATER_LEFT.with(std::cell::Cell::get), Some(0));

        assert!(crate::clip::clip_for_bake(&clipping_path(910)).is_none());
        let pieces = bake_pieces(&mut d, clip(910));
        assert!(found(&d, &pieces), "a clipping path in evaluated art also stays live");

        let mut plain = repeater(901);
        let NodeKind::Repeat(spec) = &mut plain.kind else { panic!("a Repeater") };
        let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        (grid.distorted, grid.boundary_distortion) = (false, None);
        let attrs = vectorcraft_doc::ObjectAttributes { svg_id: Some("mask".into()), ..Default::default() };
        plain.extras_mut().attrs = Some(Box::new(attrs));
        plain.extras_mut().wrap = Some(vectorcraft_doc::TextWrap::default());
        let region = crate::clip::clip_for_bake(&plain).expect("a repeat without distortion needs no shared allowance");
        assert!(matches!(region.kind, NodeKind::Path { .. }));
        assert_eq!(region.extras().attrs, plain.extras().attrs, "the region keeps the clipping path's attributes");
        assert_eq!(region.extras().wrap, plain.extras().wrap, "the region keeps the clipping path's text wrap options");
        REPEATER_LEFT.with(|c| c.set(Some(cost)));
        let charged = charged_to_repeaters(NodeId(900), |_| Ok(crate::clip::clip_for_bake(&clipping_path(900))));
        assert!(charged.ok().flatten().is_some(), "an enclosing charge pays once");
        assert_eq!(REPEATER_LEFT.with(std::cell::Cell::get), Some(0));
        drop(budget);
    }
}

/// A clipping group of a distorted Repeater and a path with Offset Path is charged once: when
/// applying the path's effect leaves the Repeater live, and when the members of a clipping mask do
/// not overlap, which leaves no region to clip to.
#[test]
fn a_clipping_group_with_a_distorted_repeater_is_charged_once() {
    let group = |repeat: Node, at: f64| {
        let mut path = Node::path(NodeId(905), shapes::rectangle(Rect::new(at, at, at + 10.0, at + 10.0)), Appearance::default_art());
        path.appearance.effects.push(fx("path.offsetPath", json!({"offset": 2})));
        Node::group(NodeId(904), vec![Arc::new(repeat), Arc::new(path)])
    };
    let live = group(distorted_repeater(901), 20.0);
    let mut repeat = distorted_repeater(901);
    let NodeKind::Repeat(spec) = &mut repeat.kind else { panic!("a Repeater") };
    Arc::make_mut(&mut spec.source[0]).appearance.effects.push(fx("distort.transform", json!({"moveV": 5})));
    let mut apart = group(repeat, 1000.0);
    apart.extras_mut().clip_intersect = true;
    apart.name = Some("Mask".into());
    assert!(crate::clip_outline(&apart).is_none(), "the members do not overlap");

    let budget = RepeaterBudget::enter();
    let charge = |run: &dyn Fn()| {
        let before = REPEATER_LEFT.with(std::cell::Cell::get).unwrap();
        run();
        before - REPEATER_LEFT.with(std::cell::Cell::get).unwrap()
    };
    // What the Repeater costs alone, with room for the group and the path beside it.
    let once = charge(&|| assert!(bake_object(&mut Document::new(400.0, 400.0), &distorted_repeater(901)).is_some())) + 2;
    let region = charge(&|| {
        let hiding = crate::clip::clip_for_bake(&apart).unwrap();
        assert_eq!(hiding.name, apart.name);
        assert!(hiding.geometric_bounds().is_some(), "a writer places the name in the clipping path's box");
    });
    for (what, clip, cost) in [("live", live, once), ("apart", apart, region)] {
        let shown = crate::clip_outline(&clip).is_some();
        let art = Node::path(NodeId(906), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
        let masked = Node::new(NodeId(900), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
        let mut d = doc_with(masked.clone());
        REPEATER_LEFT.with(|c| c.set(Some(cost)));
        let out = bake(&d, None).unwrap();
        assert!(!found(&out, &out.layers[0]), "{what}: one charge fits in the allowance");
        let baked = out.node(NodeId(900)).unwrap();
        assert_eq!(crate::clip_outline(&baked.children().unwrap()[0]).is_some(), shown, "{what}: the region");
        REPEATER_LEFT.with(|c| c.set(Some(cost)));
        let pieces = bake_pieces(&mut d, masked);
        assert!(!found(&d, &pieces), "{what}: one charge fits in evaluated art too");
    }
    drop(budget);
}

/// The copies of a distorted Repeater whose 3D effect builds nothing, as each copy holds an image,
/// stay apart under its Pathfinder effect too.
#[test]
fn a_distorted_repeater_without_3d_faces_is_not_combined_by_its_pathfinder_effect() {
    let picture = vectorcraft_doc::ImageObject {
        key: "picture".into(),
        width: 5,
        height: 5,
        xf: Affine::IDENTITY,
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let picture = Arc::new(Node::new(NodeId(904), NodeKind::Image(Box::new(picture))));
    let drawn = |effects: Vec<Effect>| {
        let mut n = distorted_repeater(900);
        let source = n.children_mut().expect("a source");
        source[0] = Arc::new(Node::group(NodeId(903), vec![source[0].clone(), picture.clone()]));
        n.appearance.effects = effects;
        let out = bake(&doc_with(n), None).unwrap();
        let (mut paths, mut listed) = (0, vec![]);
        out.node(NodeId(900)).expect("the baked Repeater").walk(&mut |n| {
            paths += usize::from(matches!(n.kind, NodeKind::Path { .. }));
            listed.extend(n.appearance.effects.iter().map(|e| e.id.clone()));
            assert!(!n.extras().object_pieces);
            assert!(!matches!(n.kind, NodeKind::Repeat(_)), "the Repeater is baked");
        });
        (paths, listed)
    };
    let extrude = || fx("threeD.extrude", json!({}));
    let plain = drawn(vec![extrude()]);
    assert!(plain.0 > 1, "{plain:?}");
    assert_eq!(drawn(vec![extrude(), fx("pathfinder.intersect", json!({}))]), plain);
}

/// The group that a bake makes of a blend with a 3D effect keeps Knockout Group On where the effect
/// builds nothing, as a key holds an image, and has it Off where the effect builds solids.
#[test]
fn a_baked_blend_keeps_its_knockout_group_where_its_3d_effect_builds_nothing() {
    let square = |id, x: f64| {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 20.0, 20.0)), look))
    };
    for (with_picture, want) in [(true, Knockout::On), (false, Knockout::Off)] {
        let mut members = vec![square(901, 10.0)];
        if with_picture {
            let picture = vectorcraft_doc::ImageObject {
                key: "picture".into(),
                width: 5,
                height: 5,
                xf: Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            members.push(Arc::new(Node::new(NodeId(902), NodeKind::Image(Box::new(picture)))));
        }
        let keys = [Node::group(NodeId(903), vec![square(904, 0.0)]), Node::group(NodeId(905), members)];
        let children = keys.into_iter().map(|key| Arc::new(Node { opacity: 0.5, ..key })).collect();
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(1), ..Default::default() };
        let mut blend = Node::new(NodeId(906), NodeKind::Blend { children, spec: Box::new(spec) });
        blend.appearance.effects.push(fx(crate::EXTRUDE, json!({})));
        blend.knockout = Knockout::On;
        let group = expanded_with_look(&doc_with(blend.clone()), &blend);
        assert!(matches!(group.kind, NodeKind::Group { .. }), "{:?}", group.kind);
        assert_eq!(group.knockout, want, "with an image: {with_picture}");
    }
}

/// The distorted Repeaters of placed documents in a clipping path share the objects that a bake lets
/// them generate too: with room for one of them, the second stays live.
#[test]
fn distorted_repeaters_of_clipping_placed_documents_share_the_allowance() {
    let repeater = |id: u64| {
        let mut n = distorted_repeater(id);
        let NodeKind::Repeat(spec) = &mut n.kind else { panic!("a Repeater") };
        spec.source[0] = Arc::new(placed_with_small_art("clip-frame-allowance", id + 1, 0.0));
        n
    };
    let d = doc_with(clipping_to(Node::group(NodeId(703), vec![Arc::new(repeater(900)), Arc::new(repeater(910))])));
    let budget = RepeaterBudget::enter();
    let before = REPEATER_LEFT.with(std::cell::Cell::get).unwrap();
    assert!(with_clipping_path(true, || bake_object(&mut d.clone(), &repeater(900))).is_some());
    let cost = before - REPEATER_LEFT.with(std::cell::Cell::get).unwrap();
    assert!(cost > 0, "the frames of the copies are charged");
    REPEATER_LEFT.with(|c| c.set(Some(cost)));
    let out = bake(&d, None).unwrap();
    let live = [900, 910].map(|id| matches!(out.node(NodeId(id)).unwrap().kind, NodeKind::Repeat(_)));
    assert_eq!(live, [false, true]);
    drop(budget);
}

/// Object `id`, a 100 × 100 document placed by `xf`, read as `file` with the art `art`. `d` gets its
/// file as `key`.
fn placed_in(d: &mut Document, key: &str, id: u64, xf: Affine, (file, art): (Document, Node)) -> Node {
    let p = PlacedDocument {
        link: vectorcraft_doc::LinkInfo::new("repeater.vectorcraft"),
        key: key.into(),
        bounding: false,
        page_box: Default::default(),
        width: 100.0,
        height: 100.0,
        xf,
        placement: Default::default(),
    };
    let blob = vectorcraft_doc::ImageBlob::new("application/json", vec![48]);
    let read = (file, Node::group(NodeId(0), vec![Arc::new(art)]), Rect::new(0.0, 0.0, 100.0, 100.0));
    vectorcraft_doc::placed_document::prime(&p, blob.bytes.clone(), read);
    d.images.insert(p.key.clone(), blob);
    Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(p)))
}

/// [`placed_in`] of a file that shows a distorted Repeater.
fn placed_repeater(d: &mut Document, key: &str, id: u64, xf: Affine) -> Node {
    placed_in(d, key, id, xf, (Document::new(100.0, 100.0), distorted_repeater(900)))
}

/// The boxes of the painted paths that a writer expands `n`, an object of `d`, into.
fn written_boxes(d: &Document, n: &Node) -> Vec<Rect> {
    let mut boxes = vec![];
    crate::expand_live_deep(Some(d), n).walk(&mut |c| {
        if let NodeKind::Path { path, .. } = &c.kind
            && (c.appearance.has_drawn_fill() || c.appearance.has_drawn_stroke())
        {
            boxes.extend(path.bounds());
        }
    });
    boxes
}

fn assert_boxes(got: &[Rect], want: &[Rect], what: &str) {
    let same = !want.is_empty() && got.len() == want.len() && got.iter().zip(want).all(|(a, b)| near_rect(*a, *b));
    assert!(same, "{what}: {got:?}, not {want:?}");
}

/// The boxes of the paths that the distorted Repeater 900 becomes in an export, placed by `xf`.
fn exported_copies(xf: Affine) -> Vec<Rect> {
    let out = bake_document(&doc_with(distorted_repeater(900))).unwrap();
    let mut copies = out.node(NodeId(900)).unwrap().clone();
    copies.transform(xf, true);
    written_boxes(&out, &copies)
}

/// A distorted Repeater in a placed document keeps its distortion on export: it is evaluated at the
/// size of its file, and its copies are placed with the file, wherever the export shows the file. The
/// placed document itself stays, for the writer to place.
#[test]
fn a_distorted_repeater_in_a_placed_document_is_baked_as_its_file_shows_it() {
    let turned = Affine::translate((30.0, 40.0)) * Affine::rotate(0.5) * Affine::scale_non_uniform(2.0, 0.5);
    for (xf, wrap) in [(Affine::IDENTITY, "a layer"), (turned, "a layer"), (turned, "a symbol"), (turned, "a mask"), (turned, "an envelope")] {
        let mut d = doc_with(Node::group(NodeId(700), vec![]));
        let n = placed_repeater(&mut d, "repeater-baked-in-file", 701, xf);
        let layer = d.layers[0].id;
        let shown = match wrap {
            "a symbol" => {
                add_symbol(&mut d, "Placed", n.clone());
                instance(702, "Placed", Affine::IDENTITY)
            }
            "a mask" => {
                let mut masked = Node::path(NodeId(702), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
                // The art of a mask is drawn even when it is a hidden object.
                let mut art = n.clone();
                art.visible = false;
                masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
                masked
            }
            "an envelope" => envelope(n.clone(), false),
            _ => n.clone(),
        };
        let id = shown.id;
        d.insert(Some(layer), 0, shown).unwrap();
        for placing in [None, Some((true, u64::MAX, ALL))] {
            let what = format!("in {wrap}, placed by {xf:?}, placing {placing:?}");
            let out = bake(&d, placing).unwrap();
            assert_boxes(&written_boxes(&out, &n), &exported_copies(xf), &what);
            assert!(!found(&out, &n) && !found(&out, out.node(id).unwrap()), "{what}: no Repeater is left for a writer");
            if wrap == "a layer" {
                assert!(matches!(out.node(id).unwrap().kind, NodeKind::PlacedDocument(_)), "{what}");
            }
            // A copy prepared again keeps the baked art.
            assert!(!found(&out.with_placed_art(), &n), "{what}: prepared again");
        }
    }
}

/// The pieces that baking makes of a placed file get ids past those of the objects in the file.
#[test]
fn baking_a_placed_file_gives_out_no_id_of_the_file() {
    let mut d = doc_with(Node::group(NodeId(700), vec![]));
    assert!(d.clone().alloc_id() < NodeId(20_000));
    let key = "repeater-high-ids";
    let art = Node::group(NodeId(899), vec![Arc::new(distorted_repeater(20_000))]);
    let n = placed_in(&mut d, key, 701, Affine::IDENTITY, (Document::new(100.0, 100.0), art));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, n).unwrap();
    let mut out = bake(&d, None).unwrap();
    assert!(!holds_live(out.baked_placed_art(key).unwrap()));
    // The square in the Repeater and its boundary have the two ids after its own.
    assert!(out.alloc_id() > NodeId(20_002));
}

/// The art of a file placed in a placed file is baked for the name that the document has it under.
#[test]
fn a_distorted_repeater_in_a_file_placed_in_a_placed_file_is_baked() {
    let (outer, inner) = (Affine::translate((5.0, 0.0)) * Affine::rotate(0.25), Affine::translate((30.0, 40.0)) * Affine::scale(0.5));
    let mut d = doc_with(Node::group(NodeId(700), vec![]));
    let mut file = Document::new(100.0, 100.0);
    let nested = placed_repeater(&mut file, "repeater-inner", 950, inner);
    // Mounting the outer file reads the inner one again, under this name.
    let NodeKind::PlacedDocument(p) = &nested.kind else { panic!("a placed document") };
    let mounted = PlacedDocument { key: "placed:repeater-outer/repeater-inner".into(), ..(**p).clone() };
    let art = Node::group(NodeId(0), vec![Arc::new(distorted_repeater(900))]);
    let read = (Document::new(100.0, 100.0), art, Rect::new(0.0, 0.0, 100.0, 100.0));
    vectorcraft_doc::placed_document::prime(&mounted, file.images["repeater-inner"].bytes.clone(), read);
    let n = placed_in(&mut d, "repeater-outer", 701, outer, (file, nested));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, n.clone()).unwrap();
    assert!(found(&d.with_placed_art(), &n), "before baking");
    let out = bake_document(&d).unwrap();
    assert!(!found(&out, &n));
    assert_boxes(&written_boxes(&out, &n), &exported_copies(outer * inner), "the copies in the inner file");
}

/// The steps of a blend and the copies of a Repeat of placed documents hold the baked art, and lie
/// where they lie between the frames of the placed documents.
#[test]
fn baked_placed_art_keeps_the_layout_of_a_blend_and_a_repeat() {
    let mut d = doc_with(Node::group(NodeId(700), vec![]));
    let [first, last] = [(701, 0.0), (702, 300.0)].map(|(id, x)| placed_repeater(&mut d, "repeater-layout", id, Affine::translate((x, 0.0))));
    let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(1), ..Default::default() };
    let steps = Node::new(NodeId(810), NodeKind::Blend { children: vec![Arc::new(first.clone()), Arc::new(last)], spec: Box::new(spec) });
    let layer = d.layers[0].id;
    for n in [steps, grid(first)] {
        let mut d = d.clone();
        d.insert(Some(layer), 0, n.clone()).unwrap();
        let mut places = vec![];
        crate::expanded_live_group(Some(&d.with_placed_art()), &n).walk(&mut |c| {
            if let NodeKind::PlacedDocument(p) = &c.kind {
                places.push(p.xf);
            }
        });
        assert!(places.len() > 2, "{places:?}");
        let want: Vec<Rect> = places.into_iter().flat_map(exported_copies).collect();
        let out = bake_document(&d).unwrap();
        assert_boxes(&written_boxes(&out, out.node(n.id).unwrap()), &want, "the copies");
    }
}

/// Art baked for a file with an effect whose plug-in is missing is counted once, and is baked as without
/// that effect, with the same ids and out of the same allowance. An evaluation that requires whole
/// effects learns of the effect instead.
#[test]
fn art_baked_for_a_file_counts_an_effect_left_incomplete() {
    fn boxes(n: &Node) -> Vec<(NodeId, Option<Rect>)> {
        let mut all = vec![];
        n.walk(&mut |n| all.push((n.id, n.geometric_bounds())));
        all
    }
    type Baked = (Vec<(NodeId, Option<Rect>)>, u64, ArtAllowance);
    let allowance = || ArtAllowance::new(vectorcraft_doc::live::MAX_GENERATED);
    let of_document = |d: Option<Document>, left: ArtAllowance| -> Baked {
        let d = d.unwrap();
        (d.layers.iter().flat_map(|l| boxes(l)).collect(), d.peek_next_id(), left)
    };
    type Bake<'a> = &'a dyn Fn(&Document) -> Baked;
    let bakes: [(&str, Bake); 5] = [
        ("placing symbols", &|d| of_document(bake_document_placing_symbols(d, true, WrittenLayers::default()), allowance())),
        ("by layer", &|d| of_document(bake_document_placing_symbols_by_layer(d, true, &|_| WrittenLayers::default()), allowance())),
        ("without masks", &|d| of_document(bake_document_without_masks(d), allowance())),
        ("leaving files", &|d| {
            let mut left = allowance();
            of_document(bake_document_leaving_files_within(d, &mut left), left)
        }),
        ("an object", &|d| {
            let (mut d, mut left) = (d.clone(), allowance());
            let n = d.node(NodeId(700)).unwrap().clone();
            let baked = bake_art_for_export_within(&mut d, &n, &mut left).unwrap();
            (boxes(&baked), d.peek_next_id(), left)
        }),
    ];
    let [whole, incomplete] = [false, true].map(|incomplete| {
        let mut n = moved_square(700);
        n.appearance.effects = vec![fx("distort.transform", json!({"moveH": 100.0, "copies": 2}))];
        if incomplete {
            n.appearance.effects.insert(0, fx("plugin.test.effects.absent", json!({})));
        }
        doc_with(n)
    });
    for (what, bake) in bakes {
        let counted = |d: &Document| {
            let before = crate::incomplete_bakes();
            let baked = bake(d);
            (baked, crate::incomplete_bakes() - before)
        };
        let (want, none) = counted(&whole);
        assert_eq!((none, counted(&incomplete)), (0, (want, 1)), "{what}");
        let before = crate::incomplete_bakes();
        assert!(crate::noting_incomplete_effects(|| bake(&incomplete)).1, "{what}");
        assert_eq!(crate::incomplete_bakes(), before, "{what}");
    }
}

#[test]
fn checking_for_an_incomplete_effect_preserves_loss_counts() {
    let (_, group) = holders()[0];
    let mut n = group(900);
    n.appearance.set_fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6)));
    let doc = doc_with(n);
    let written = WrittenLayers::default();
    let before = (group_effects_left_out(), crate::incomplete_bakes());

    assert!(with_repeater_allowance(0, || leaves_effect_incomplete(&doc, written)));
    assert_eq!((group_effects_left_out(), crate::incomplete_bakes()), before);

    with_repeater_allowance(0, || bake_document_placing_symbols(&doc, true, written)).unwrap();
    assert!(group_effects_left_out() > before.0);
}

/// The Repeater in a placed document stays live where its copies do not fit in the allowance, and where
/// the export leaves the placed document out. A writer that expands it there finds it.
#[test]
fn a_repeater_in_a_placed_document_stays_live_without_room_or_when_it_is_left_out() {
    let hidden = WrittenLayers { hidden_objects: true, ..Default::default() };
    for (what, room, visible, layers, live) in [
        ("shown", 100_000, true, WrittenLayers::default(), false),
        ("shown, no room", 0, true, WrittenLayers::default(), true),
        ("hidden", 100_000, false, WrittenLayers::default(), true),
        ("hidden, but written", 100_000, false, hidden, false),
    ] {
        let mut d = doc_with(Node::group(NodeId(700), vec![]));
        let n = placed_repeater(&mut d, "repeater-stays-live", 701, Affine::IDENTITY);
        let mut placed = n.clone();
        placed.visible = visible;
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, placed).unwrap();
        let out = with_repeater_allowance(room, || bake(&d, Some((true, u64::MAX, layers)))).unwrap();
        assert_eq!(found(&out, &n), live, "{what}");
    }
}

/// The Repeater of a placed document takes its share of the allowance before the document's own. One in
/// a clipping path, which clips by its frame, takes nothing, and neither does any when the caller takes
/// the art from the files itself.
#[test]
fn placed_documents_whose_art_is_not_used_leave_the_allowance_to_the_others() {
    let budget = RepeaterBudget::enter();
    let before = REPEATER_LEFT.with(std::cell::Cell::get).unwrap();
    assert!(bake_object(&mut doc_with(distorted_repeater(900)), &distorted_repeater(900)).is_some());
    let cost = before - REPEATER_LEFT.with(std::cell::Cell::get).unwrap();
    drop(budget);
    for (what, clips, leaves_files, live) in
        [("shown", false, false, true), ("a clipping path", true, false, false), ("taken from the file", false, true, false)]
    {
        let mut d = doc_with(distorted_repeater(900));
        let placed = placed_repeater(&mut d, "repeater-allowance", 701, Affine::IDENTITY);
        let square = Node::path(NodeId(702), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let mut group = Node::group(NodeId(700), vec![Arc::new(placed), Arc::new(square)]);
        group.set_clips(clips);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, group).unwrap();
        let bake = if leaves_files { bake_document_leaving_files } else { bake_document };
        let out = with_repeater_allowance(cost, || bake(&d)).unwrap();
        assert_eq!(matches!(out.node(NodeId(900)).unwrap().kind, NodeKind::Repeat(_)), live, "{what}");
    }
}

/// A placement at 0% opacity or with an empty frame takes the allowance last.
/// A placement in a drawn opacity mask takes it first.
#[test]
fn placed_documents_that_do_not_draw_take_the_allowance_last() {
    let alone = doc_with(distorted_repeater(900));
    let cost = repeater_cost(&alone, &distorted_repeater(900));
    for (what, in_mask) in [("mask", true), ("clear", false), ("empty frame", false)] {
        let mut d = alone.clone();
        let key = "repeater-allowance-last";
        let mut placed = placed_repeater(&mut d, key, 701, Affine::IDENTITY);
        let n = placed.clone();
        let layer = d.layers[0].id;
        let shown = if in_mask {
            let mut masked = Node::path(NodeId(702), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
            masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(placed, true)));
            masked
        } else {
            if what == "clear" {
                placed.opacity = 0.0;
            } else if let NodeKind::PlacedDocument(p) = &mut placed.kind {
                p.width = 0.0;
            }
            placed
        };
        d.insert(Some(layer), 0, shown).unwrap();
        // Whether the Repeater of the document and that of the file stay live.
        for (room, live) in [(cost, (in_mask, !in_mask)), (100 * cost, (false, false))] {
            let out = with_repeater_allowance(room, || bake(&d, None)).unwrap();
            let own = matches!(out.node(NodeId(900)).unwrap().kind, NodeKind::Repeat(_));
            assert_eq!((own, found(&out, &n)), live, "{what}, room for {room}");
        }
        if in_mask {
            // Writers that leave masks out take the Repeater of the document first.
            let no_masks = Some((true, u64::MAX, WrittenLayers::default()));
            for (what, out) in [
                ("without symbols", with_repeater_allowance(cost, || bake_document_without_masks(&d))),
                ("placing symbols", with_repeater_allowance(cost, || bake(&d, no_masks))),
            ] {
                let out = out.unwrap();
                let own = matches!(out.node(NodeId(900)).unwrap().kind, NodeKind::Repeat(_));
                assert_eq!((own, found(&out, &n)), (false, true), "{what}");
            }
        }
    }
}

/// A clipping path's mask draws when the path paints and the writer includes opacity masks.
#[test]
fn placed_documents_in_masks_on_painted_clipping_paths_are_baked() {
    let alone = doc_with(distorted_repeater(900));
    let cost = repeater_cost(&alone, &distorted_repeater(900));
    let key = "repeater-in-painted-clip-mask";
    for (painted, no_masks) in [(true, false), (true, true), (false, false)] {
        let mut d = alone.clone();
        let placed = placed_repeater(&mut d, key, 701, Affine::IDENTITY);
        let path = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
        let look = if painted { Appearance::default_art() } else { Appearance::basic(Paint::None, Paint::None, 0.0) };
        let mut clip = Node::path(NodeId(702), path.clone(), look);
        clip.set_clipping_path(true);
        clip.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(placed, true)));
        let art = Node::path(NodeId(703), path, Appearance::default_art());
        let group = Node::new(NodeId(704), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
        d.insert(Some(d.layers[0].id), 0, group).unwrap();

        let layers = WrittenLayers { masks: !no_masks, ..WrittenLayers::default() };
        let out = with_repeater_allowance(cost, || bake(&d, Some((true, u64::MAX, layers)))).unwrap();
        let draws = painted && !no_masks;
        assert_eq!(out.baked_placed_art(key).is_some(), draws, "painted: {painted}, no masks: {no_masks}");
        assert_eq!(matches!(out.node(NodeId(900)).unwrap().kind, NodeKind::Repeat(_)), draws);
    }
}

#[test]
fn placed_documents_in_repeater_boundary_masks_are_baked_first_when_drawn() {
    let alone = doc_with(distorted_repeater(900));
    let cost = repeater_cost(&alone, &distorted_repeater(900));
    let key = "repeater-boundary-mask";
    for (clipped, disabled, no_masks, has_source) in
        [(true, false, false, true), (false, false, false, true), (true, true, false, true), (true, false, true, true), (true, false, false, false)]
    {
        let mut d = alone.clone();
        let placed = placed_repeater(&mut d, key, 701, Affine::IDENTITY);
        let mut boundary = Node::path(NodeId(702), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
        let mut mask = vectorcraft_doc::OpacityMask::new(placed, true);
        mask.disabled = disabled;
        boundary.extras_mut().mask = Some(Box::new(mask));
        let tile = Node::path(NodeId(703), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art());
        let mut spec = vectorcraft_doc::RepeatSpec::repeater(has_source.then(|| Arc::new(tile)).into_iter().collect(), Arc::new(boundary));
        let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.clipped = clipped;
        d.insert(Some(d.layers[0].id), 0, Node::new(NodeId(704), NodeKind::Repeat(spec))).unwrap();

        let layers = WrittenLayers { masks: !no_masks, ..WrittenLayers::default() };
        let out = with_repeater_allowance(cost, || bake(&d, Some((true, u64::MAX, layers)))).unwrap();
        let draws = clipped && !disabled && !no_masks && has_source;
        assert_eq!(
            out.baked_placed_art(key).is_some(),
            draws,
            "clipped: {clipped}, disabled: {disabled}, no masks: {no_masks}, source: {has_source}"
        );
        assert_eq!(matches!(out.node(NodeId(900)).unwrap().kind, NodeKind::Repeat(_)), draws);
    }
}

/// A placed document in the art of a symbol draws as the instances show it: one that every instance
/// gives 0% opacity takes the allowance last, and the hidden root of the art is shown.
#[test]
fn placed_documents_in_symbols_take_the_allowance_as_their_instances_show_them() {
    let alone = doc_with(distorted_repeater(900));
    let cost = repeater_cost(&alone, &distorted_repeater(900));
    // The opacity that each instance gives the placed document, and whether that takes the allowance first.
    for (opacities, first) in [(&[None][..], true), (&[Some(0.0)][..], false), (&[Some(0.0), None][..], true)] {
        let mut d = alone.clone();
        let placed = placed_repeater(&mut d, "repeater-allowance-symbol", 701, Affine::IDENTITY);
        let mut art = Node::group(NodeId(700), vec![Arc::new(placed)]);
        art.visible = false;
        add_symbol(&mut d, "S", art);
        let layer = d.layers[0].id;
        for (id, opacity) in (910..).zip(opacities) {
            let mut n = instance(id, "S", Affine::IDENTITY);
            if opacity.is_some() {
                let faded = symbol_overrides::SymbolOverride { path: vec![0], opacity: *opacity, ..Default::default() };
                n.extras_mut().symbol_overrides = vec![faded];
            }
            d.insert(Some(layer), 0, n).unwrap();
        }
        let out = with_repeater_allowance(cost, || bake(&d, None)).unwrap();
        assert_eq!(matches!(out.node(NodeId(900)).unwrap().kind, NodeKind::Repeat(_)), first, "{opacities:?}");
    }
}

/// The Repeater of a placed document that only an inline graphic in type shows is baked, before those of
/// the document. An overset graphic does not draw, so its file takes nothing.
#[test]
fn placed_documents_in_the_inline_graphics_of_type_are_baked() {
    let alone = doc_with(distorted_repeater(900));
    let cost = repeater_cost(&alone, &distorted_repeater(900));
    for overset in [false, true] {
        let mut d = alone.clone();
        let n = placed_repeater(&mut d, "repeater-allowance-inline", 701, Affine::IDENTITY);
        add_symbol(&mut d, "S", n.clone());
        let mut text = TextObject::point(Point::new(20.0, 60.0), "Type", CharStyle::default());
        if overset {
            text.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 2.0)) };
        }
        text.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("S"), CharStyle::default()));
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, Node::new(NodeId(710), NodeKind::Text(Box::new(text)))).unwrap();
        let out = with_repeater_allowance(cost, || bake(&d, None)).unwrap();
        let own = matches!(out.node(NodeId(900)).unwrap().kind, NodeKind::Repeat(_));
        assert_eq!((own, found(&out, &n)), (!overset, overset), "overset: {overset}");
    }
}

/// The art of a file that an inline graphic shows sits as deep as an instance in the group of the outlined
/// type.
#[test]
fn placed_documents_in_inline_graphics_are_as_deep_as_the_art_of_the_graphic() {
    let mut d = doc_with(Node::group(NodeId(700), vec![]));
    let n = placed_repeater(&mut d, "repeater-inline-depth", 701, Affine::IDENTITY);
    add_symbol(&mut d, "S", n);
    let mut text = TextObject::point(Point::new(20.0, 60.0), "", CharStyle::default());
    text.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("S"), CharStyle::default()));
    let layer = d.layers[0].id;
    let inline = Node::new(NodeId(710), NodeKind::Text(Box::new(text)));
    let outlined = Node::group(NodeId(711), vec![Arc::new(instance(712, "S", Affine::IDENTITY))]);
    let levels = [inline, outlined].map(|n| {
        let mut d = d.clone();
        d.insert(Some(layer), 0, n).unwrap();
        shown_files(&d.with_placed_art(), None, false, true)
    });
    assert_eq!(levels[0].len(), 1, "{levels:?}");
    assert_eq!(levels[0], levels[1]);
}

/// Drawn files have a placement that shows their art in the export.
#[test]
fn drawn_files_are_those_that_the_export_writes() {
    let mut d = doc_with(Node::group(NodeId(700), vec![]));
    let mut empty = placed_repeater(&mut d, "baked-first-empty", 701, Affine::IDENTITY);
    let NodeKind::PlacedDocument(p) = &mut empty.kind else { panic!("a placed document") };
    p.width = 0.0;
    let low = placed_repeater(&mut d, "baked-first-low", 702, Affine::IDENTITY);
    let mut hidden = placed_repeater(&mut d, "baked-first-hidden", 703, Affine::IDENTITY);
    hidden.visible = false;
    let masking = placed_repeater(&mut d, "baked-first-mask", 704, Affine::IDENTITY);
    let mut masked = Node::path(NodeId(705), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::default_art());
    masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(masking, true)));
    let layer = d.layers[0].id;
    for (at, n) in [empty, low, hidden, masked].into_iter().enumerate() {
        d.insert(Some(layer), at, n).unwrap();
    }
    let files = |written| drawn_files(&d, written);
    let [low, hidden, mask] = ["low", "hidden", "mask"].map(|name| format!("baked-first-{name}"));
    assert_eq!(files(WrittenLayers::default()), HashSet::from([low.clone()]));
    assert_eq!(files(WrittenLayers { masks: true, ..Default::default() }), HashSet::from([low.clone(), mask.clone()]));
    assert_eq!(files(WrittenLayers { masks: true, hidden_objects: true, ..Default::default() }), HashSet::from([low, hidden, mask]));
}

/// Some writers draw inline graphics more than [`vectorcraft_doc::MAX_INLINE_DEPTH`] deep in one another,
/// so a placed document in one that deep takes the allowance before the Repeaters of the document too.
#[test]
fn placed_documents_in_nested_inline_graphics_are_baked() {
    let mut d = doc_with(distorted_repeater(900));
    let cost = repeater_cost(&d, &distorted_repeater(900));
    let type_showing = |id, symbol: String| {
        let mut text = TextObject::point(Point::new(20.0, 60.0), "Type", CharStyle::default());
        text.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new(symbol), CharStyle::default()));
        Node::new(NodeId(id), NodeKind::Text(Box::new(text)))
    };
    let deepest = vectorcraft_doc::MAX_INLINE_DEPTH + 1;
    let n = placed_repeater(&mut d, "repeater-allowance-inline-deep", 701, Affine::IDENTITY);
    add_symbol(&mut d, "S1", n.clone());
    for depth in 2..=deepest {
        add_symbol(&mut d, &format!("S{depth}"), type_showing(710 + u64::from(depth), format!("S{}", depth - 1)));
    }
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, type_showing(730, format!("S{deepest}"))).unwrap();
    let out = with_repeater_allowance(cost, || bake(&d, None)).unwrap();
    let own = matches!(out.node(NodeId(900)).unwrap().kind, NodeKind::Repeat(_));
    assert_eq!((own, found(&out, &n)), (true, false));
}

/// The original shapes that a Shaper group keeps do not draw, in the steps of a blend either. A placed
/// document among them takes the allowance after the Repeaters of the document. One in the result of the
/// group draws.
#[test]
fn placed_documents_in_the_original_shapes_of_a_shaper_group_take_the_allowance_last() {
    let alone = doc_with(distorted_repeater(900));
    let cost = repeater_cost(&alone, &distorted_repeater(900));
    let square = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    for (in_blend, original, first) in [(false, true, false), (true, true, false), (true, false, true)] {
        let mut d = alone.clone();
        let n = placed_repeater(&mut d, "repeater-allowance-shaper", 701, Affine::IDENTITY);
        let (kept, result) = if original { (n.clone(), square(702)) } else { (square(702), n.clone()) };
        let mut sources = Node::group(NodeId(703), vec![Arc::new(kept)]);
        sources.opacity = 0.0;
        let mut shaper = Node::group(NodeId(704), vec![Arc::new(sources), Arc::new(result)]);
        shaper.extras_mut().shaper = Some(Box::default());
        let shown = if in_blend {
            let spec = Box::new(vectorcraft_doc::BlendSpec::default());
            Node::new(NodeId(705), NodeKind::Blend { children: vec![Arc::new(shaper), Arc::new(square(706))], spec })
        } else {
            shaper
        };
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, shown).unwrap();
        let what = format!("in a blend: {in_blend}, an original shape: {original}");
        let out = with_repeater_allowance(cost, || bake(&d, None)).unwrap();
        let own = matches!(out.node(NodeId(900)).unwrap().kind, NodeKind::Repeat(_));
        assert_eq!((own, found(&out, &n)), (first, !first), "{what}");
        let out = with_repeater_allowance(100 * cost, || bake(&d, None)).unwrap();
        assert!(!found(&out, &n), "{what}, with room for all");
    }
}

/// A placed document among the sources of a Template Repeater takes the allowance last when no area of
/// the template draws it, and is baked when enough is left, so that no writer finds its Repeater.
#[test]
fn placed_documents_that_a_template_repeater_leaves_out_take_the_allowance_last() {
    let alone = doc_with(distorted_repeater(900));
    let cost = repeater_cost(&alone, &distorted_repeater(900));
    for (name, drawn) in [("Tile", true), ("Other", false)] {
        let mut d = alone.clone();
        let mut placed = placed_repeater(&mut d, "repeater-allowance-template", 701, Affine::IDENTITY);
        placed.name = Some(name.into());
        let boundary = Node::path(NodeId(702), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
        let mut spec = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(placed)], Arc::new(boundary));
        let vectorcraft_doc::RepeatKind::Repeater(cells) = &mut spec.kind else { panic!("a Repeater") };
        cells.geometry = vectorcraft_doc::repeater::RepeaterGeometry::Template;
        let area = vectorcraft_doc::repeater_template::TemplateArea { name: "Tile".into(), bounds: Rect::new(0.0, 0.0, 10.0, 10.0) };
        cells.template = vectorcraft_doc::repeater_template::RepeaterTemplate::new(vec![area]).map(Box::new);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, Node::new(NodeId(703), NodeKind::Repeat(spec))).unwrap();
        let out = with_repeater_allowance(cost, || bake(&d, None)).unwrap();
        assert_eq!(matches!(out.node(NodeId(900)).unwrap().kind, NodeKind::Repeat(_)), drawn, "{name}");
        // The file that is drawn was baked, and the Repeater of the other one is not drawn.
        assert!(!found(&out, out.node(NodeId(703)).unwrap()), "{name}");
        let out = with_repeater_allowance(100 * cost, || bake(&d, None)).unwrap();
        assert!(!found(&out, out.node(NodeId(703)).unwrap()), "{name}, with room for all");
    }
}

/// A placed document in the source or mask of a Repeater that makes no copies takes the allowance last.
#[test]
fn placed_documents_in_a_repeater_without_copies_take_the_allowance_last() {
    let alone = doc_with(distorted_repeater(900));
    let cost = repeater_cost(&alone, &distorted_repeater(900));
    let square = Node::path(NodeId(702), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
    let key = "repeater-allowance-no-copies";
    let empty = Node::group(NodeId(702), vec![]);
    for (boundary, copies, mask) in [(square.clone(), true, false), (empty.clone(), false, false), (empty, false, true)] {
        let mut d = alone.clone();
        let placed = placed_repeater(&mut d, key, 701, Affine::scale(0.1));
        let source = if mask { Node { id: NodeId(704), ..square.clone() } } else { placed.clone() };
        let spec = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(source)], Arc::new(boundary));
        assert_eq!(spec.instances(None) > 0, copies);
        let mut repeater = Node::new(NodeId(703), NodeKind::Repeat(spec));
        if mask {
            repeater.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(placed, true)));
        }
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, repeater).unwrap();
        let out = with_repeater_allowance(cost, || bake(&d, None)).unwrap();
        assert_eq!(matches!(out.node(NodeId(900)).unwrap().kind, NodeKind::Repeat(_)), copies, "the Repeater of the document");
        assert_eq!(out.baked_placed_art(key).is_some(), copies, "the file");
        let out = with_repeater_allowance(100 * cost, || bake(&d, None)).unwrap();
        assert!(out.baked_placed_art(key).is_some(), "there is room for both, with copies: {copies}");
    }
}

/// How many paths of `n` are `side` wide.
fn paths_as_wide_as(n: &Node, side: f64) -> usize {
    let mut count = 0;
    n.walk(&mut |c| {
        if let NodeKind::Path { path, .. } = &c.kind {
            count += usize::from(path.bounds().is_some_and(|b| (b.width() - side).abs() < 1e-6));
        }
    });
    count
}

/// Placements whose baked art makes more objects than an expansion may show the art of the file, which
/// the writer reports, so that the plain art in the file is written at every placement.
#[test]
fn placed_art_too_large_when_baked_is_expanded_as_the_file_has_it() {
    use vectorcraft_doc::live::{generation_left, generation_refusals, with_generation_budget};
    use vectorcraft_doc::placed_document::SourceArt;

    let mut d = doc_with(Node::group(NodeId(700), vec![]));
    let mut repeater = distorted_repeater(900);
    let NodeKind::Repeat(spec) = &mut repeater.kind else { panic!("a Repeater") };
    let vectorcraft_doc::RepeatKind::Repeater(cells) = &mut spec.kind else { panic!("a Repeater") };
    // The distortion makes copies, so the baked art has more objects.
    cells.boundary_distortion.as_mut().unwrap().effects = vec![fx("distort.transform", json!({"moveH": 20, "copies": 3}))];
    let plain = Node::path(NodeId(950), shapes::rectangle(Rect::new(60.0, 60.0, 67.0, 67.0)), Appearance::default_art());
    let art = Node::group(NodeId(899), vec![Arc::new(repeater), Arc::new(plain)]);
    let placed = placed_in(&mut d, "repeater-too-large", 701, Affine::IDENTITY, (Document::new(100.0, 100.0), art));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, grid(placed.clone())).unwrap();
    let out = bake(&d, None).unwrap();
    let host = out.node(NodeId(800)).unwrap();

    const ALL_ROOM: usize = 1_000_000;
    let deep = |n: &Node| {
        let hooks = vectorcraft_doc::live::Hooks { symbols: Some(&out), ..Default::default() };
        vectorcraft_doc::live::expand_deep_hooks(n, hooks)
    };
    let cost = |expand: &dyn Fn() -> Node| {
        with_generation_budget(ALL_ROOM, || {
            expand();
            ALL_ROOM - generation_left().unwrap()
        })
    };
    let written = || crate::expand_live_deep(Some(&out), host);
    let baked = cost(&written);
    let own = {
        let _source = SourceArt::show();
        cost(&written)
    };
    assert!(own < baked, "{own} objects, {baked} when baked");

    let expand = |limit| {
        with_generation_budget(limit, || {
            let refusals = generation_refusals();
            let made = expand_finding_undistorted(&out, host, WrittenArt::default(), written);
            assert_eq!(generation_refusals(), refusals, "nothing is left out within {limit}");
            made
        })
    };
    let (whole, undistorted) = expand(baked);
    let placements = paths_as_wide_as(&whole, 7.0);
    assert!(placements > 1 && !undistorted);
    for limit in [baked - 1, own] {
        let (art, undistorted) = expand(limit);
        assert_eq!(paths_as_wide_as(&art, 7.0), placements, "within {limit}");
        assert!(undistorted, "within {limit}");
        assert!(art.count() < whole.count(), "within {limit}");
    }

    // So is one placement for a writer that takes a level at a time.
    let before = crate::files_shown_unbaked();
    let (_, count) = crate::expand_live_counted(&out, &placed, u64::MAX);
    assert_eq!(crate::files_shown_unbaked(), before);
    let (art, fewer) = crate::expand_live_counted(&out, &placed, count - 1);
    assert!(fewer < count && art.iter().map(|n| paths_as_wide_as(n, 7.0)).sum::<usize>() == 1);
    assert_eq!(crate::files_shown_unbaked(), before + 1);

    // And art that baking takes placements into, with or without a distorted Repeater of the document.
    let beside = Node::group(NodeId(970), vec![Arc::new(host.clone()), Arc::new(distorted_repeater(960))]);
    for n in [host, &beside] {
        let taken = || {
            let Ok(Some(art)) = with_repeaters_charged(&out, n, None, || Some(deep(n))) else { panic!("the Repeaters have room") };
            art
        };
        let before = crate::files_shown_unbaked();
        let limit = cost(&taken) - 1;
        assert_eq!(crate::files_shown_unbaked(), before);
        let art = with_generation_budget(limit, taken);
        assert_eq!(paths_as_wide_as(&art, 7.0), placements);
        assert_eq!(crate::files_shown_unbaked(), before + 1);
    }
}

/// A group of `n` squares with sides of `side`.
fn squares(side: f64, n: usize) -> Node {
    let square = Arc::new(Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, side, side)), Appearance::default_art()));
    Node::group(NodeId(0), vec![square; n])
}

/// A Grid Repeat that places several files with baked art.
struct BakedFiles {
    /// The document prepared for export, with the Repeat in it.
    doc: Document,
    host: Node,
    /// How many squares baking made of each file, in ascending order. Those of file `i` are `20 + i`
    /// wide.
    baked: Vec<usize>,
}

impl BakedFiles {
    /// `files`: the art of each file, and how many squares baking made of it.
    fn new(key: &str, files: Vec<(Node, usize)>) -> Self {
        let mut d = doc_with(Node::group(NodeId(700), vec![]));
        let (mut placed, mut baked) = (vec![], vec![]);
        for (i, (own, n)) in files.into_iter().enumerate() {
            let file = (Document::new(100.0, 100.0), own);
            placed.push(Arc::new(placed_in(&mut d, &format!("{key}-{i}"), 701 + i as u64, Affine::IDENTITY, file)));
            baked.push(n);
        }
        let host = grid(Node::group(NodeId(750), placed));
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, host.clone()).unwrap();
        let mut doc = d.with_placed_art().into_owned();
        for (i, n) in baked.iter().enumerate() {
            doc.bake_placed_art(&format!("{key}-{i}"), squares(20.0 + i as f64, *n));
        }
        Self { doc, host, baked }
    }

    /// The objects that the Repeat makes when only the first `kept` files show their baked art.
    fn cost(&self, kept: usize) -> usize {
        const ALL_ROOM: usize = 1_000_000;
        // The group around the squares counts too.
        let most = kept.checked_sub(1).map_or(0, |last| self.baked[last] + 1);
        let _source = vectorcraft_doc::placed_document::SourceArt::past(most);
        vectorcraft_doc::live::with_generation_budget(ALL_ROOM, || {
            crate::expand_live_deep(Some(&self.doc), &self.host);
            ALL_ROOM - vectorcraft_doc::live::generation_left().unwrap()
        })
    }

    /// The Repeat expanded with room for `room` objects, and which files show their baked art in it.
    fn expanded(&self, room: usize) -> (Node, Vec<bool>) {
        let art = vectorcraft_doc::live::with_generation_budget(room, || crate::expand_live_deep(Some(&self.doc), &self.host));
        let shown = |(i, n): (usize, &usize)| match paths_as_wide_as(&art, 20.0 + i as f64) {
            0 => false,
            copies => {
                assert_eq!(copies, 9 * n, "every copy of file {i} is the same");
                true
            }
        };
        let shown = self.baked.iter().enumerate().map(shown).collect();
        (art, shown)
    }
}

/// Of several placed files, those with the largest baked art give way first, and only as many as it
/// takes.
#[test]
fn placed_files_whose_baked_art_fits_beside_the_others_keep_it() {
    let files = BakedFiles::new("repeater-fits", vec![(squares(3.0, 1), 4), (squares(4.0, 1), 20), (squares(5.0, 1), 200)]);
    let costs = [0, 1, 2, 3].map(|kept| files.cost(kept));
    assert!(costs.windows(2).all(|c| c[0] < c[1]), "{costs:?}");
    for (kept, room) in costs.into_iter().enumerate() {
        let before = crate::files_shown_unbaked();
        let (art, shown) = files.expanded(room);
        assert_eq!(crate::files_shown_unbaked() - before, u64::from(kept < 3), "{kept} files keep their baked art");
        assert_eq!(shown, [0, 1, 2].map(|i| i < kept), "room for {kept}");
        let own = [3.0, 4.0, 5.0].map(|side| paths_as_wide_as(&art, side));
        assert_eq!(own, [0, 1, 2].map(|i| if i < kept { 0 } else { 9 }), "room for {kept}");
    }
}

#[test]
fn only_the_kept_file_attempt_reports_incomplete_effects() {
    use crate::stroke::{note_lobe_fallback, with_lobe_fallback};
    use vectorcraft_doc::live::{Hooks, expand_deep_hooks};

    let files = BakedFiles::new("repeater-retry-effects", vec![(squares(3.0, 1), 2)]);
    let NodeKind::Repeat(repeat) = &files.host.kind else { panic!("expected a Grid Repeat") };
    let placed = &repeat.repeated()[0].children().unwrap()[0];
    let expand = || {
        let art = expand_deep_hooks(placed, Hooks { symbols: Some(&files.doc), ..Hooks::default() });
        if paths_as_wide_as(&art, 20.0) != 0 {
            crate::note_incomplete_effect();
            note_lobe_fallback();
            GROUP_EFFECTS_LOST.set(group_effects_left_out() + 1);
        }
        art
    };
    let before = group_effects_left_out();
    let (art, fallback) =
        with_lobe_fallback(|| crate::try_whole_effects(|| crate::live::files_that_fit(expand, |art| paths_as_wide_as(art, 3.0) == 1)));
    assert_eq!(paths_as_wide_as(&art.unwrap(), 3.0), 1);
    assert!(!fallback);
    assert_eq!(group_effects_left_out(), before);
    for (kept, fits) in [true, false].into_iter().enumerate() {
        let (art, fallback) = with_lobe_fallback(|| crate::try_whole_effects(|| crate::live::files_that_fit(expand, |_| fits)));
        assert!(art.is_err());
        assert!(fallback);
        assert_eq!(group_effects_left_out(), before + kept as u64 + 1);
    }
}

#[test]
fn a_retry_that_fits_wins_even_with_a_refusal() {
    use vectorcraft_doc::live::{Hooks, charge_generated, expand_deep_hooks, generation_refusals, with_generation_budget};

    let files = BakedFiles::new("repeater-retry-fits", vec![(squares(3.0, 1), 2)]);
    let NodeKind::Repeat(repeat) = &files.host.kind else { panic!("expected a Grid Repeat") };
    let placed = &repeat.repeated()[0].children().unwrap()[0];
    let fits = |art: &Node| paths_as_wide_as(art, 20.0) == 0;
    let room = 100;
    let expand = || {
        let before = generation_refusals();
        let art = expand_deep_hooks(placed, Hooks { symbols: Some(&files.doc), ..Hooks::default() });
        assert_eq!(generation_refusals(), before);
        if fits(&art) {
            assert!(!charge_generated(room + 1));
        }
        art
    };

    let before = generation_refusals();
    let art = with_generation_budget(room, || crate::live::files_that_fit(expand, fits));
    assert_eq!(paths_as_wide_as(&art, 3.0), 1);
    assert_eq!(generation_refusals().wrapping_sub(before), 1);
}

/// A refusal in a separate branch does not cost a file its baked art.
#[test]
fn a_placed_file_stays_baked_when_an_unrelated_repeat_cannot_fit() {
    use vectorcraft_doc::live::{generation_refusals, with_generation_budget};

    let files = BakedFiles::new("repeater-unrelated-refusal", vec![(squares(3.0, 1), 2)]);
    let room = files.cost(1) + 10;
    let mut large = grid(squares(7.0, 200));
    large.id = NodeId(810);
    let refused = generation_refusals();
    with_generation_budget(room, || crate::expand_live_deep(Some(&files.doc), &large));
    assert!(generation_refusals() > refused);

    let both = Node::group(NodeId(811), vec![Arc::new(files.host), Arc::new(large)]);
    let (before, refused) = (crate::files_shown_unbaked(), generation_refusals());
    let art = with_generation_budget(room, || crate::expand_live_deep(Some(&files.doc), &both));
    assert!(generation_refusals() > refused);
    assert_eq!(paths_as_wide_as(&art, 7.0), 0);
    assert_eq!(paths_as_wide_as(&art, 20.0), 18);
    assert_eq!(crate::files_shown_unbaked(), before);
}

/// When nothing fits, the try that leaves out the least is kept, also when it is neither the first nor
/// the one without baked art.
#[test]
fn a_lower_baked_limit_recovers_a_file_even_when_a_repeat_cannot_fit() {
    use vectorcraft_doc::live::{Hooks, expand_deep_hooks, generation_refusals, with_generation_budget};
    use vectorcraft_doc::placed_document::SourceArt;

    let files = BakedFiles::new("repeater-best-limit", vec![(squares(3.0, 30), 2), (squares(4.0, 1), 30)]);
    let NodeKind::Repeat(repeat) = &files.host.kind else { panic!("expected a Grid Repeat") };
    let placed = repeat.repeated()[0].children().unwrap();
    let mut large = grid(squares(7.0, 200));
    large.id = NodeId(810);
    let both = Node::group(NodeId(811), vec![placed[1].clone(), placed[0].clone(), Arc::new(large)]);
    let room = 12;
    let refusals = |limit: Option<usize>| {
        let _source = limit.map(SourceArt::past);
        let before = generation_refusals();
        with_generation_budget(room, || expand_deep_hooks(&both, Hooks { symbols: Some(&files.doc), ..Hooks::default() }));
        generation_refusals().wrapping_sub(before)
    };
    // Fully baked, the first file costs 32 and uses up the budget on refusal.
    // With the lower limit, both files cost 4 each. In source art the second costs 33.
    // The Repeat costs 1819 and adds one refusal in every case.
    assert_eq!([None, Some(30), Some(0)].map(refusals), [3, 1, 2]);

    let (before, refused) = (crate::files_shown_unbaked(), generation_refusals());
    let art = with_generation_budget(room, || crate::expand_live_deep(Some(&files.doc), &both));
    assert_eq!([3.0, 4.0, 7.0, 20.0, 21.0].map(|side| paths_as_wide_as(&art, side)), [0, 1, 0, 2, 0]);
    assert_eq!(generation_refusals().wrapping_sub(refused), 1);
    assert_eq!(crate::files_shown_unbaked(), before + 1);
}

/// When the limit refuses art once in every try, the try that leaves out only the Repeater of a file is
/// kept over the one that leaves out the whole file.
#[test]
fn a_file_keeps_the_art_beside_its_repeater_when_neither_fits() {
    use vectorcraft_doc::live::{Hooks, counting_left_out, expand_deep_hooks, generation_refusals, with_generation_budget};
    use vectorcraft_doc::placed_document::SourceArt;

    let own = Node::group(NodeId(0), vec![Arc::new(squares(3.0, 1)), Arc::new(grid(squares(5.0, 2)))]);
    let files = BakedFiles::new("repeater-beside-art", vec![(own, 30)]);
    let NodeKind::Repeat(repeat) = &files.host.kind else { panic!("expected a Grid Repeat") };
    let placed = &repeat.repeated()[0].children().unwrap()[0];
    // The file takes 32 objects baked. As the file has it, it takes at most 10, and its Repeat at
    // least the 18 squares of its copies.
    let room = 12;
    let tried = |limit: Option<usize>| {
        let _source = limit.map(SourceArt::past);
        let before = generation_refusals();
        let expand = || expand_deep_hooks(placed, Hooks { symbols: Some(&files.doc), ..Hooks::default() });
        let (_, left_out) = with_generation_budget(room, || counting_left_out(expand));
        (generation_refusals().wrapping_sub(before), left_out)
    };
    let (baked, own) = (tried(None), tried(Some(0)));
    assert_eq!((baked.0, own.0), (1, 1), "each try has one refusal");
    // The Repeat, the group in it and its two squares.
    assert_eq!(own.1, 4);
    assert!(baked.1 > own.1, "the whole file is {} objects", baked.1);

    let before = crate::files_shown_unbaked();
    let art = with_generation_budget(room, || crate::expand_live_deep(Some(&files.doc), placed));
    assert_eq!([3.0, 5.0, 20.0].map(|side| paths_as_wide_as(&art, side)), [1, 0, 0]);
    assert_eq!(crate::files_shown_unbaked(), before + 1);
}

/// What the limit leaves out of a placed file counts as the file has it, baked or not, with the files
/// placed in it.
#[test]
fn a_placed_file_that_is_left_out_counts_with_the_files_in_it() {
    use vectorcraft_doc::live::{Hooks, counting_left_out, expand_deep_hooks, with_generation_budget};

    let mut d = doc_with(Node::group(NodeId(700), vec![]));
    let mut file = Document::new(100.0, 100.0);
    let nested = placed_in(&mut file, "counted-inner", 950, Affine::IDENTITY, (Document::new(100.0, 100.0), squares(5.0, 3)));
    // Mounting the outer file reads the inner one again, under this name.
    let NodeKind::PlacedDocument(p) = &nested.kind else { panic!("a placed document") };
    let mounted = PlacedDocument { key: "placed:counted-outer/counted-inner".into(), ..(**p).clone() };
    let read = (Document::new(100.0, 100.0), squares(5.0, 3), Rect::new(0.0, 0.0, 100.0, 100.0));
    vectorcraft_doc::placed_document::prime(&mounted, file.images["counted-inner"].bytes.clone(), read);
    let n = placed_in(&mut d, "counted-outer", 701, Affine::IDENTITY, (file, nested));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, n.clone()).unwrap();
    let mut doc = d.with_placed_art().into_owned();
    let left_out = |doc: &Document, n: &Node| {
        let hooks = Hooks { symbols: Some(doc), ..Hooks::default() };
        counting_left_out(|| with_generation_budget(0, || expand_deep_hooks(n, hooks))).1
    };
    // The placed document, the group of its file, the placed document in it, and there a group with
    // three squares.
    assert_eq!(left_out(&doc, &n), 7);
    let both = Node::group(NodeId(810), vec![Arc::new(n.clone()), Arc::new(n.clone())]);
    assert_eq!(left_out(&doc, &both), 14, "each copy counts");
    let square = Node::path(NodeId(811), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let clip = Node::new(NodeId(812), NodeKind::Group { children: vec![Arc::new(n.clone()), Arc::new(square)], clip: true });
    assert_eq!(left_out(&doc, &clip), 1, "a clipping path is the frame alone");
    // The Repeat, and in it the clip group, the frame and the square.
    assert_eq!(left_out(&doc, &grid(clip)), 4, "in an object that is left out too");
    doc.bake_placed_art("counted-outer", squares(20.0, 50));
    assert_eq!(left_out(&doc, &n), 7, "baked");
}

/// A file whose own art makes more objects than its baked art keeps the baked art when that fits,
/// although the art would not fit with fewer files baked.
#[test]
fn a_placed_file_with_more_art_than_its_baked_art_keeps_the_baked_art() {
    let own = grid(squares(5.0, 10));
    let files = BakedFiles::new("repeater-heavier-file", vec![(squares(3.0, 1), 2), (squares(4.0, 1), 20), (own, 30), (squares(6.0, 1), 200)]);
    let room = files.cost(3);
    assert!(room < files.cost(2) && room < files.cost(4));
    assert_eq!(files.expanded(room).1, [true, true, true, false]);
}

/// When all candidate sizes are seen, eight retries can reach two baked files, but not one.
#[test]
fn placed_files_try_a_bounded_number_of_sizes_of_baked_art() {
    let count = crate::live::MAX_BAKED_LIMITS + 2;
    // One copy can reach every file, even when only one file can stay baked across all copies.
    let files = BakedFiles::new("repeater-bounded", (1..=count).map(|i| (squares(3.0, 1), 10 + i)).collect());
    let kept = |room| files.expanded(room).1.into_iter().filter(|shown| *shown).count();
    assert_eq!(kept(files.cost(count)), count);
    assert_eq!(kept(files.cost(2)), 2);
    assert_eq!(kept(files.cost(1)), 0);
}

/// Files with larger baked art elsewhere in the document take no tries from an expansion that does not
/// show them.
#[test]
fn placed_files_outside_an_expansion_do_not_use_its_retries() {
    let mut files = BakedFiles::new("repeater-used-files", vec![(squares(3.0, 1), 2), (squares(4.0, 1), 20)]);
    let layer = files.doc.layers[0].id;
    let elsewhere: Vec<_> = (0..=crate::live::MAX_BAKED_LIMITS).map(|i| (format!("repeater-unused-{i}"), 30 + i)).collect();
    for (key, count) in &elsewhere {
        let own = (Document::new(100.0, 100.0), squares(5.0, 1));
        let placed = placed_in(&mut files.doc, key, 900 + *count as u64, Affine::IDENTITY, own);
        files.doc.insert(Some(layer), 0, placed).unwrap();
    }
    files.doc = files.doc.with_placed_art().into_owned();
    for (key, count) in elsewhere {
        files.doc.bake_placed_art(&key, squares(40.0, count));
        assert_eq!(files.doc.baked_placed_count(&key), Some(count + 1));
    }

    let room = files.cost(1);
    assert!(room < files.cost(2));
    let before = crate::files_shown_unbaked();
    let (art, shown) = files.expanded(room);
    assert_eq!(shown, [true, false]);
    assert_eq!(paths_as_wide_as(&art, 4.0), 9);
    assert_eq!(crate::files_shown_unbaked(), before + 1);
}

/// The instances in the art of a placed document have a count of their own: with room for the art of
/// one, the instance in the file and the one in the document are both placed.
#[test]
fn the_instances_in_a_placed_document_leave_the_count_to_those_of_the_document() {
    let mut d = doc_with(instance(910, "S", Affine::IDENTITY));
    add_symbol(&mut d, "S", gradient_copies(800));
    let each = bake(&d, Some((true, u64::MAX, ALL))).unwrap().node(NodeId(910)).map_or(0, |n| n.count_with_masks() as u64);
    let mut file = Document::new(100.0, 100.0);
    add_symbol(&mut file, "S", gradient_copies(800));
    let art = Node::group(NodeId(899), vec![Arc::new(distorted_repeater(900)), Arc::new(instance(920, "S", Affine::IDENTITY))]);
    let n = placed_in(&mut d, "repeater-with-instance", 701, Affine::IDENTITY, (file, art));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, n).unwrap();
    let out = bake(&d, Some((true, each, ALL))).unwrap();
    assert!(!is_instance(&out, 910), "the instance of the document is placed");
    assert_eq!(instances(out.baked_placed_art("repeater-with-instance").unwrap()), 0, "the instance of the file is placed");
}

/// How many symbol instances `n` holds.
fn instances(n: &Node) -> usize {
    let mut count = 0;
    n.walk(&mut |n| count += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. })));
    count
}

/// The art of a placed document is baked for the deepest place that shows it: an instance in it whose
/// baked art would draw too deep there stays an instance.
#[test]
fn placed_documents_are_baked_within_the_drawn_depth_of_their_deepest_place() {
    for deep in [false, true] {
        let mut d = doc_with(Node::group(NodeId(700), vec![]));
        let mut file = Document::new(100.0, 100.0);
        // The copies that its effect makes are one level deeper than the square.
        add_symbol(&mut file, "S", in_groups(5000, 30, gradient_copies(5100)));
        let art = Node::group(NodeId(899), vec![Arc::new(distorted_repeater(900)), Arc::new(instance(920, "S", Affine::IDENTITY))]);
        let n = placed_in(&mut d, "repeater-deep", 701, Affine::IDENTITY, (file, art));
        let layer = d.layers[0].id;
        if deep {
            // The placed document is 2 + 3 × 31 = 95 deep here, the instance in it 97, and the square 128.
            add_symbol(&mut d, "C", in_groups(3000, 30, n.clone()));
            for (i, (name, next)) in [("A", "B"), ("B", "C")].into_iter().enumerate() {
                let base = 1000 * (i as u64 + 1);
                add_symbol(&mut d, name, in_groups(base, 30, instance(base + 100, next, Affine::IDENTITY)));
            }
            d.insert(Some(layer), 0, instance(910, "A", Affine::IDENTITY)).unwrap();
        }
        // The first place that shows the file is not the deepest.
        d.insert(Some(layer), 0, n.clone()).unwrap();
        let out = bake(&d, Some((true, u64::MAX, ALL))).unwrap();
        assert!(!found(&out, &n), "deep: {deep}");
        assert_eq!(instances(out.baked_placed_art("repeater-deep").unwrap()), usize::from(deep), "deep: {deep}");
    }
}

/// Baked art of too many objects for a writer is left out. What its Repeaters took from the allowance
/// is given back once.
#[test]
fn placed_art_left_out_for_its_size_gives_the_allowance_back_once() {
    let budget = RepeaterBudget::enter();
    let left = || REPEATER_LEFT.with(std::cell::Cell::get).unwrap();
    let mut d = doc_with(Node::group(NodeId(700), vec![]));
    let layer = d.layers[0].id;
    for (id, key) in [(701, "repeater-left-out-1"), (702, "repeater-left-out-2")] {
        let n = placed_repeater(&mut d, key, id, Affine::IDENTITY);
        d.insert(Some(layer), 0, n).unwrap();
    }
    let mut d = d.with_placed_art().into_owned();
    let mut files = PlacedFiles::of(&d, None, true);
    files.too_many = 1;
    let (mut drawn, before) = (std::mem::take(&mut files.drawn), left());
    let second = drawn.split_off(1);
    assert!(!files.bake(&mut d, drawn, None));
    assert_eq!(left(), before, "given back");
    assert!(!files.bake(&mut d, second, None));
    assert!(left() < before, "not given back again");
    assert!(d.baked_placed_art("repeater-left-out-1").is_none() && d.baked_placed_art("repeater-left-out-2").is_none());
    drop(budget);
}

/// The copies of a distorted Repeater stay apart under a Pathfinder effect of the Repeater's own,
/// which does nothing on a Repeater. Intersect would leave nothing of copies that lie apart.
#[test]
fn a_distorted_repeater_is_not_combined_by_its_pathfinder_effect() {
    let drawn = |effects: Vec<Effect>| {
        let mut n = distorted_repeater(900);
        n.appearance.effects = effects;
        let out = bake(&doc_with(n), None).unwrap();
        let (mut paths, mut combining) = (0, 0);
        out.node(NodeId(900)).expect("the baked Repeater").walk(&mut |n| {
            paths += usize::from(matches!(n.kind, NodeKind::Path { .. }));
            combining += usize::from(crate::has_pathfinder(n));
            assert!(!matches!(n.kind, NodeKind::Repeat(_)), "the Repeater is baked");
        });
        (paths, combining)
    };
    let plain = drawn(vec![]);
    assert!(plain.0 > 1 && plain.1 == 0, "{plain:?}");
    assert_eq!(drawn(vec![fx("pathfinder.intersect", json!({}))]), plain);
}

/// Distorted Repeater `id + 1`, wrapped by `wrap` into object `id` with an effect of its own.
type Wrap = fn(u64) -> Node;

/// The objects that a group, a layer, a Pathfinder group and a Grid Repeat take a distorted Repeater
/// into with an effect of their own.
fn holders() -> [(&'static str, Wrap); 4] {
    fn with(mut n: Node, effect: Effect) -> Node {
        n.appearance.effects.push(effect);
        n
    }
    fn moved(n: Node) -> Node {
        with(n, fx("distort.transform", json!({"moveV": 5})))
    }
    fn group(id: u64) -> Node {
        Node::group(NodeId(id), vec![Arc::new(distorted_repeater(id + 1))])
    }
    [
        ("a group", |id| moved(group(id))),
        ("a layer", |id| {
            let mut n = Node::layer(NodeId(id), "Copies", vectorcraft_doc::LayerColor::Preset(0));
            n.children_mut().unwrap().push(Arc::new(distorted_repeater(id + 1)));
            moved(n)
        }),
        ("a Pathfinder group", |id| with(group(id), fx("pathfinder.add", json!({})))),
        ("a Grid Repeat", |id| moved(Node { id: NodeId(id), ..grid(distorted_repeater(id + 1)) })),
    ]
}

/// What baking `n` takes from the objects that distorted Repeaters may generate.
fn repeater_cost(d: &Document, n: &Node) -> usize {
    let _budget = RepeaterBudget::enter();
    let before = REPEATER_LEFT.with(std::cell::Cell::get).unwrap();
    assert!(bake_object(&mut d.clone(), n).is_some());
    before - REPEATER_LEFT.with(std::cell::Cell::get).unwrap()
}

/// Whether `n` is a distorted Repeater or holds one.
fn holds_live(n: &Node) -> bool {
    let mut live = false;
    n.walk(&mut |c| live |= is_distorted_repeater(c));
    if let NodeKind::Repeat(r) = &n.kind {
        live |= r.repeated().iter().any(|c| holds_live(c));
    }
    live
}

/// The distorted Repeaters that the effect of a group, layer or live object takes into its art share
/// the objects of the export: with room for one, the second object keeps its effect and its Repeater,
/// which a writer then finds.
#[test]
fn distorted_repeaters_under_an_effect_share_the_allowance() {
    for (what, wrap) in holders() {
        let mut d = doc_with(wrap(900));
        let layer = d.layers[0].id;
        d.insert(Some(layer), 1, wrap(910)).unwrap();
        // The copies of the first object get new ids, which must not include 910.
        d.fix_next_id();
        let cost = repeater_cost(&d, &wrap(900));
        assert!(cost > 0, "{what}");
        let out = with_repeater_allowance(cost, || bake(&d, None)).unwrap();
        let [first, second] = [900, 910].map(|id| out.node(NodeId(id)).unwrap());
        assert!(!holds_live(first) && first.appearance.effects.is_empty(), "{what}: {first:?}");
        assert!(holds_live(second) && second.appearance.effects.len() == 1, "{what}: {second:?}");
        assert!(found(&out, second), "{what}: a writer finds the Repeater");
        let out = with_repeater_allowance(2 * cost, || bake(&d, None)).unwrap();
        assert!(!holds_live(out.node(NodeId(910)).unwrap()), "{what}: both fit");
    }
}

/// The groups and layers evaluated before the raster effects of an export have limits of their own on
/// distorted Repeaters and nested symbol art, and leave the bake after them its own.
#[test]
fn groups_evaluated_before_raster_effects_have_limits_of_their_own() {
    restore_nested((3, 4));
    let inside = evaluating_before_raster(|| {
        let limits = (nested_counts(), REPEATER_LEFT.get());
        restore_nested((7, 8));
        REPEATER_LEFT.set(Some(1));
        limits
    });
    assert_eq!(inside, ((0, 0), Some(vectorcraft_doc::live::MAX_GENERATED)));
    assert_eq!((nested_counts(), REPEATER_LEFT.get()), ((3, 4), None));
    restore_nested((0, 0));
}

/// A group whose second distorted Repeater does not fit is not evaluated before the raster effects of
/// an export, which warns of it, and what the first one took stays charged for the groups after it.
#[test]
fn a_group_refused_before_raster_effects_keeps_its_repeater_work_charged() {
    let group = |repeaters: &[u64]| {
        let mut g = Node::group(NodeId(900), repeaters.iter().map(|id| Arc::new(distorted_repeater(*id))).collect());
        g.appearance.effects.push(fx("distort.transform", json!({"moveV": 5})));
        g
    };
    let (one, two) = (group(&[901]), group(&[901, 911]));
    let cost = repeater_cost(&doc_with(one.clone()), &one);
    assert!(cost > 1);

    let limit = cost + cost / 2;
    let (d, lost) = (doc_with(two.clone()), group_effects_left_out());
    let (art, left) = with_repeater_allowance(limit, || (drawn_container_before_raster(&d, &two), REPEATER_LEFT.get().unwrap()));
    assert!(art.is_none(), "only one of the Repeaters fits");
    assert!(left < limit, "{left} of {limit} left");
    assert_eq!(group_effects_left_out() - lost, 1);
}

/// A group whose geometry effects draw its members is evaluated before the raster effects of an export,
/// but not with a 3D effect or Vector Halftone.
#[test]
fn groups_with_solids_or_a_halftone_are_not_evaluated_before_raster_effects() {
    let drawn = |ids: &[&str]| {
        let mut g = Node::group(NodeId(900), vec![]);
        g.appearance.effects = ids.iter().map(|id| fx(id, json!({}))).collect();
        draws_members(&g)
    };
    assert!(drawn(&["path.offsetPath"]));
    assert!(!drawn(&[]));
    for id in [crate::solids::EXTRUDE, crate::revolve::REVOLVE, crate::addons::halftone::HALFTONE] {
        assert!(!drawn(&["path.offsetPath", id]), "{id}");
    }
}

/// A group with Crop Marks becomes a group of itself and the marks before the raster effects of an
/// export, and keeps its other effects for its own evaluation.
#[test]
fn a_group_with_crop_marks_has_its_marks_beside_it_before_raster_effects() {
    let member = Node::path(NodeId(901), shapes::rectangle(Rect::new(40.0, 40.0, 80.0, 60.0)), Appearance::default_art());
    let mut g = Node::group(NodeId(900), vec![Arc::new(member)]);
    g.appearance.effects = vec![fx("path.offsetPath", json!({"offset": 10.0})), fx("cropMarks", json!({}))];
    let d = doc_with(g.clone());

    let art = evaluating_before_raster(|| drawn_container_before_raster(&d, &g)).unwrap();
    let [object, marks] = art.children().unwrap().as_slice() else { panic!("the group and its marks") };
    assert_eq!(object.appearance.effects.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["path.offsetPath"]);
    assert_eq!(object.children().unwrap().len(), 1);
    assert!(marks.children().is_some_and(|lines| !lines.is_empty()));
}

/// Groups evaluated before raster effects share the plain-object allowance, including groups with Crop
/// Marks. The export warns of one that does not fit: the later bake has room of its own, but only the
/// images of the members.
#[test]
fn groups_evaluated_before_raster_effects_share_the_object_allowance() {
    for marks in [false, true] {
        let mut group = Node::group(NodeId(900), vec![Arc::new(moved_square(901))]);
        group.appearance.effects.push(fx("distort.transform", json!({"moveH": 30, "copies": 4})));
        if marks {
            group.appearance.effects.push(fx("cropMarks", json!({})));
        }
        let d = doc_with(group.clone());
        let art = drawn_container_before_raster(&d, &group).unwrap();
        let cost = art.count_with_masks() - group.count_with_masks();
        assert!(cost > 0, "the group adds objects");
        assert_eq!(made::Counts::now(), made::Counts::default(), "a standalone evaluation leaves no counts");

        let second = Node { id: NodeId(910), ..group.clone() };
        let before = made::LIMIT.replace(2 * cost - 1);
        let lost = (art_left_out(), group_effects_left_out());
        let fits = evaluating_before_raster(|| [&group, &second].map(|n| drawn_container_before_raster(&d, n).is_some()));
        made::LIMIT.set(before);
        assert_eq!(fits, [true, false], "only one group fits with Crop Marks set to {marks}");
        assert_eq!((art_left_out(), group_effects_left_out()), (lost.0 + 1, lost.1), "the group that did not fit is counted");
        assert_eq!(made::Counts::now(), made::Counts::default());
    }
}

/// A group, layer or compound shape whose distorted Repeater does not fit still has its own fill
/// written, as art under its members, and the Repeater stays live.
#[test]
fn a_refused_repeater_leaves_the_fill_of_the_group_around_it() {
    let color = Color::rgb(0.2, 0.4, 0.6);
    let [group, layer, pathfinder, _] = holders().map(|(what, wrap)| (what, wrap(900)));
    let mut shape = Node::group(NodeId(900), vec![Arc::new(distorted_repeater(901))]);
    shape.extras_mut().compound_shape = true;
    for (what, mut n) in [group, layer, pathfinder, ("a compound shape", shape)] {
        n.appearance.set_fill(Paint::solid(color));
        let out = with_repeater_allowance(0, || bake(&doc_with(n), None)).unwrap();
        let n = out.node(NodeId(900)).unwrap();
        assert!(holds_live(n) && n.appearance.effects.is_empty() && !n.is_compound_shape(), "{what}: {n:?}");
        assert!(path_fills(&out).contains(&color), "{what}: {n:?}");
        assert!(found(&out, n), "{what}: a writer finds the Repeater");
    }
}

/// Baking counts a group, layer or compound shape that loses its own effects to its fill, because the
/// distorted Repeater in it does not fit. One without a fill keeps them and is not counted, and
/// neither is one in a hidden group. One in a hidden key of a blend is, since the steps can show it.
#[test]
fn baking_counts_the_groups_that_lose_their_effects() {
    let [group, layer, pathfinder, _] = holders().map(|(what, wrap)| (what, wrap(900)));
    let shape = compound_shape(Node::group(NodeId(900), vec![Arc::new(distorted_repeater(901))]));
    for (what, n) in [group, layer, pathfinder, ("a compound shape", shape)] {
        for filled in [false, true] {
            let mut n = n.clone();
            if filled {
                n.appearance.set_fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6)));
            }
            let around = Node { visible: false, ..Node::group(NodeId(980), vec![Arc::new(n.clone())]) };
            let (key, lone) = (doc_with(blend(around.clone())), doc_with(lone_blend(around.clone())));
            let hidden = doc_with(around);
            let d = doc_with(n);
            let lost = |run: &dyn Fn()| {
                let before = group_effects_left_out();
                run();
                group_effects_left_out() - before
            };
            assert_eq!(lost(&|| drop(bake(&d, None))), 0, "{what}, filled {filled}: the Repeater fits");
            let refused = |d: &Document| lost(&|| with_repeater_allowance(0, || drop(bake(d, None))));
            assert_eq!(refused(&d), u64::from(filled), "{what}, filled {filled}: the Repeater does not fit");
            // With a limit on copies it is baked with and without them, and counted once.
            for limit in [usize::MAX, 0] {
                let limited = || drop(with_copied_anchor_limit(limit, || with_repeater_allowance(0, || bake(&d, None))));
                assert_eq!(lost(&limited), u64::from(filled), "{what}, filled {filled}: room for {limit} anchors of copies");
            }
            assert_eq!(refused(&hidden), 0, "{what}, filled {filled}: hidden");
            assert_eq!(refused(&key), u64::from(filled), "{what}, filled {filled}: a hidden key of a blend");
            assert_eq!(refused(&lone), 0, "{what}, filled {filled}: the hidden one key of a blend");
        }
    }
}

/// An evaluation that requires whole effects fails when a distorted Repeater does not fit, by itself
/// or in an object whose own effect takes it in, a symbol instance among them, and not when it does
/// fit.
#[test]
fn a_refused_repeater_is_an_incomplete_effect() {
    let shape = compound_shape(Node::group(NodeId(900), vec![Arc::new(distorted_repeater(901))]));
    let held = holders().map(|(what, wrap)| (what, wrap(900)));
    let others = [("a compound shape", shape), ("a Repeater", distorted_repeater(900)), ("a symbol instance", offset_instance(900, "Copies"))];
    let (_, group) = holders()[0];
    for (what, n) in held.into_iter().chain(others) {
        let mut d = doc_with(n.clone());
        d.symbols.push(symbol("Copies", group(700)));
        let whole = || crate::try_whole_effects(|| bake_art(&mut d.clone(), &n).is_some());
        assert_eq!(whole(), Ok(true), "{what}: the Repeater fits");
        assert_eq!(with_repeater_allowance(0, whole), Err(crate::IncompleteEffect), "{what}: the Repeater does not fit");
    }
}

/// The effects of the objects beside a distorted Repeater that does not fit are still baked, in a
/// group and in a live object with an effect of their own, and those two keep their effect.
#[test]
fn a_refused_repeater_leaves_the_effects_of_the_objects_beside_it() {
    let members = |id| {
        let mut square = Node::path(NodeId(950), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        square.appearance.effects.push(fx("path.offsetPath", json!({"offset": 1.0})));
        Node::group(NodeId(id), vec![Arc::new(distorted_repeater(901)), Arc::new(square)])
    };
    for (what, mut n) in [("a group", members(900)), ("a Grid Repeat", Node { id: NodeId(900), ..grid(members(940)) })] {
        n.appearance.effects.push(fx("distort.transform", json!({"moveV": 5})));
        let out = with_repeater_allowance(0, || bake(&doc_with(n), None)).unwrap();
        let n = out.node(NodeId(900)).unwrap();
        assert!(holds_live(n) && n.appearance.effects.len() == 1, "{what}: {n:?}");
        assert!(find(n, 950).unwrap().appearance.effects.is_empty(), "{what}: {n:?}");
    }
}

/// A Repeater takes as much of the allowance in a group with an effect as it takes on its own, so an
/// export that has room for it writes it either way.
#[test]
fn a_distorted_repeater_costs_the_same_under_a_group_effect() {
    let d = Document::new(400.0, 400.0);
    let (_, group) = holders()[0];
    let (alone, grouped) = (repeater_cost(&d, &distorted_repeater(901)), repeater_cost(&d, &group(900)));
    assert!(grouped > 0 && grouped <= alone, "{grouped} in the group, {alone} on its own");
}

/// Object 900: a group of distorted Repeater 901 and, when `past_budget`, squares on top of each
/// other that make more overlapping pairs than a Pathfinder operation takes in.
fn repeater_group(past_budget: bool) -> Node {
    let square = |id| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()));
    let squares = if past_budget { 200 } else { 0 };
    assert!(squares == 0 || squares * (squares - 1) / 2 > crate::group::PATHFINDER_MAX_OVERLAPS as u64);
    Node::group(NodeId(900), std::iter::once(Arc::new(distorted_repeater(901))).chain((0..squares).map(|i| square(1000 + i))).collect())
}

/// `n` with `effects` after its own.
fn with_effects(mut n: Node, effects: &[(&str, serde_json::Value)]) -> Node {
    n.appearance.effects.extend(effects.iter().map(|(id, params)| fx(id, params.clone())));
    n
}

fn compound_shape(mut n: Node) -> Node {
    n.extras_mut().compound_shape = true;
    n
}

/// A distorted Repeater that a Pathfinder operation reads and leaves live, under a Trap effect or in
/// art past the operation's budget, is charged once: an export with room for the Repeater alone
/// bakes it there too, also when the group's own fill reads its shapes.
#[test]
fn a_repeater_that_a_pathfinder_leaves_live_is_charged_once() {
    let trap = ("pathfinder.trap", json!({}));
    let add = ("pathfinder.add", json!({}));
    let nested = Node::group(NodeId(900), vec![Arc::new(Node { id: NodeId(890), ..compound_shape(repeater_group(true)) })]);
    let cases = [
        ("a Trap group", with_effects(repeater_group(false), &[trap])),
        ("a Pathfinder group past its budget", with_effects(repeater_group(true), std::slice::from_ref(&add))),
        ("a compound shape past its budget", compound_shape(repeater_group(true))),
        ("a Pathfinder group of a compound shape past its budget", with_effects(nested, &[add])),
    ];
    let d = Document::new(400.0, 400.0);
    let alone = repeater_cost(&d, &distorted_repeater(901));
    for (what, n) in cases {
        for filled in [false, true] {
            let mut n = n.clone();
            if filled {
                n.appearance.set_fill(Paint::solid(Color::rgb(0.2, 0.4, 0.6)));
            }
            let cost = repeater_cost(&d, &n);
            assert!(cost > 0 && cost <= alone, "{what}, filled {filled}: {cost}, {alone} on its own");
            let out = with_repeater_allowance(alone, || bake(&doc_with(n), None)).unwrap();
            let n = out.node(NodeId(900)).unwrap();
            assert!(!holds_live(n), "{what}, filled {filled}: the Repeater is baked");
            assert!(n.appearance.effects.is_empty() && !n.is_compound_shape(), "{what}, filled {filled}");
        }
    }
}

/// A distorted Repeater that a group's evaluation expands a second time, after a Pathfinder operation
/// left it live, takes no more of the allowance than one that is expanded once.
#[test]
fn a_repeater_expanded_twice_in_one_evaluation_is_charged_once() {
    let d = Document::new(400.0, 400.0);
    let trap = ("pathfinder.trap", json!({}));
    let add = ("pathfinder.add", json!({}));
    let moved = ("distort.transform", json!({"moveV": 5}));
    let cost = |n: Node| repeater_cost(&d, &n);
    let once = cost(with_effects(repeater_group(false), std::slice::from_ref(&add)));
    assert!(once > 0);
    assert_eq!(cost(with_effects(repeater_group(false), &[trap, add])), once, "Trap, then Add");
    let once = cost(with_effects(repeater_group(false), std::slice::from_ref(&moved)));
    assert!(once > 0);
    assert_eq!(cost(with_effects(compound_shape(repeater_group(true)), &[moved])), once, "a compound shape past its budget");
}

/// A group that keeps its effect leaves the allowance to the Repeaters after it, and one of its
/// Repeaters that would fit alone stays live with the other.
#[test]
fn a_group_whose_repeaters_do_not_fit_leaves_room_for_the_next() {
    let (_, wrap) = holders()[0];
    let d = Document::new(400.0, 400.0);
    let cost = repeater_cost(&d, &wrap(900));
    // Its first Repeater fits in what is left and its second one does not.
    let mut two = wrap(900);
    two.children_mut().unwrap().push(Arc::new(distorted_repeater(905)));
    let mut d = doc_with(two);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 1, wrap(910)).unwrap();
    let budget = RepeaterBudget::enter();
    REPEATER_LEFT.with(|c| c.set(Some(2 * cost - 1)));
    let node = d.node(NodeId(900)).unwrap().clone();
    let kept = bake_object(&mut d.clone(), &node).unwrap();
    let live = kept.children().unwrap().iter().map(|c| is_distorted_repeater(c)).collect::<Vec<_>>();
    assert_eq!(live, [true, true]);
    assert_eq!(REPEATER_LEFT.with(std::cell::Cell::get), Some(cost - 1), "only the Repeater that was expanded is charged");
    assert!(!IN_REPEATER.with(std::cell::Cell::get));
    drop(budget);
}

/// Only distorted Repeaters that the export writes take from their allowance: other live objects in a
/// group with an effect do not, and neither does a hidden Repeater there, in an envelope or not.
#[test]
fn other_art_under_a_group_effect_costs_nothing() {
    let square = Node::path(NodeId(950), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let mut plain = Node::group(NodeId(900), vec![Arc::new(grid(square))]);
    plain.appearance.effects.push(fx("distort.transform", json!({"moveV": 5})));
    assert_eq!(repeater_cost(&Document::new(400.0, 400.0), &plain), 0);
    let mut group = plain;
    group.children_mut().unwrap().push(Arc::new(distorted_repeater(970)));
    let cost = repeater_cost(&Document::new(400.0, 400.0), &group);
    assert!(cost > 0);
    let hidden = |n: Node| Node { visible: false, ..n };
    let beside_square = |n: Node| {
        let square = Node::path(NodeId(951), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
        envelope(Node::group(NodeId(952), vec![Arc::new(square), Arc::new(n)]), false)
    };
    for (what, left_out) in [
        ("a Repeater", hidden(distorted_repeater(960))),
        ("a Repeater in an envelope", beside_square(hidden(distorted_repeater(960)))),
        ("a group in an envelope", beside_square(hidden(Node::group(NodeId(953), vec![Arc::new(distorted_repeater(960))])))),
        ("a key of a blend at 0% opacity", Node { opacity: 0.0, ..blend(hidden(distorted_repeater(960))) }),
    ] {
        let mut group = group.clone();
        group.children_mut().unwrap().insert(0, Arc::new(left_out));
        let d = doc_with(group);
        for placing in [None, Some((true, u64::MAX, WrittenLayers::default()))] {
            let what = format!("hidden: {what}, symbols placed: {}", placing.is_some());
            let out = with_repeater_allowance(cost, || bake(&d, placing)).unwrap();
            assert!(out.node(NodeId(900)).unwrap().appearance.effects.is_empty(), "{what}; the group's effect is applied");
        }
    }
}

/// The export writes a hidden Repeater in a group, or one in a hidden sublayer, when it writes hidden
/// objects or layers. The Repeater then counts, and the group's or layer's effect stays with it when
/// it does not fit. Left out of the file, it does not count and the effect is applied.
#[test]
fn a_hidden_repeater_that_the_export_writes_is_charged_under_an_effect() {
    let hidden = |n: Node| Node { visible: false, ..n };
    let moved = |n: Node| with_effects(n, &[("distort.transform", json!({"moveV": 5}))]);
    let layer = |id, member: Node| {
        let mut n = Node::layer(NodeId(id), "Copies", vectorcraft_doc::LayerColor::Preset(0));
        n.children_mut().unwrap().push(Arc::new(member));
        n
    };
    let left_out = WrittenLayers::default();
    let objects = WrittenLayers { hidden_objects: true, ..left_out };
    let layers = WrittenLayers { hidden: true, ..left_out };
    let object = moved(Node::group(NodeId(900), vec![Arc::new(hidden(distorted_repeater(901)))]));
    let sublayer = moved(layer(900, hidden(layer(905, distorted_repeater(901)))));
    for (what, n, written) in [("a hidden object", object, objects), ("in a hidden sublayer", sublayer, layers)] {
        let d = doc_with(n);
        for (written, limit, live) in [(left_out, 0, false), (written, 0, true), (written, vectorcraft_doc::live::MAX_GENERATED, false)] {
            let out = with_repeater_allowance(limit, || bake(&d, Some((true, u64::MAX, written)))).unwrap();
            let n = out.node(NodeId(900)).unwrap();
            assert_eq!(holds_live(n), live, "{what}, {written:?}, room for {limit}");
            assert_eq!(!n.appearance.effects.is_empty(), live, "{what}, {written:?}, room for {limit}: the effect stays");
        }
        // Without symbols placed, the bake does not know what its caller writes: the shown art keeps its effect.
        let out = with_repeater_allowance(0, || bake(&d, None)).unwrap();
        assert!(out.node(NodeId(900)).unwrap().appearance.effects.is_empty(), "{what}, no symbols placed: the effect is applied");
    }
}

/// A bake that places no symbols, as before raster effects are drawn, bakes the hidden Repeaters too.
/// They leave the shown art its allowance.
#[test]
fn a_hidden_repeater_in_no_group_leaves_the_allowance_to_the_shown_art() {
    let hidden = |n: Node| Node { visible: false, ..n };
    let (_, wrap) = holders()[0];
    let cost = repeater_cost(&Document::new(400.0, 400.0), &distorted_repeater(960));
    assert!(cost > 0);
    let in_group = |n: Node| Node::group(NodeId(953), vec![Arc::new(n)]);
    let mut sublayer = Node::layer(NodeId(954), "Hidden", vectorcraft_doc::LayerColor::Preset(0));
    sublayer.children_mut().unwrap().push(Arc::new(distorted_repeater(960)));
    for (what, first, applied) in [
        ("one in a hidden layer", hidden(sublayer), true),
        ("a shown one", distorted_repeater(960), false),
        ("a hidden one", hidden(distorted_repeater(960)), true),
        ("one in a hidden group", hidden(in_group(distorted_repeater(960))), true),
    ] {
        let mut d = doc_with(wrap(900));
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, first).unwrap();
        let out = with_repeater_allowance(cost, || bake(&d, None)).unwrap();
        assert_eq!(out.node(NodeId(900)).unwrap().appearance.effects.is_empty(), applied, "{what} first: the group's effect is applied");
    }
}

/// A distorted Repeater in the opacity mask of an object takes nothing from the allowance, so a group
/// whose own Repeater fits keeps its effect. The group's effect moves a linked mask with the object,
/// and an envelope bends it.
#[test]
fn a_repeater_in_a_mask_leaves_the_allowance_to_the_group() {
    let square = |linked| {
        let mut n = Node::path(NodeId(950), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
        let mut mask = vectorcraft_doc::OpacityMask::new(distorted_repeater(960), true);
        mask.linked = linked;
        n.extras_mut().mask = Some(Box::new(mask));
        n
    };
    let (_, wrap) = holders()[0];
    let cost = repeater_cost(&Document::new(400.0, 400.0), &wrap(900));
    assert!(cost > 0);
    for linked in [false, true] {
        for (what, masked) in [("in the group", square(linked)), ("in an envelope", envelope(square(linked), false))] {
            let mut group = wrap(900);
            group.children_mut().unwrap().insert(0, Arc::new(masked));
            let out = with_repeater_allowance(cost, || bake(&doc_with(group), None)).unwrap();
            let n = out.node(NodeId(900)).unwrap();
            assert!(n.appearance.effects.is_empty() && !holds_live(n), "{what}, linked: {linked}; the group's effect is applied");
        }
    }
}

/// A distorted Repeater in a symbol that only an opacity mask shows takes from the allowance when the export
/// writes masks: with room for one Repeater, that of the object after it stays live. An export that leaves
/// masks out bakes both, also for a mask in the art of the mask.
#[test]
fn a_symbols_repeater_in_a_mask_that_is_left_out_takes_nothing_from_the_allowance() {
    let shown = distorted_repeater(960);
    let cost = repeater_cost(&Document::new(400.0, 400.0), &shown);
    assert!(cost > 0);
    for nested in [false, true] {
        let mask = instance(970, "Copies", craft_geom::Affine::IDENTITY);
        let mask = if nested { masked_square(980, mask, false) } else { mask };
        let mut d = doc_with(masked_square(950, mask, false));
        add_symbol(&mut d, "Copies", distorted_repeater(800));
        let layer = d.layers[0].id;
        d.insert(Some(layer), 1, shown.clone()).unwrap();
        for (masks, live) in [(true, true), (false, false)] {
            let layers = WrittenLayers { masks, ..WrittenLayers::default() };
            let out = with_repeater_allowance(cost, || bake(&d, Some((true, u64::MAX, layers)))).unwrap();
            assert_eq!(holds_live(out.node(NodeId(960)).unwrap()), live, "masks: {masks}, nested: {nested}");
            let art = &out.node(NodeId(950)).unwrap().extras().mask.as_ref().unwrap().art;
            let art = if nested { &art.extras().mask.as_ref().unwrap().art } else { art };
            assert!(!matches!(art.kind, NodeKind::SymbolInstance { .. }) && !holds_live(art), "masks: {masks}, nested: {nested}, {art:?}");
        }
    }
}

/// A Repeater without a distortion takes its boundary only from a path or compound path, so what is
/// in a group there leaves the allowance to the distorted Repeater after it.
#[test]
fn a_repeater_in_an_unused_boundary_leaves_the_allowance_to_the_next_one() {
    let shown = distorted_repeater(960);
    let cost = repeater_cost(&Document::new(400.0, 400.0), &shown);
    assert!(cost > 0);
    let square = Node::path(NodeId(901), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let boundary = Node::group(NodeId(902), vec![Arc::new(distorted_repeater(910))]);
    let spec = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(square)], Arc::new(boundary));
    let mut d = doc_with(Node::new(NodeId(900), NodeKind::Repeat(spec)));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 1, shown).unwrap();
    let out = with_repeater_allowance(cost, || bake(&d, None)).unwrap();
    let NodeKind::Repeat(kept) = &out.node(NodeId(900)).unwrap().kind else { panic!("a Repeater") };
    assert!(kept.boundary().is_some_and(|b| holds_live(b)), "the boundary stays as it is");
    assert!(!holds_live(out.node(NodeId(960)).unwrap()), "the Repeater after it is baked");
}

/// A blend from `key` to a square, whose one step copies the square when `key` is of another kind.
fn blend(key: Node) -> Node {
    let square = Node::path(NodeId(815), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(1), ..Default::default() };
    Node::new(NodeId(810), NodeKind::Blend { children: vec![Arc::new(key), Arc::new(square)], spec: Box::new(spec) })
}

/// What [`crowded_blend`] needs beside the objects of the Repeaters in its key.
const CROWD_ROOM: usize = 8;

/// A blend from `key` to a group of so many squares that its keys do not fit in an allowance of `cost`
/// and [`CROWD_ROOM`] objects, so that the export bakes each key by itself.
fn crowded_blend(key: Node, cost: usize) -> Node {
    let square = Arc::new(Node::path(NodeId(815), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()));
    let crowd = Node::group(NodeId(816), vec![square; cost + CROWD_ROOM]);
    let NodeKind::Blend { spec, .. } = blend(key.clone()).kind else { panic!("a blend") };
    Node::new(NodeId(810), NodeKind::Blend { children: vec![Arc::new(key), Arc::new(crowd)], spec })
}

/// A blend with the one key `key`, which has no steps.
fn lone_blend(key: Node) -> Node {
    Node::new(NodeId(810), NodeKind::Blend { children: vec![Arc::new(key)], spec: Default::default() })
}

/// A compound shape filled with `fill`: a red 40 pt square at `x`, and a red 20 pt square in its middle in
/// shape mode `mode`.
fn ring(id: u64, x: f64, mode: vectorcraft_doc::ShapeMode, fill: Color) -> Node {
    let red = || Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let outer = Node::path(NodeId(id + 1), shapes::rectangle(Rect::new(x, 0.0, x + 40.0, 40.0)), red());
    let mut inner = Node::path(NodeId(id + 2), shapes::rectangle(Rect::new(x + 10.0, 10.0, x + 30.0, 30.0)), red());
    inner.extras_mut().shape_mode = mode;
    let mut n = compound_shape(Node::group(NodeId(id), vec![Arc::new(outer), Arc::new(inner)]));
    n.appearance = Appearance::basic(Paint::solid(fill), Paint::None, 0.0).into();
    n
}

/// A blend of three steps from `a` to `b`, with id 810.
fn three_steps(a: &Node, b: &Node) -> Node {
    let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(3), ..Default::default() };
    Node::new(NodeId(810), NodeKind::Blend { children: vec![Arc::new(a.clone()), Arc::new(b.clone())], spec: Box::new(spec) })
}

/// The filled shapes that a writer draws for the object with id 810, back to front: the color and the
/// number of contours of each.
fn drawn_shapes(d: &Document) -> Vec<(Color, usize)> {
    let mut out = vec![];
    crate::expand_live_deep(Some(d), d.node(NodeId(810)).unwrap()).walk(&mut |n| {
        if let (Some(color), Some((path, _))) = (n.appearance.fill_paint().color(), geometry(n)) {
            out.push((color, path.subpaths.len()));
        }
    });
    out
}

/// A blend between a compound shape and a plain group bakes to the steps the canvas draws: copies of
/// the nearer key in its own paint, the hole of the compound shape among them.
#[test]
fn baking_keeps_the_steps_between_a_compound_shape_and_a_group() {
    let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    let square = |id: u64, x: f64| {
        let fill = Appearance::basic(Paint::solid(red), Paint::None, 0.0);
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 40.0, 40.0)), fill))
    };
    let shape = ring(820, 0.0, vectorcraft_doc::ShapeMode::Subtract, blue);
    let group = Node::group(NodeId(830), vec![square(831, 200.0), square(832, 260.0)]);
    let (shapes, groups) = (|n: usize| vec![(blue, 2); n], |n: usize| vec![(red, 1); 2 * n]);
    // The step halfway is nearer the front key.
    let cases = [(three_steps(&shape, &group), [shapes(2), groups(3)].concat()), (three_steps(&group, &shape), [groups(2), shapes(3)].concat())];
    for (n, want) in cases {
        for placing in [None, Some((true, u64::MAX, WrittenLayers::default()))] {
            let out = bake(&doc_with(n.clone()), placing).unwrap();
            assert_eq!(drawn_shapes(&out), want, "symbols placed: {}", placing.is_some());
        }
    }
}

/// A blend between compound shapes in different shape modes bakes to the areas of its steps, which have
/// the modes of the nearer key: with a hole nearer the shape that subtracts, and without one nearer the
/// shape that adds. In a group that is a key of another blend too.
#[test]
fn baking_keeps_the_shape_modes_of_the_steps_between_compound_shapes() {
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let (cut, whole) = (ring(820, 0.0, vectorcraft_doc::ShapeMode::Subtract, blue), ring(830, 200.0, vectorcraft_doc::ShapeMode::Add, blue));
    let grouped = |id: u64, n: &Node| Node::group(NodeId(id), vec![Arc::new(n.clone())]);
    for (n, want) in [
        (three_steps(&cut, &whole), [2, 2, 1, 1, 1]),
        (three_steps(&whole, &cut), [1, 1, 2, 2, 2]),
        (three_steps(&grouped(840, &cut), &grouped(850, &whole)), [2, 2, 1, 1, 1]),
    ] {
        for placing in [None, Some((true, u64::MAX, WrittenLayers::default()))] {
            let out = bake(&doc_with(n.clone()), placing).unwrap();
            assert_eq!(drawn_shapes(&out), want.map(|contours| (blue, contours)), "symbols placed: {}", placing.is_some());
        }
    }
}

/// When the steps between compound shapes do not fit in what the export may generate, the blend keeps
/// its two keys, baked, and an evaluation that requires whole effects fails. A shown blend is counted
/// once, and a hidden one is not.
#[test]
fn a_blend_of_compound_shapes_that_does_not_fit_keeps_its_baked_keys() {
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let shape = |id: u64, x: f64| ring(id, x, vectorcraft_doc::ShapeMode::Subtract, blue);
    for visible in [true, false] {
        let d = doc_with(Node { visible, ..three_steps(&shape(820, 0.0), &shape(830, 200.0)) });
        for (allowance, keys, whole) in [(0, 2, false), (vectorcraft_doc::live::MAX_GENERATED, 1, true)] {
            let baked = || with_repeater_allowance(allowance, || bake(&d, None)).unwrap();
            let before = blend_steps_left_out();
            let out = baked();
            let case = format!("room for {allowance}, visible: {visible}");
            assert_eq!(blend_steps_left_out() - before, u64::from(visible && !whole), "{case}");
            let blend = out.node(NodeId(810)).unwrap();
            assert!(matches!(blend.kind, NodeKind::Blend { .. }) && !holds_compound_shape(blend), "{case}: {blend:?}");
            assert_eq!(blend.children().unwrap().len(), keys, "{case}");
            assert_eq!(crate::try_whole_effects(baked).is_ok(), whole, "{case}");
        }
    }
}

/// With a limit on copies, a blend whose key makes copies is baked with and without them. When its
/// steps do not fit, it is counted once.
#[test]
fn a_blend_of_compound_shapes_whose_key_makes_copies_is_counted_once() {
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let [mut front, back] = [(820, 0.0), (830, 200.0)].map(|(id, x)| ring(id, x, vectorcraft_doc::ShapeMode::Subtract, blue));
    front.appearance.effects.push(fx("distort.transform", json!({"moveV": 60, "copies": 1})));
    let d = doc_with(three_steps(&front, &back));
    for limit in [usize::MAX, 0] {
        let before = blend_steps_left_out();
        let (_, copies) = with_copied_anchor_limit(limit, || with_repeater_allowance(0, || bake(&d, None)));
        assert_eq!(blend_steps_left_out() - before, 1, "room for {limit} anchors of copies");
        assert_eq!(blends_left_out_since(before), Some(HashSet::from([NodeId(810)])), "room for {limit} anchors of copies");
        assert_eq!((copies.anchors > 0, copies.left_out), (limit > 0, limit == 0), "room for {limit} anchors of copies");
    }
}

/// A blend whose steps exhaust the copy room still bakes the Transform copy of its key.
#[test]
fn discarded_blend_steps_leave_copy_room_for_the_keys() {
    let copied = with_effects(blue_square(820, 10.0), &[("distort.transform", json!({"moveV": 60, "copies": 1}))]);
    let marked = with_effects(blue_square(830, 250.0), &[("cropMarks", json!({}))]);
    let room = vectorcraft_doc::live::own_anchors(&copied);
    let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(5), ..Default::default() };
    let n = Node::new(NodeId(810), NodeKind::Blend { children: vec![Arc::new(copied), Arc::new(marked)], spec: Box::new(spec) });
    let d = doc_with(n);
    // The copy room holds four of the five steps, so all of them are dropped.
    let (out, copies) = with_copied_anchor_limit(room, || with_repeater_allowance(8, || bake(&d, None).unwrap()));
    let [first, _] = out.node(NodeId(810)).unwrap().children().unwrap().as_slice() else { panic!("two baked keys") };
    assert!(first.geometric_bounds().unwrap().height() > 60.0, "{first:?}");
    assert!(copies.anchors > 0 && !copies.left_out, "{copies:?}");
}

/// Steps that could be made but hold more anchors than the limit give way to the Transform copy of a key,
/// which fits without them. The blend is then counted as one without its steps. With room for the steps
/// they stay, and without room for the copy the key has none.
#[test]
fn blend_steps_past_the_copy_limit_give_way_to_the_copies_of_the_keys() {
    let copied = with_effects(blue_square(820, 10.0), &[("distort.transform", json!({"moveV": 60, "copies": 1}))]);
    let own = vectorcraft_doc::live::own_anchors(&copied);
    let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(3), ..Default::default() };
    let children = vec![Arc::new(copied), Arc::new(blue_square(830, 250.0))];
    let d = doc_with(Node::new(NodeId(810), NodeKind::Blend { children, spec: Box::new(spec) }));
    let baked = |limit: usize| {
        let before = blend_steps_left_out();
        let (out, copies) = with_copied_anchor_limit(limit, || bake(&d, None).unwrap());
        let blend = out.node(NodeId(810)).unwrap();
        let first = matches!(blend.kind, NodeKind::Blend { .. }).then(|| blend.children().unwrap()[0].geometric_bounds().unwrap().height());
        (first.map(|h| h > 60.0), blend_steps_left_out() - before, copies.anchors, copies.left_out)
    };
    assert_eq!(baked(own), (Some(true), 1, own, false), "room for the copy of the key");
    assert_eq!(baked(own - 1), (Some(false), 1, 0, true), "room for no copy");
    let (first, lost, _, left_out) = baked(usize::MAX);
    assert_eq!((first, lost, left_out), (None, 0, false), "room for everything");
}

/// A bake that runs again because an effect was left incomplete starts from the copies counted before it: a
/// copy that just fits stays. So it is in two bakes one after another, and what an earlier object holds stays.
#[test]
fn a_bake_that_runs_again_counts_its_copies_once() {
    let object = |id: u64| {
        let mut n = with_effects(blue_square(id, 10.0), &[("distort.transform", json!({"moveV": 60, "copies": 1}))]);
        n.appearance.effects.insert(0, fx("plugin.test.effects.absent", json!({})));
        n
    };
    let own = vectorcraft_doc::live::own_anchors(&object(820));
    let mut d = doc_with(object(820));
    let layer = d.layers[0].id;
    d.insert(Some(layer), usize::MAX, object(830)).unwrap();
    let copied = |limit: usize| {
        let bake = || crate::counting_incomplete_bakes(|| bake(&d, None).unwrap());
        let (out, copies) = with_copied_anchor_limit(limit, bake);
        let tall = [820, 830].map(|id| out.node(NodeId(id)).unwrap().geometric_bounds().unwrap().height() > 60.0);
        (tall, copies.anchors, copies.left_out)
    };
    assert_eq!(copied(2 * own), ([true; 2], 2 * own, false), "room for both copies");
    assert_eq!(copied(own), ([true, false], own, true), "room for one");
    let ((), copies) = with_copied_anchor_limit(2 * own, || {
        let first = doc_with(object(840));
        drop(bake(&first, None));
        crate::counting_incomplete_bakes(|| drop(bake(&doc_with(object(820)), None)));
    });
    assert_eq!((copies.anchors, copies.left_out), (2 * own, false), "beside an object baked before");
}

/// An incomplete effect in an opacity mask is reported by an export that writes masks, and not by one that
/// leaves them out. On the page both report it. The effect is in the art of a symbol.
#[test]
fn an_incomplete_effect_in_a_mask_counts_for_exports_with_masks() {
    let lost = with_effects(blue_square(910, 10.0), &[("plugin.test.effects.absent", json!({}))]);
    let instance = Node::new(NodeId(920), NodeKind::SymbolInstance { symbol: "Lost".into(), xf: Default::default() });
    let mask = vectorcraft_doc::OpacityMask::new(instance.clone(), true);
    let masked = blue_square(900, 10.0).with_mask(Some(Box::new(mask)));
    let reports = [masked, instance].map(|n| {
        let mut d = doc_with(n);
        d.symbols.push(vectorcraft_doc::Symbol { name: "Lost".into(), art: Arc::new(lost.clone()), dynamic: false });
        [true, false].map(|masks| leaves_effect_incomplete(&d, WrittenLayers { masks, ..Default::default() }))
    });
    assert_eq!(reports, [[true, false], [true, true]], "in the mask, on the page");
}

/// Blends whose steps give way to the copies of their keys leave later objects the rest of the limit:
/// each of five blends and the square after them has its copy.
#[test]
fn blend_steps_that_give_way_leave_room_for_the_copies_of_later_objects() {
    let copied = |id, x| with_effects(blue_square(id, x), &[("distort.transform", json!({"moveV": 60, "copies": 1}))]);
    let own = vectorcraft_doc::live::own_anchors(&copied(900, 0.0));
    let mut d = doc_with(copied(900, 0.0));
    let layer = d.layers[0].id;
    for i in 0..5 {
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(10), ..Default::default() };
        let children = vec![Arc::new(copied(820 + i, 10.0)), Arc::new(blue_square(830 + i, 250.0))];
        d.insert(Some(layer), 0, Node::new(NodeId(810 + i), NodeKind::Blend { children, spec: Box::new(spec) })).unwrap();
    }
    let (_, copies) = with_copied_anchor_limit(6 * own, || bake(&d, None).unwrap());
    assert_eq!((copies.anchors, copies.left_out), (6 * own, false));
}

/// Once the blends whose steps gave way had twice the limit as their room together, a later blend keeps
/// its keys without trying the steps, also when they fit. The rooms are 6, 5 and 4 copies.
#[test]
fn blends_after_enough_steps_gave_way_keep_their_keys() {
    let copied = |id| with_effects(blue_square(id, 10.0), &[("distort.transform", json!({"moveV": 60, "copies": 1}))]);
    let own = vectorcraft_doc::live::own_anchors(&copied(820));
    let blend = |id, steps, children| {
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(steps), ..Default::default() };
        Node::new(NodeId(id), NodeKind::Blend { children, spec: Box::new(spec) })
    };
    for (earlier, tried) in [(2, true), (3, false)] {
        let mut d = doc_with(blend(850, 1, vec![Arc::new(wide(blue_square(851, 10.0))), Arc::new(wide(blue_square(852, 250.0)))]));
        let layer = d.layers[0].id;
        for i in 0..earlier {
            let children = vec![Arc::new(copied(820 + i)), Arc::new(blue_square(830 + i, 250.0))];
            d.insert(Some(layer), 0, blend(810 + i, 10, children)).unwrap();
        }
        let before = blend_steps_left_out();
        let (_, copies) = with_copied_anchor_limit(6 * own, || bake(&d, None).unwrap());
        let mut lost: HashSet<NodeId> = (0..earlier).map(|i| NodeId(810 + i)).collect();
        if !tried {
            lost.insert(NodeId(850));
        }
        assert_eq!(blends_left_out_since(before), Some(lost), "after {earlier} blends");
        assert!(!copies.left_out, "after {earlier} blends");
    }
}

/// Type that a Transform effect on its group copies is one element of a knockout group around them, with
/// the data of the type on it, so a writer that takes plain groups apart there still writes the data.
#[test]
fn copied_type_in_a_knockout_group_is_one_element_with_its_data() {
    if skip_without_craft_fonts() {
        return;
    }
    let data = vec![("part".to_owned(), "label".to_owned())];
    let mut text = type_node(50);
    text.edit_attrs(|a| a.data = data.clone());
    let mut inner = Node::group(NodeId(52), vec![Arc::new(text)]);
    inner.appearance.effects.push(fx("distort.transform", json!({"moveH": 200, "copies": 1})));
    let mut outer = Node::group(NodeId(53), vec![Arc::new(inner)]);
    outer.knockout = Knockout::On;
    let out = bake_document(&doc_with(outer)).unwrap();
    assert_eq!(type_origins(&out).len(), 2, "the copies stay type");
    let elements = Node::knockout_elements(out.node(NodeId(53)).unwrap().children().unwrap());
    let written: Vec<_> = elements.iter().map(|n| n.extras().attrs.as_deref().map(|a| a.data.clone())).collect();
    assert_eq!(written, [Some(data)]);
}

#[test]
fn blend_steps_that_exceed_the_copy_limit_leave_baked_keys() {
    let children = vec![Arc::new(wide(blue_square(820, 10.0))), Arc::new(wide(blue_square(830, 250.0)))];
    let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(5), ..Default::default() };
    let d = doc_with(Node::new(NodeId(810), NodeKind::Blend { children, spec: Box::new(spec) }));

    let before = blend_steps_left_out();
    let (out, _) = with_copied_anchor_limit(0, || bake(&d, None).unwrap());
    let NodeKind::Blend { children: keys, .. } = &out.node(NodeId(810)).unwrap().kind else { panic!("a live blend") };
    assert_eq!(keys.len(), 2);
    for key in keys {
        assert!(key.appearance.effects.is_empty());
        assert!(key.geometric_bounds().unwrap().width() > 20.0);
    }
    assert_eq!(blend_steps_left_out() - before, 1);

    // Past the refund, the refused steps take what was made of them, not all that the export may generate.
    let room = vectorcraft_doc::live::MAX_GENERATED;
    let ((), left) = within_allowance(room, || {
        DISCARDED_STEPS_LEFT.set(0);
        with_copied_anchor_limit(0, || bake(&d, None).unwrap());
    });
    assert!((room - 1_000..room).contains(&left), "{left} of {room} objects");

    let before = blend_steps_left_out();
    let (out, _) = with_copied_anchor_limit(usize::MAX, || bake(&d, None).unwrap());
    let NodeKind::Group { children: keys, .. } = &out.node(NodeId(810)).unwrap().kind else { panic!("the art of the blend") };
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0].children().unwrap().len(), 7);
    assert_eq!(blend_steps_left_out(), before);
}

/// [`keeping_spot_blends`] leaves a blend of compound shapes live too when their colors link to different
/// spot colors, with its keys baked. It is not counted as one whose steps did not fit.
#[test]
fn a_blend_of_compound_shapes_in_different_spot_colors_is_kept_live() {
    let [mut front, back] = [(820, 0.0), (830, 200.0)].map(|(id, x)| ring(id, x, vectorcraft_doc::ShapeMode::Subtract, Color::BLACK));
    let process = doc_with(three_steps(&front, &back));
    let registration = Paint::Solid { color: Color::BLACK, swatch: Some(vectorcraft_doc::color::swatch::REGISTRATION.into()), tint: 1.0 };
    front.appearance.set_fill(registration);
    let spot = doc_with(three_steps(&front, &back));
    for (what, d, keys) in [("process colors", process, 1), ("a spot color and a process color", spot, 2)] {
        let before = blend_steps_left_out();
        let out = keeping_spot_blends(|| bake_document(&d)).unwrap();
        let blend = out.node(NodeId(810)).unwrap();
        assert!(matches!(blend.kind, NodeKind::Blend { .. }) && !holds_compound_shape(blend), "{what}: {blend:?}");
        assert_eq!((blend.children().unwrap().len(), blend_steps_left_out() - before), (keys, 0), "{what}");
    }
}

/// The ids of the blends baked key by key are held up to a limit, and their count goes on past it.
#[test]
fn the_ids_of_lost_blends_are_held_up_to_a_limit() {
    let mut lost = LostBlends { count: 7, latest: VecDeque::new() };
    let most = MAX_LOST_BLENDS as u64;
    (0..=most).for_each(|id| lost.add(NodeId(id)));
    assert_eq!((lost.count, lost.latest.len()), (8 + most, MAX_LOST_BLENDS));
    assert_eq!((lost.first_since(7), lost.first_since(8)), (None, Some(0)));
    assert_eq!(lost.since(6 + most), [NodeId(most - 1), NodeId(most)]);
    lost.forget_since(7 + most);
    assert_eq!((lost.count, lost.latest.back()), (7 + most, Some(&NodeId(most - 1))));
    lost.forget_since(7);
    assert_eq!((lost.count, lost.latest.len()), (7, 0));
}

/// A blue 20 pt square with its left side at `x`.
fn blue_square(id: u64, x: f64) -> Node {
    let blue = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
    Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 10.0, x + 20.0, 30.0)), blue)
}

/// `n` with an Offset Path effect that adds 8 pt on each side.
fn wide(n: Node) -> Node {
    with_effects(n, &[("path.offsetPath", json!({"offset": 8.0}))])
}

/// The keys and steps that a writer draws for the blend with id 810, back to front.
fn drawn_steps(d: &Document) -> Vec<Arc<Node>> {
    let art = crate::expand_live_deep(Some(d), d.node(NodeId(810)).unwrap());
    let steps = art.children().unwrap();
    // A blend that is baked with its steps has one key, the group of them.
    if let [group] = steps.as_slice() { group.children().unwrap().clone() } else { steps.clone() }
}

/// Asserts that the keys and steps a writer draws for blend 810 are centered at 20, 80, 140, 200 and
/// 260 across, the first key and the step after it 36 pt wide and the others 20 pt.
fn assert_wide_then_narrow(d: &Document, what: &str) {
    let steps = drawn_steps(d);
    assert_eq!(steps.len(), 5, "{what}");
    for (i, (step, half)) in steps.iter().zip([18.0, 18.0, 10.0, 10.0, 10.0]).enumerate() {
        let (b, center) = (step.geometric_bounds().unwrap(), 20.0 + 60.0 * i as f64);
        assert!((b.x0 - center + half).abs() < 0.01 && (b.x1 - center - half).abs() < 0.01, "{what}, step {i}: {b:?}");
    }
}

/// The canvas gives each step the effects of the nearer key, so a step between a key with an Offset
/// Path effect and one without it is offset or is not, and none is offset in part.
#[test]
fn baking_gives_the_steps_of_a_blend_the_effects_of_the_nearer_key() {
    let group = |id: u64, n: Node| Node::group(NodeId(id), vec![Arc::new(n)]);
    let filled = |id: u64, x: f64| {
        let mut n = group(id, blue_square(id + 1, x));
        n.appearance = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0).into();
        n
    };
    let mut wide_fill = filled(820, 10.0);
    wide_fill.appearance.fill_mut().unwrap().effects.push(fx("path.offsetPath", json!({"offset": 8.0})));
    let inner = Node { id: NodeId(860), ..three_steps(&wide(blue_square(861, 10.0)), &wide(blue_square(862, 10.0))) };
    for (what, a, b) in [
        ("a path", wide(blue_square(820, 10.0)), blue_square(830, 250.0)),
        ("a group", wide(group(820, blue_square(821, 10.0))), group(830, blue_square(831, 250.0))),
        ("a member of a group", group(820, wide(blue_square(821, 10.0))), group(830, blue_square(831, 250.0))),
        ("the fill of a group", wide_fill, filled(830, 250.0)),
        ("a blend", inner, blue_square(830, 250.0)),
    ] {
        for placing in [None, Some((true, u64::MAX, WrittenLayers::default()))] {
            let out = bake(&doc_with(three_steps(&a, &b)), placing).unwrap();
            assert_wide_then_narrow(&out, &format!("{what}, symbols placed: {}", placing.is_some()));
        }
    }
}

/// A blend's own adjustment applies after the steps take the hue shift from the nearer key.
#[test]
fn baking_applies_a_blend_adjustment_after_step_adjustments() {
    let first = with_effects(blue_square(820, 10.0), &[("adjust.hueSaturation", json!({"hue": 120}))]);
    // Increasing contrast leaves pure red and blue at the channel limits.
    let blend = with_effects(three_steps(&first, &blue_square(830, 250.0)), &[("adjust.brightnessContrast", json!({"contrast": 10}))]);
    let out = bake(&doc_with(blend), None).unwrap();
    let steps = drawn_steps(&out);
    assert_eq!(steps.len(), 5);
    let fill = |n: &Node| n.appearance.fill_paint().color().unwrap().to_hex();
    assert_eq!([1, 2, 3].map(|i| fill(&steps[i])), ["#ff0000", "#0000ff", "#0000ff"]);
}

/// When the steps of an adjusted blend do not fit, its keys take their own adjustments and then those of
/// the blend.
#[test]
fn an_adjusted_blend_that_does_not_fit_keeps_its_adjusted_keys() {
    let shift = [("adjust.hueSaturation", json!({"hue": 120}))];
    let blend = with_effects(three_steps(&with_effects(blue_square(820, 10.0), &shift), &blue_square(830, 250.0)), &shift);
    let before = blend_steps_left_out();
    let out = with_repeater_allowance(0, || bake(&doc_with(blend), None)).unwrap();
    assert_eq!(blend_steps_left_out() - before, 1);
    let keys = out.node(NodeId(810)).unwrap().children().unwrap();
    let fills: Vec<String> = keys.iter().map(|k| k.appearance.fill_paint().color().unwrap().to_hex()).collect();
    assert_eq!(fills, ["#00ff00", "#ff0000"]);
}

/// The steps between instances of two symbols show the symbol of the nearer key, with the effects in its
/// art applied, also when that key is hidden.
#[test]
fn baking_places_the_symbol_of_the_nearer_key_in_the_steps() {
    let mut narrow = with_effects(blue_square(702, 10.0), &[("path.offsetPath", json!({"offset": -2.0}))]);
    let NodeKind::Path { path, .. } = &mut narrow.kind else { panic!("a path") };
    *path = shapes::rectangle(Rect::new(8.0, 8.0, 32.0, 32.0));
    for visible in [true, false] {
        let key = Node { visible, ..instance(900, "Wide", Affine::IDENTITY) };
        let mut d = doc_with(three_steps(&key, &instance(910, "Narrow", Affine::translate((240.0, 0.0)))));
        d.symbols.push(symbol("Wide", wide(blue_square(701, 10.0))));
        d.symbols.push(symbol("Narrow", narrow.clone()));
        let out = bake(&d, Some((true, u64::MAX, WrittenLayers::default()))).unwrap();
        if visible {
            assert_wide_then_narrow(&out, "shown keys");
        } else {
            let steps = drawn_steps(&out);
            assert_eq!((steps.len(), steps[0].visible, steps[1].visible), (5, false, true));
            let b = steps[1].geometric_bounds().unwrap();
            assert!((b.x0 - 62.0).abs() < 0.01 && (b.x1 - 98.0).abs() < 0.01, "{b:?}");
        }
    }
}

/// The steps between a distorted Repeater and a square are copies of the nearer key: the copies of the
/// Repeater, or one square.
#[test]
fn baking_keeps_the_steps_between_a_distorted_repeater_and_a_path() {
    let paths = |n: &Node| {
        let mut count = 0;
        n.walk(&mut |c| count += usize::from(matches!(c.kind, NodeKind::Path { .. })));
        count
    };
    let out = bake(&doc_with(three_steps(&distorted_repeater(900), &blue_square(830, 250.0))), None).unwrap();
    let counts: Vec<usize> = drawn_steps(&out).iter().map(|n| paths(n)).collect();
    assert_eq!(counts.len(), 5);
    assert!(counts[0] > 1 && counts[1] > 1, "{counts:?}");
    assert_eq!(counts[2..], [1, 1, 1]);
}

/// When the steps do not fit, the blend can still bake its Repeater key with room for that key alone.
#[test]
fn a_blend_whose_steps_do_not_fit_bakes_its_repeater_key() {
    let repeater = distorted_repeater(900);
    let d = doc_with(three_steps(&repeater, &blue_square(830, 250.0)));
    let cost = repeater_cost(&d, &repeater);
    assert!(cost > 0);
    let out = with_repeater_allowance(cost, || bake(&d, None)).unwrap();
    let [first, _] = out.node(NodeId(810)).unwrap().children().unwrap().as_slice() else { panic!("two baked keys") };
    assert!(matches!(first.kind, NodeKind::Group { .. }) && !holds_live(first), "{first:?}");
}

/// A blend whose keys have nothing to bake stays as it is and takes nothing from the allowance, with a
/// drop shadow on a key too.
#[test]
fn a_blend_of_keys_with_nothing_to_bake_stays_live() {
    let shadowed = with_effects(blue_square(820, 10.0), &[("stylize.dropShadow", json!({}))]);
    let mut d = doc_with(three_steps(&shadowed, &blue_square(830, 250.0)));
    let layer = d.layers[0].id;
    // The effect of the object after it makes the export bake the document.
    d.insert(Some(layer), 1, wide(blue_square(870, 10.0))).unwrap();
    for placing in [None, Some((true, u64::MAX, WrittenLayers::default()))] {
        let before = blend_steps_left_out();
        let out = with_repeater_allowance(0, || bake(&d, placing)).unwrap();
        assert_eq!(out.node(NodeId(810)), d.node(NodeId(810)), "symbols placed: {}", placing.is_some());
        assert_eq!(blend_steps_left_out(), before);
    }
}

/// When the steps between instances do not fit in what the export may generate, the blend is counted,
/// and the symbol art made for the steps leaves the limit on placed art to the keys.
#[test]
fn a_blend_of_instances_that_does_not_fit_places_its_keys() {
    let placed = |x: f64, id: u64| instance(id, "Wide", Affine::translate((x, 0.0)));
    let with_symbol = |n: Node| {
        let mut d = doc_with(n);
        let squares = [wide(blue_square(701, 10.0)), blue_square(702, 10.0), blue_square(703, 10.0), blue_square(704, 10.0)];
        d.symbols.push(symbol("Wide", Node::group(NodeId(700), squares.map(Arc::new).to_vec())));
        d
    };
    let export = |most| Some((true, most, WrittenLayers::default()));
    let one = bake(&with_symbol(placed(0.0, 900)), export(u64::MAX)).unwrap();
    let size = one.node(NodeId(900)).unwrap().count_with_masks() as u64;
    let d = with_symbol(three_steps(&placed(0.0, 900), &placed(240.0, 910)));
    // Room for the instances in the steps and not for their art, and room for all of it but for the limit
    // on placed art.
    for limit in [8, vectorcraft_doc::live::MAX_GENERATED] {
        let before = blend_steps_left_out();
        let out = with_repeater_allowance(limit, || bake(&d, export(2 * size))).unwrap();
        assert_eq!(blend_steps_left_out() - before, 1, "room for {limit}");
        let keys = out.node(NodeId(810)).unwrap().children().unwrap().iter().map(|k| matches!(k.kind, NodeKind::Group { .. }));
        assert_eq!(keys.collect::<Vec<_>>(), [true, true], "both keys are placed with room for {limit}");
    }
}

/// A blend at 0% opacity bakes its keys and leaves the generation room to a shown blend.
#[test]
fn an_undrawn_blend_leaves_room_for_a_shown_blend() {
    let shown = three_steps(&wide(blue_square(820, 10.0)), &wide(blue_square(830, 250.0)));
    let alone = bake(&doc_with(shown.clone()), None).unwrap();
    let room = alone.node(NodeId(810)).unwrap().count_with_masks();
    let mut clear = three_steps(&wide(blue_square(850, 10.0)), &wide(blue_square(860, 250.0)));
    (clear.id, clear.opacity) = (NodeId(840), 0.0);
    let mut d = doc_with(clear);
    d.insert(Some(d.layers[0].id), 1, shown).unwrap();
    for placing in [None, Some((true, u64::MAX, WrittenLayers::default()))] {
        let lost = blend_steps_left_out();
        let out = with_repeater_allowance(room, || bake(&d, placing)).unwrap();
        let clear = out.node(NodeId(840)).unwrap().children().unwrap();
        assert_eq!(clear.len(), 2);
        assert!(clear.iter().all(|k| k.geometric_bounds().unwrap().width() > 20.0));
        assert_eq!(out.node(NodeId(810)).unwrap().children().unwrap().len(), 1);
        assert_eq!(blend_steps_left_out(), lost);
    }
}

/// A live symbol at the drawn depth limit leaves room to bake the other key, one key at a time.
#[test]
fn a_blend_with_a_live_symbol_at_the_depth_limit_keeps_its_baked_keys() {
    use vectorcraft_doc::depth::{DrawnHeights, MAX_DRAWN_DEPTH};

    let first = wide(blue_square(820, 10.0));
    let second = instance(830, "A", Affine::translate((240.0, 0.0)));
    let mut d = doc_with(three_steps(&first, &second));
    // The key is 3 deep, followed by four symbol definitions 31 levels deep and a square.
    for (i, (name, next)) in [("A", "B"), ("B", "C"), ("C", "D"), ("D", "E")].into_iter().enumerate() {
        let base = 1000 * (i as u64 + 1);
        add_symbol(&mut d, name, in_groups(base, 30, instance(base + 100, next, Affine::IDENTITY)));
    }
    add_symbol(&mut d, "E", blue_square(5000, 10.0));
    assert_eq!(DrawnHeights::of(&d).deepest(&d.layers[0], 1), MAX_DRAWN_DEPTH);
    for place_symbols in [false, true] {
        let before = blend_steps_left_out();
        let out = if place_symbols { bake_document_placing_symbols(&d, true, WrittenLayers::default()) } else { bake_document(&d) }.unwrap();
        assert_eq!(blend_steps_left_out() - before, 1, "place_symbols: {place_symbols}");
        let [first, second] = out.node(NodeId(810)).unwrap().children().unwrap().as_slice() else { panic!("two baked keys") };
        assert!(first.geometric_bounds().unwrap().width() > 20.0);
        assert!(matches!(second.kind, NodeKind::SymbolInstance { .. }));
        assert_eq!(DrawnHeights::of(&out).deepest(&out.layers[0], 1), MAX_DRAWN_DEPTH);
    }
}

/// A blend inside a distorted Repeater keeps its baked keys when the group of steps draws too deep.
#[test]
fn a_blend_inside_a_repeater_bakes_its_keys_at_the_depth_limit() {
    use vectorcraft_doc::depth::{DrawnHeights, MAX_DRAWN_DEPTH};

    let n = three_steps(&wide(blue_square(820, 10.0)), &blue_square(830, 250.0));
    let mut d = doc_with(n.clone());
    let heights = DrawnHeights::default();
    let placing = placing_no_symbols(WrittenLayers::default());
    let depth = MAX_DRAWN_DEPTH - 1;
    let before = blend_steps_left_out();
    let baked = {
        let _inside = InRepeater::enter(NodeId(0));
        let _restore = Restore(
            PLACING.with(|p| p.replace(Some(Rc::new(placing)))),
            PLACED_NODES.get(),
            DROPPED_NODES.get(),
            LEVEL.replace(depth),
            UNWRITTEN.get(),
            COUNTING.get(),
            CLIPPING_PATH.get(),
            DRAWN_HEIGHTS.take(),
        );
        bake_object(&mut d, &n).unwrap()
    };
    assert_eq!(blend_steps_left_out() - before, 1);
    assert_eq!(heights.deepest(&baked, depth), MAX_DRAWN_DEPTH);
    let [first, _] = baked.children().unwrap().as_slice() else { panic!("two baked keys") };
    assert!(first.geometric_bounds().unwrap().width() > 20.0);
}

/// An omitted step in a Repeater copy is reported under the Repeater's id when the blend has no id.
#[test]
fn a_blend_without_an_id_reports_its_enclosing_repeater() {
    use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;

    let repeater = NodeId(900);
    let mut blend = three_steps(&wide(blue_square(820, 10.0)), &blue_square(830, 250.0));
    let mut d = doc_with(blend.clone());
    let level = LEVEL.replace(MAX_DRAWN_DEPTH - 1);
    for (id, source, reported) in [(0, repeater, repeater), (810, repeater, NodeId(810)), (0, NodeId(0), NodeId(0))] {
        blend.id = NodeId(id);
        let before = blend_steps_left_out();
        let baked = charged_to_repeaters(source, |_| Ok(bake_object(&mut d, &blend))).ok().flatten().unwrap();
        assert_eq!(baked.children().unwrap().len(), 2);
        assert_eq!(blends_left_out_since(before), Some(HashSet::from([reported])));
    }
    LEVEL.set(level);
}

/// Only the outer blend is reported when its discarded steps contain nested blends that draw too
/// deep. The inner blend in the retained key has room to bake its steps.
#[test]
fn discarded_blend_steps_do_not_report_nested_losses() {
    use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;

    let inner = Node { id: NodeId(840), ..three_steps(&wide(blue_square(820, 10.0)), &blue_square(830, 250.0)) };
    let n = three_steps(&inner, &blue_square(850, 450.0));
    let mut d = doc_with(n.clone());
    let placing = placing_no_symbols(WrittenLayers::default());
    let before = blend_steps_left_out();
    let groups_before = group_effects_left_out();
    let _restore = Restore(
        PLACING.with(|p| p.replace(Some(Rc::new(placing)))),
        PLACED_NODES.get(),
        DROPPED_NODES.get(),
        LEVEL.replace(MAX_DRAWN_DEPTH - 3),
        UNWRITTEN.get(),
        COUNTING.get(),
        CLIPPING_PATH.get(),
        DRAWN_HEIGHTS.take(),
    );
    let baked = bake_object(&mut d, &n).unwrap();
    let [first, _] = baked.children().unwrap().as_slice() else { panic!("two baked keys") };
    assert_eq!(first.children().unwrap().len(), 1);
    assert_eq!(blend_steps_left_out() - before, 1);
    assert_eq!(blends_left_out_since(before), Some(HashSet::from([n.id])));
    assert_eq!(group_effects_left_out(), groups_before);
}

/// Steps that fit the generation limit but cannot place their symbols leave the allowance to the keys.
#[test]
fn a_blend_with_refused_symbol_art_leaves_generation_room_for_its_keys() {
    let repeater = distorted_repeater(900);
    let key = instance(910, "Wide", Affine::translate((240.0, 0.0)));
    let mut d = doc_with(three_steps(&repeater, &key));
    d.symbols.push(symbol("Wide", wide(blue_square(701, 10.0))));
    let cost = repeater_cost(&d, &repeater);
    let _budget = RepeaterBudget::enter();
    let before = blend_steps_left_out();
    let room = REPEATER_LEFT.get().unwrap();
    let out = bake(&d, Some((true, 0, WrittenLayers::default()))).unwrap();
    assert_eq!(blend_steps_left_out() - before, 1);
    let [first, _] = out.node(NodeId(810)).unwrap().children().unwrap().as_slice() else { panic!("two baked keys") };
    assert!(matches!(first.kind, NodeKind::Group { .. }));
    assert_eq!(REPEATER_LEFT.get(), Some(room - cost));
}

/// Symbol art that is baked and refused takes generation room once the refund runs out.
#[test]
fn discarded_blend_steps_charge_refused_symbol_art() {
    let left = instance(900, "Wide", Affine::IDENTITY);
    let right = instance(910, "Wide", Affine::translate((240.0, 0.0)));
    let mut d = doc_with(three_steps(&left, &right));
    let mut squares = vec![Arc::new(wide(blue_square(701, 10.0)))];
    squares.extend((702..734).map(|id| Arc::new(blue_square(id, 10.0))));
    let art = Node::group(NodeId(700), squares);
    // The source fits, but the group around the baked instance puts it over the placement limit.
    let limit = art.count_with_masks() as u64;
    add_symbol(&mut d, "Wide", art);

    let room = vectorcraft_doc::live::MAX_GENERATED;
    let remaining = |refund| {
        with_repeater_allowance(room, || {
            DISCARDED_STEPS_LEFT.set(refund);
            let out = bake(&d, Some((true, limit, ALL))).unwrap();
            assert_eq!(out.node(NodeId(810)).unwrap().children().unwrap().len(), 2);
            assert!(is_instance(&out, 900) && is_instance(&out, 910));
            REPEATER_LEFT.get().unwrap()
        })
    };
    let refund = 16;
    let without_refund = remaining(0);
    let with_refund = remaining(refund);
    assert!(with_refund < room, "refused symbol art exceeds the refund");
    assert_eq!(with_refund, without_refund + refund);
}

/// Discarded nested symbol art consumes part of the refund outside an enclosing attempt and takes
/// placement room inside one.
#[test]
fn discarded_blend_steps_charge_nested_symbol_art() {
    use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;

    let left = wide(instance(900, "Square", Affine::IDENTITY));
    let right = wide(instance(910, "Square", Affine::translate((240.0, 0.0))));
    let blend = three_steps(&left, &right);
    let mut d = doc_with(blend.clone());
    add_symbol(&mut d, "Square", blue_square(701, 10.0));
    let discard_steps = |depth| {
        let mut d = d.clone();
        let before = nested_counts();
        let level = LEVEL.replace(MAX_DRAWN_DEPTH - 1);
        let instance_depth = INSTANCE_DEPTH.replace(depth);
        let attempt = bake_blend_steps(&mut d, &blend, Place::Outside, false);
        INSTANCE_DEPTH.set(instance_depth);
        LEVEL.set(level);
        assert!(attempt.is_err());
        assert_eq!(nested_counts(), before);
    };
    let room = vectorcraft_doc::live::MAX_GENERATED;
    let remaining_refund = |depth| {
        with_repeater_allowance(room, || {
            discard_steps(depth);
            DISCARDED_STEPS_LEFT.get()
        })
    };
    assert!(remaining_refund(1) < remaining_refund(0));

    let placement = |depth, mut left| {
        let _inside = InRepeater::enter(NodeId(0));
        let result = vectorcraft_doc::live::with_placement_work(&mut left, || {
            discard_steps(depth);
            ((), 0)
        });
        (result.is_some(), left)
    };
    let (fits, without_nested) = placement(0, room);
    assert!(fits);
    let (fits, with_nested) = placement(1, room);
    assert!(fits);
    assert!(with_nested < without_nested);
    assert!(!placement(1, room - without_nested).0);
}

/// A blend of two copies of an embedded image with the same color adjustment.
fn adjusted_image_blend() -> Document {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType, encode};

    let raw = Image::from_raw(1, 1, ChannelLayout::Rgba, SampleType::U8, vec![255, 0, 0, 255]).unwrap();
    let bytes = encode(&raw, Format::Png, &EncodeOptions::default()).unwrap();
    let photo = |id: u64, x: f64| {
        let image = vectorcraft_doc::ImageObject {
            key: "photo".into(),
            width: 1,
            height: 1,
            xf: Affine::translate((x, 0.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        with_effects(Node::new(NodeId(id), NodeKind::Image(Box::new(image))), &[("adjust.hueSaturation", json!({"hue": 120}))])
    };
    let mut d = doc_with(three_steps(&photo(820, 0.0), &photo(830, 100.0)));
    d.images.insert("photo".into(), vectorcraft_doc::ImageBlob::new("image/png", bytes));
    d
}

/// The steps between two copies of an image with the same color adjustment share one recolored
/// image, which the export makes once.
#[test]
fn the_steps_between_adjusted_images_recolor_the_image_once() {
    thread_local! {
        static MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    let d = adjusted_image_blend();
    let out = crate::with_recolored_images(|_, _| MADE.set(MADE.get() + 1), || bake(&d, None)).unwrap();
    assert_eq!(MADE.get(), 1);
    let keys: HashSet<String> = drawn_steps(&out)
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Image(im) => Some(im.key.to_string()),
            _ => None,
        })
        .collect();
    assert_eq!((drawn_steps(&out).len(), keys.len()), (5, 1));
    assert!(keys.iter().all(|k| k != "photo" && out.images.contains_key(k)), "{keys:?}");
}

/// Crop marks can exhaust the generation room before a later step recolors an image.
#[test]
fn blend_steps_stop_at_the_generation_limit() {
    thread_local! {
        static RECOLORED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    let d = adjusted_image_blend();
    let marked = with_effects(blue_square(820, 10.0), &[("cropMarks", json!({"style": "japanese"}))]);
    let blend = three_steps(&marked, d.node(NodeId(830)).unwrap());
    let attempt = |room| {
        let mut d = d.clone();
        RECOLORED.set(false);
        with_repeater_allowance(room, || {
            DISCARDED_STEPS_LEFT.set(0);
            let art = crate::with_recolored_images(|_, _| RECOLORED.set(true), || bake_blend_steps(&mut d, &blend, Place::Outside, false));
            (art, REPEATER_LEFT.get())
        })
    };
    // The five unbaked members and their group fit, and the first member's crop marks exceed the room.
    let (art, left) = attempt(16);
    assert!(art.is_err());
    assert!(!RECOLORED.get());
    assert_eq!(left, Some(0));

    let full = attempt(vectorcraft_doc::live::MAX_GENERATED).0.ok().flatten().unwrap();
    let (art, left) = attempt(full.count_with_masks());
    assert!(RECOLORED.get());
    let art = art.ok().flatten().unwrap();
    let [group] = art.children().unwrap().as_slice() else { panic!("one group of baked steps") };
    assert_eq!(group.children().unwrap().len(), 5);
    assert_eq!(left, Some(0));
}

/// Nested steps use the remaining room and leave the enclosing member to pay for the objects.
#[test]
fn nested_blend_steps_use_the_enclosing_steps_room() {
    let blend = three_steps(&wide(blue_square(820, 10.0)), &blue_square(830, 250.0));
    let mut d = doc_with(blend.clone());
    let _inside = InRepeater::enter(NodeId(0));
    let parent = NodeId(840);
    let unbounded = bake_blend_steps(&mut d, &blend, Place::Outside, false).ok().flatten().unwrap();
    let group = &unbounded.children().unwrap()[0];
    let room = group.children().unwrap().iter().map(|n| n.count_with_masks()).sum::<usize>();
    STEP_ROOM.set(Some((parent, room)));
    assert!(matches!(bake_blend_steps(&mut d, &blend, Place::Outside, false), Ok(Some(_))));
    assert_eq!(STEP_ROOM.get(), Some((parent, room)));

    STEP_ROOM.set(Some((parent, room - 1)));
    assert!(bake_blend_steps(&mut d, &blend, Place::Outside, false).is_err());
    assert_eq!(STEP_ROOM.get(), None);

    STEP_ROOM.set(Some((parent, room - 1)));
    let outer = Node::group(parent, vec![Arc::new(blend)]);
    assert!(bake_members(&mut d, &outer, false).is_none());
}

/// A refused blend attempt removes the recolored image it made for the steps.
#[test]
fn discarded_blend_steps_remove_their_recolored_image() {
    thread_local! {
        static RECOLORED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    let mut d = adjusted_image_blend();
    let n = d.node(NodeId(810)).unwrap().clone();
    // The group and its five images fit during expansion, but the blend wrapper adds one node.
    let attempt = with_repeater_allowance(6, || {
        crate::with_recolored_images(|_, _| RECOLORED.set(true), || bake_blend_steps(&mut d, &n, Place::Outside, false))
    });
    assert!(attempt.is_err());
    assert!(RECOLORED.get());
    assert_eq!(d.images.len(), 1);
    assert!(d.images.contains_key("photo"));
}

/// A discarded image releases its bytes even after it serves as a source for another recoloring.
#[test]
fn discarded_image_bytes_leave_the_recoloring_cache() {
    let mut d = adjusted_image_blend();
    let photo = d.node(NodeId(820)).unwrap().clone();
    crate::adjust::sharing_recolored_images(|| {
        let images = copies::ImageAdditions::start(&d);
        let copy = copies::adjusted(&mut d, &photo, None).unwrap();
        let NodeKind::Image(im) = &copy.kind else { panic!("recolored image") };
        let bytes = Arc::downgrade(&d.images[im.key.as_str()].bytes);
        let copy = with_effects(copy, &[("adjust.hueSaturation", json!({"hue": 120}))]);
        assert!(copies::adjusted(&mut d, &copy, None).is_some());
        images.discard(&mut d);
        assert!(bytes.upgrade().is_none());
    });
}

/// The steps of a blend can show a key that is hidden or at 0% opacity, so the distorted Repeater in
/// an object with an effect of its own that is such a key, or is in a group that is one, leaves no
/// room for the object after the blend. Where the steps do not show it, it takes nothing. That is so
/// when the export writes the steps, and when they do not fit and it bakes the keys of the blends of two
/// by themselves ([`crowded_blend`]).
#[test]
fn a_repeater_under_an_effect_that_a_blend_can_show_is_charged() {
    for crowded in [false, true] {
        assert_repeaters_a_blend_can_show_are_charged(crowded);
    }
}

fn assert_repeaters_a_blend_can_show_are_charged(crowded: bool) {
    let group = |n: Node| Node::group(NodeId(820), vec![Arc::new(n)]);
    let hidden = |n: Node| Node { visible: false, ..n };
    let clear = |n: Node| Node { opacity: 0.0, ..n };
    // A layer cannot be a key.
    for (what, wrap) in holders().into_iter().filter(|(what, _)| *what != "a layer") {
        let key = wrap(900);
        let cost = repeater_cost(&Document::new(400.0, 400.0), &wrap(910));
        assert!(cost > CROWD_ROOM, "{what}");
        let crowd = |key: Node| crowded_blend(key, cost);
        let (blend, room): (&dyn Fn(Node) -> Node, _) = if crowded { (&crowd, cost + CROWD_ROOM) } else { (&blend, cost) };
        let mut cases = vec![
            ("a hidden key", blend(hidden(key.clone())), true),
            ("a key at 0% opacity", blend(clear(key.clone())), true),
            ("in a hidden group that is a key", blend(hidden(group(key.clone()))), true),
            ("hidden in a group that is a key", blend(group(hidden(key.clone()))), true),
            ("in a hidden envelope that is a key", blend(hidden(envelope(key.clone(), false))), true),
            ("hidden in an envelope that is a key", blend(envelope(hidden(key.clone()), false)), false),
            ("a hidden key with crop marks", blend(hidden(with_effects(key.clone(), &[("cropMarks", json!({}))]))), true),
            ("the hidden one key of a blend", lone_blend(hidden(key.clone())), false),
            ("the one key of a blend, at 0% opacity", lone_blend(clear(key.clone())), false),
            ("the shown one key of a blend", lone_blend(key.clone()), true),
            ("in a hidden blend", hidden(blend(hidden(key.clone()))), false),
            ("in a blend at 0% opacity", clear(blend(clear(key.clone()))), false),
            ("shown in a blend at 0% opacity", clear(blend(key.clone())), false),
            ("in a blend in a hidden group", hidden(group(blend(hidden(key.clone())))), false),
            ("hidden outside a blend", hidden(key.clone()), false),
        ];
        // The effect of a group around the hidden object takes it in.
        if what == "a group" {
            let moved = |n: Node| with_effects(n, &[("distort.transform", json!({"moveV": 5}))]);
            let repeater = || hidden(distorted_repeater(901));
            cases.push(("hidden in the art of a key", blend(moved(group(repeater()))), true));
            cases.push(("a hidden key in the art of a group", moved(group(blend(repeater()))), true));
            // The steps do not show this one, but the effect of the shown group makes the export expand
            // the blend, and all that this generates is charged.
            let bent = envelope(moved(group(repeater())), false);
            cases.push(("hidden in the art of a group in an envelope that is a key", blend(bent), true));
        }
        for (place, n, charged) in cases {
            let mut d = doc_with(n);
            let layer = d.layers[0].id;
            d.insert(Some(layer), 1, wrap(910)).unwrap();
            // The copies in the first object get new ids, which must not include 910.
            d.fix_next_id();
            for placing in [None, Some((true, u64::MAX, WrittenLayers::default()))] {
                let out = with_repeater_allowance(room, || bake(&d, placing)).unwrap();
                let live = holds_live(out.node(NodeId(910)).unwrap());
                assert_eq!(live, charged, "{what} {place}, symbols placed: {}, crowded: {crowded}", placing.is_some());
            }
        }
    }
}

/// When the distorted Repeater in an object with an effect of its own that is a hidden key of a blend
/// does not fit, the key keeps its effect and stays hidden, and a writer finds the live Repeater in
/// the blend.
#[test]
fn a_hidden_key_whose_repeater_does_not_fit_keeps_it_live_under_its_effect() {
    for (what, wrap) in holders().into_iter().filter(|(what, _)| *what != "a layer") {
        let hidden = Node { visible: false, ..wrap(900) };
        let d = doc_with(blend(hidden.clone()));
        for placing in [None, Some((true, u64::MAX, WrittenLayers::default()))] {
            let out = with_repeater_allowance(0, || bake(&d, placing)).unwrap();
            let key = out.node(NodeId(900)).unwrap();
            assert!(holds_live(key) && !key.visible, "{what}: {key:?}");
            assert_eq!(key.appearance.effects, hidden.appearance.effects, "{what}");
            assert!(found(&out, out.node(NodeId(810)).unwrap()), "{what}: a writer finds the Repeater");
        }
    }
}

/// The copies of a Repeat are placed by its source without effects, as on the canvas and in Expand, and
/// not by what the effects make of it.
#[test]
fn effects_of_a_repeated_object_do_not_move_the_copies() {
    let square = |effect: Effect| {
        let mut n = Node::path(NodeId(801), shapes::rectangle(Rect::new(100.0, 100.0, 140.0, 140.0)), Appearance::default_art());
        n.appearance.effects.push(effect);
        Arc::new(n)
    };
    let boxes = |d: &Document| {
        let mut out = vec![];
        for l in &d.layers {
            crate::expand_live_deep(Some(d), l).walk(&mut |c| {
                if matches!(c.kind, NodeKind::Path { .. }) && c.appearance.has_drawn_fill() {
                    out.extend(c.geometric_bounds().map(|b| [b.x0, b.y0, b.x1, b.y1].map(|v| v.round() as i64)));
                }
            });
        }
        out
    };
    let grown = fx("path.offsetPath", json!({"offset": 10}));
    let moved = fx("distort.transform", json!({"moveH": 30, "moveV": 10}));
    let grid = |effect| vectorcraft_doc::RepeatSpec::grid(vec![square(effect)], 10.0, 10.0);
    let row = boxes(&bake_document(&doc_with(Node::new(NodeId(800), NodeKind::Repeat(grid(grown.clone()))))).unwrap());
    assert!([[90, 90, 150, 150], [140, 90, 200, 150]].iter().all(|b| row.contains(b)), "50 pt apart: {row:?}");
    for effect in [grown, moved] {
        let radial = vectorcraft_doc::RepeatSpec::radial(vec![square(effect.clone())], 5, Some(60.0));
        let mirror = vectorcraft_doc::RepeatSpec::mirror(vec![square(effect.clone())], 90.0, 10.0);
        let repeat = |spec| Node::new(NodeId(800), NodeKind::Repeat(spec));
        let mut key = Node::new(NodeId(802), NodeKind::Repeat(grid(effect.clone())));
        key.transform(Affine::translate((0.0, 200.0)), true);
        let spec = Box::new(vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(1), ..Default::default() });
        let blend = Node::new(NodeId(800), NodeKind::Blend { children: vec![square(effect.clone()), Arc::new(key)], spec });
        let envelope = Node { id: NodeId(800), ..envelope(Node { id: NodeId(803), ..repeat(grid(effect.clone())) }, false) };
        let cases = [
            ("grid", repeat(grid(effect.clone()))),
            ("radial", repeat(radial)),
            ("mirror", repeat(mirror)),
            ("blend", blend),
            ("envelope", envelope),
        ];
        for (what, n) in cases {
            let live = doc_with(n);
            let expanded = doc_with(crate::expanded_live_group(Some(&live), live.node(NodeId(800)).unwrap()));
            let baked = bake_document(&live).unwrap();
            // An envelope bends the effects into its art, which has nothing to bake then.
            let expanded = bake_document(&expanded).unwrap_or(expanded);
            assert_eq!(boxes(&baked), boxes(&expanded), "{what} {}", effect.id);
            // The canvas doesn't let the copies knock each other out in a knockout group.
            assert_eq!(baked.node(NodeId(800)).unwrap().knockout == Knockout::Off, what != "blend", "{what}");
        }
    }
}

/// The copies of an undistorted Repeater stay clipped to its boundary when the repeated object has an
/// effect.
#[test]
fn effects_of_a_repeated_object_keep_the_boundary_of_a_repeater() {
    let mut square = Node::path(NodeId(801), shapes::rectangle(Rect::new(100.0, 100.0, 140.0, 140.0)), Appearance::default_art());
    square.appearance.effects.push(fx("path.offsetPath", json!({"offset": 10})));
    let edge = Rect::new(90.0, 90.0, 250.0, 250.0);
    let boundary = Node::path(NodeId(802), shapes::rectangle(edge), Appearance::default_art());
    let mut spec = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(square)], Arc::new(boundary));
    let vectorcraft_doc::RepeatKind::Repeater(tiles) = &mut spec.kind else { panic!("a Repeater") };
    tiles.clipped = true;
    let live = doc_with(Node::new(NodeId(800), NodeKind::Repeat(spec)));
    let baked = bake_document(&live).unwrap();
    let mut clips = vec![];
    baked.node(NodeId(800)).unwrap().walk(&mut |n| {
        if n.clips() {
            clips.extend(n.children().unwrap()[0].geometric_bounds());
        }
    });
    assert_eq!(clips, [edge]);
}

/// A blend with a spot color in its keys stays live for separations unless all its paints use that one,
/// whichever members pair. A distorted Repeater in it still becomes its copies: writers leave the
/// distortion out of a live one.
#[test]
fn blends_of_several_spot_colors_are_kept_live() {
    let ink = Color::cmyk(0.0, 0.2, 0.8, 0.1);
    let mut d = Document::new(400.0, 400.0);
    for name in ["Ink A", "Ink B"] {
        d.swatches.push(vectorcraft_color::Swatch { name: name.into(), paint: Paint::solid(ink), global: true, spot: true });
    }
    let layer = d.layers[0].id;
    let square = |id, look| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), look);
    let paint = |name: &str| match name {
        "" => Appearance::default(),
        "black" => Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        "Ink A and no stroke" => {
            let mut look = Appearance::basic(Paint::Solid { color: ink, swatch: Some("Ink A".into()), tint: 1.0 }, Paint::None, 0.0);
            look.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::None, 3.0)));
            look
        }
        _ => Appearance::basic(Paint::Solid { color: ink, swatch: Some(name.into()), tint: 1.0 }, Paint::None, 0.0),
    };
    for (from, to, live) in [
        // The same links in the same order, but the second members pair Ink B with Ink A.
        (["Ink A", "Ink B", ""], ["", "Ink A", "Ink B"], true),
        (["Ink A", "black", ""], ["", "Ink A", "black"], true),
        (["Ink A", "Ink A", ""], ["", "Ink A", "Ink A"], false),
        // Each member pairs with one of the same ink.
        (["Ink A", "Ink B", ""], ["Ink A", "Ink B", ""], false),
        (["Ink A", "black", ""], ["Ink A", "black", ""], false),
        (["Ink A", "Ink B", ""], ["Ink B", "Ink A", ""], true),
        // A row without paint pairs with nothing.
        (["Ink A", "black", ""], ["Ink A and no stroke", "black", ""], false),
        (["black", "", ""], ["black", "", ""], false),
    ] {
        let key = |id: u64, names: [&str; 3]| {
            let mut members: Vec<_> = (id + 1..).zip(names).map(|(id, name)| Arc::new(square(id, paint(name)))).collect();
            let mut tile = square(id + 5, if live { paint("black") } else { paint(from[0]) });
            tile.appearance.effects.push(fx("path.offsetPath", json!({"offset": 2})));
            members.push(Arc::new(Node { id: NodeId(id + 4), ..grid(tile) }));
            Node::group(NodeId(id), members)
        };
        let mut n = blend(key(820, from));
        let NodeKind::Blend { children, .. } = &mut n.kind else { panic!("a blend") };
        *children = vec![Arc::new(key(820, from)), Arc::new(key(840, to))];
        let mut d = d.clone();
        d.insert(Some(layer), 0, n).unwrap();
        d.fix_next_id();
        let out = keeping_spot_blends(|| bake_document(&d)).unwrap();
        assert_eq!(matches!(out.node(NodeId(810)).unwrap().kind, NodeKind::Blend { .. }), live, "{from:?} to {to:?}");
        if !live {
            assert_eq!(out.layers, bake_document(&d).unwrap().layers, "{from:?} to {to:?}: the steps of composite output");
        }
        if live {
            d.node_mut(NodeId(820)).unwrap().children_mut().unwrap().push(Arc::new(distorted_repeater(860)));
            d.fix_next_id();
            let out = keeping_spot_blends(|| bake_document(&d)).unwrap();
            assert!(!found(&out, out.node(NodeId(810)).unwrap()), "a writer would leave the distortion out");
        }
    }
    // A path and a compound path pair by their outlines.
    let look = Appearance::basic(Paint::Solid { color: ink, swatch: Some("Ink A".into()), tint: 1.0 }, Paint::solid(Color::BLACK), 1.0);
    let mut first = square(820, look.clone());
    first.appearance.effects.push(fx("distort.roughen", json!({"size": 10})));
    let hole = Node::path(NodeId(842), shapes::rectangle(Rect::new(5.0, 105.0, 15.0, 115.0)), Appearance::default());
    let outer = Node::path(NodeId(841), shapes::rectangle(Rect::new(0.0, 100.0, 20.0, 120.0)), Appearance::default());
    let mut last = Node::new(NodeId(840), NodeKind::Compound { children: vec![Arc::new(outer), Arc::new(hole)], rule: FillRule::EvenOdd });
    last.appearance = look.clone().into();
    // So do a path and the path in a group of one, also in another group.
    let mut alone = square(851, look.clone());
    alone.transform(craft_geom::Affine::translate((0.0, 100.0)), false);
    let one_path = alone.clone();
    let hole_edge = Node::path(NodeId(881), shapes::rectangle(Rect::new(0.0, 100.0, 15.0, 115.0)), Appearance::default());
    let one = Node::group(NodeId(850), vec![Arc::new(alone)]);
    let two = Node::group(NodeId(860), vec![Arc::new(one.clone())]);
    let mut mixed = square(871, Appearance::basic(Paint::solid(Color::BLACK), look.stroke_paint(), 1.0));
    mixed.appearance.set_stroke(look.fill_paint());
    let mixed = Node::group(NodeId(870), vec![Arc::new(mixed)]);
    // The steps beside a clip group and beside type are copies, and the fills and strokes of type pair with their like.
    let mut clip =
        Node::group(NodeId(880), vec![Arc::new(Node { id: NodeId(881), ..hole_edge }), Arc::new(Node { id: NodeId(882), ..one_path.clone() })]);
    if let NodeKind::Group { clip, .. } = &mut clip.kind {
        *clip = true;
    }
    let text = |id: u64, y: f64, fill: Paint, stroke: Paint| {
        let style = vectorcraft_doc::CharStyle { fill, stroke, stroke_width: 1.0, ..Default::default() };
        Node::new(NodeId(id), NodeKind::Text(Box::new(vectorcraft_doc::TextObject::point(Point::new(0.0, y), "A", style))))
    };
    let mut first_text = text(890, 0.0, look.fill_paint(), look.stroke_paint());
    first_text.appearance.effects.push(fx("distort.roughen", json!({"size": 10})));
    let last_text = text(895, 100.0, look.fill_paint(), look.stroke_paint());
    let mixed_text = text(895, 100.0, look.stroke_paint(), look.fill_paint());
    // Two letters, each in a run of its own paint.
    let letters = |n: &Node, paints: [Paint; 2]| {
        let mut n = n.clone();
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        let run = t.runs[0].clone();
        t.runs = std::iter::zip(["A", "B"], paints)
            .map(|(text, fill)| {
                let style = vectorcraft_doc::CharStyle { fill, stroke: Paint::None, ..run.style.clone() };
                vectorcraft_doc::TextRun { text: text.into(), style, ..run.clone() }
            })
            .collect();
        n
    };
    let (ink_a, black) = (look.fill_paint(), look.stroke_paint());
    let first_letters = letters(&first_text, [ink_a.clone(), black.clone()]);
    let last_letters = letters(&last_text, [ink_a.clone(), black.clone()]);
    let mixed_letters = letters(&last_text, [black, ink_a]);
    for (what, first, last, live) in [
        ("type of two inks", &first_letters, &last_letters, false),
        ("type of two inks the other way round", &first_letters, &mixed_letters, true),
        ("a path and a compound path", &first, &last, false),
        ("a path and a group of one path", &first, &one, false),
        ("a path and a group in a group", &first, &two, false),
        ("a path and the inks the other way round", &first, &mixed, true),
        ("a path and a clip group", &first, &clip, false),
        ("type and type", &first_text, &last_text, false),
        ("type and the inks the other way round", &first_text, &mixed_text, true),
        ("type and a path", &first_text, &one_path, false),
    ] {
        for turned in [false, true] {
            let mut keys = vec![Arc::new(first.clone()), Arc::new(last.clone())];
            if turned {
                keys.reverse();
            }
            let mut n = blend(first.clone());
            *n.children_mut().unwrap() = keys;
            let mut d = d.clone();
            d.insert(Some(layer), 0, n).unwrap();
            d.fix_next_id();
            let out = keeping_spot_blends(|| bake_document(&d)).unwrap();
            assert_eq!(is_live(&out, 810), live, "{what}");
            if !live {
                assert_eq!(out.layers, bake_document(&d).unwrap().layers, "{what}: the steps of composite output");
            }
        }
    }
}

/// The objects in the keys of a blend that its steps copy whole: those that pair with nothing at their place.
#[test]
fn a_blend_copies_objects_of_different_kinds_whole() {
    use vectorcraft_doc::{CharStyle, TextObject};
    let square = |id: u64| blue_square(id, 0.0);
    let group = |id: u64, clip: bool| {
        let mut n = Node::group(NodeId(id), vec![Arc::new(square(id + 1)), Arc::new(square(id + 2))]);
        if let NodeKind::Group { clip: clips, .. } = &mut n.kind {
            *clips = clip;
        }
        n
    };
    let symbol = |id: u64, name: &str| instance(id, name, craft_geom::Affine::IDENTITY);
    let text = |id: u64| Node::new(NodeId(id), NodeKind::Text(Box::new(TextObject::point(Point::new(0.0, 0.0), "A", CharStyle::default()))));
    for (what, a, b, want) in [
        ("an instance and a group", symbol(10, "S"), group(20, false), vec![10]),
        ("instances of one symbol", symbol(10, "S"), symbol(20, "S"), vec![]),
        // These pair by their placement on the canvas, but their art has nothing to pair.
        ("instances of two symbols", symbol(10, "S"), symbol(20, "T"), vec![10, 20]),
        ("an instance and a path", symbol(10, "S"), square(20), vec![10]),
        ("type and a group", text(10), group(20, false), vec![10]),
        ("type and type", text(10), text(20), vec![]),
        ("a clip group and a group", group(10, true), group(20, false), vec![10]),
        ("a group and a path", group(10, false), square(20), vec![]),
        ("two repeats", Node { id: NodeId(10), ..grid(square(11)) }, Node { id: NodeId(20), ..grid(square(21)) }, vec![10, 20]),
    ] {
        let of = |a: &Node, b: &Node| {
            let mut n = blend(a.clone());
            *n.children_mut().unwrap() = vec![Arc::new(a.clone()), Arc::new(b.clone())];
            let mut ids: Vec<u64> = copied_whole(&n).into_iter().map(|id| id.0).collect();
            ids.sort_unstable();
            ids
        };
        assert_eq!(of(&a, &b), want, "{what}");
        if what == "a clip group and a group" {
            // The clip group pairs with one like it on its other side.
            let mut n = blend(b.clone());
            *n.children_mut().unwrap() = vec![Arc::new(b.clone()), Arc::new(a.clone()), Arc::new(group(50, true))];
            assert!(copied_whole(&n).is_empty());
        }
        let in_group = |n: &Node, id: u64| Node::group(NodeId(id), vec![Arc::new(n.clone())]);
        // A path pairs with a group, or with the only member of one.
        assert_eq!(of(&in_group(&a, 30), &in_group(&b, 40)), want, "{what}, in groups");
    }
    // A middle key that pairs with one neighbor is not copied whole for the other.
    for (what, keys) in [
        ("type, type and a group", [text(10), text(20), group(30, false)]),
        ("two instances of a symbol and a group", [symbol(10, "S"), symbol(20, "S"), group(30, false)]),
    ] {
        let mut n = blend(keys[0].clone());
        *n.children_mut().unwrap() = keys.map(Arc::new).to_vec();
        assert!(copied_whole(&n).is_empty(), "{what}");
    }
}

/// Random moves the key of a kept blend by the same amount in every copy of a Repeat, as in composite output.
#[test]
fn random_moves_a_key_of_a_kept_spot_blend_alike_in_the_copies_of_a_repeat() {
    let square = |id: u64, swatch: Option<String>| {
        let paint = Paint::Solid { color: Color::BLACK, swatch, tint: 1.0 };
        Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(paint, Paint::None, 0.0))
    };
    let mut first = square(820, Some("Ink A".into()));
    first.appearance.effects.push(fx("distort.transform", json!({"moveH": 20, "random": true})));
    let mut last = square(840, None);
    last.transform(craft_geom::Affine::translate((0.0, 100.0)), false);
    let mut n = blend(first.clone());
    *n.children_mut().unwrap() = vec![Arc::new(first), Arc::new(last)];
    let mut d = doc_with(grid(n));
    d.swatches.push(vectorcraft_color::Swatch { name: "Ink A".into(), paint: Paint::solid(Color::BLACK), global: true, spot: true });
    let composite = drawn_boxes(&d, 800, false);
    let out = keeping_spot_blends(|| bake(&d, Some((true, u64::MAX, ALL)))).unwrap();
    let mut moves = vec![];
    out.node(NodeId(800)).unwrap().walk(&mut |n| {
        if matches!(n.kind, NodeKind::Blend { .. }) {
            let [from, to] = [0, 1].map(|i| n.children().unwrap()[i].geometric_bounds().unwrap());
            assert!(composite.contains(&[from.x0, from.y0, from.x1, from.y1].map(|v| v.round() as i64)), "{from:?}: {composite:?}");
            moves.push(((from.x0 - to.x0) * 1000.0).round());
        }
    });
    assert_eq!(moves, [moves[0]; 9]);
    assert!(moves[0].abs() > 100.0, "{moves:?}");
}

/// The boxes of the filled paths and the images that object `id` of `d` draws once it is baked, with the steps of the
/// blends in it, for separations (`keep`) or composite output.
fn drawn_boxes(d: &Document, id: u64, keep: bool) -> Vec<[i64; 4]> {
    let bake = || bake(d, Some((true, u64::MAX, ALL))).unwrap();
    let out = if keep { keeping_spot_blends(bake) } else { bake() };
    // The steps of a blend with a path and a group have the fill of the path on the group, which the writers bake
    // into its members.
    let mut steps = out.clone();
    *steps.node_mut(NodeId(id)).unwrap() = Node { id: NodeId(id), ..crate::expand_live_deep(Some(&out), out.node(NodeId(id)).unwrap()) };
    steps.fix_next_id();
    let steps = bake_document(&steps).unwrap_or(steps);
    let n = steps.node(NodeId(id)).unwrap();
    let mut boxes = vec![];
    n.walk(&mut |n| {
        let filled = matches!(n.kind, NodeKind::Path { .. }) && n.appearance.has_drawn_fill();
        if filled || matches!(n.kind, NodeKind::Image(_)) {
            boxes.extend(n.geometric_bounds().map(|b| [b.x0, b.y0, b.x1, b.y1].map(|v| v.round() as i64)));
        }
    });
    boxes.sort_unstable();
    boxes
}

/// A distorted image beside a path keeps its corners in the steps, and a clip group between a path and another
/// clip group is copied beside the one and pairs its members with those of the other, as in composite output.
#[test]
fn the_steps_of_a_kept_spot_blend_keep_images_and_clip_groups() {
    let black = Color::cmyk(0.0, 0.0, 0.0, 1.0);
    let spot = Paint::Solid { color: black, swatch: Some("Ink A".into()), tint: 1.0 };
    let path = |id: u64, r: Rect, look: Appearance| Node::path(NodeId(id), shapes::rectangle(r), look);
    let first = path(820, Rect::new(0.0, 0.0, 40.0, 40.0), Appearance::basic(spot, Paint::solid(black), 1.0));
    let picture = vectorcraft_doc::ImageObject {
        key: "picture".into(),
        width: 2,
        height: 2,
        xf: craft_geom::Affine::IDENTITY,
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut distorted = Node::new(NodeId(830), NodeKind::Image(Box::new(picture)));
    let corners = [(0.0, 200.0), (40.0, 210.0), (30.0, 240.0), (5.0, 235.0)].map(Point::from);
    distorted.set_image_corners(corners).unwrap();
    assert!(distorted.is_distorted_image());
    distorted.appearance.effects.push(fx("adjust.brightnessContrast", json!({"brightness": 20})));
    let clip = |id: u64, y: f64, x: f64| {
        let mut held = path(id + 2, Rect::new(x, y + 5.0, x + 10.0, y + 15.0), Appearance::basic(Paint::solid(black), Paint::None, 0.0));
        held.appearance.effects.push(fx("path.offsetPath", json!({"offset": 2})));
        let edge = path(id + 1, Rect::new(0.0, y, 40.0, y + 40.0), Appearance::default());
        let mut n = Node::group(NodeId(id), vec![Arc::new(edge), Arc::new(held)]);
        if let NodeKind::Group { clip, .. } = &mut n.kind {
            *clip = true;
        }
        n
    };
    for (what, others) in [("an image", vec![distorted]), ("clip groups", vec![clip(840, 200.0, 5.0), clip(850, 400.0, 13.0)])] {
        let mut n = blend(first.clone());
        let NodeKind::Blend { children, spec } = &mut n.kind else { panic!("a blend") };
        *children = std::iter::once(first.clone()).chain(others).map(Arc::new).collect();
        spec.spacing = vectorcraft_doc::BlendSpacing::Steps(3);
        let mut d = doc_with(n);
        d.swatches.push(vectorcraft_color::Swatch { name: "Ink A".into(), paint: Paint::solid(black), global: true, spot: true });
        let mut png = std::io::Cursor::new(vec![]);
        image::RgbaImage::from_pixel(2, 2, image::Rgba([90, 90, 90, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
        d.images.insert("picture".into(), vectorcraft_doc::ImageBlob::new("image/png", png.into_inner()));
        d.fix_next_id();
        let kept = drawn_boxes(&d, 810, true);
        assert!(kept.len() >= 5, "{what}: {kept:?}");
        assert_eq!(kept, drawn_boxes(&d, 810, false), "{what}");
        let out = keeping_spot_blends(|| bake_document(&d)).unwrap();
        assert!(is_live(&out, 810), "{what}");
        let second = &out.node(NodeId(810)).unwrap().children().unwrap()[1];
        let same_kind = std::mem::discriminant(&second.kind) == std::mem::discriminant(&d.node(second.id).unwrap().kind);
        assert!(!needs_bake(second) && same_kind, "{what}");
        assert_eq!(second.image_corners().is_some_and(|c| c == corners), what == "an image");
    }
}

/// The steps between an instance of a symbol and a group copy the nearer key on the plates as on the canvas, and
/// those between two instances of the symbol go by their placement.
#[test]
fn the_steps_of_a_kept_spot_blend_do_not_take_an_instance_apart() {
    let black = Color::cmyk(0.0, 0.0, 0.0, 1.0);
    let square = |id: u64, r: Rect, swatch: Option<&str>| {
        let paint = Paint::Solid { color: black, swatch: swatch.map(Into::into), tint: 1.0 };
        Node::path(NodeId(id), shapes::rectangle(r), Appearance::basic(paint, Paint::None, 0.0))
    };
    let mut d = Document::new(400.0, 400.0);
    d.swatches.push(vectorcraft_color::Swatch { name: "Ink A".into(), paint: Paint::solid(black), global: true, spot: true });
    // The art lies in the 20 pt square that an instance is measured as, and the effect stays in it.
    let mut small = square(901, Rect::new(-5.0, -3.0, 5.0, 3.0), Some("Ink A"));
    small.appearance.effects.push(fx("path.offsetPath", json!({"offset": 2})));
    let whole = square(902, Rect::new(-10.0, -6.0, 10.0, 6.0), None);
    add_symbol(&mut d, "S", Node::group(NodeId(900), vec![Arc::new(small), Arc::new(whole)]));
    let at = |id: u64, y: f64| instance(id, "S", craft_geom::Affine::translate((0.0, y)));
    let plain = Node::group(
        NodeId(840),
        vec![
            // The inks pair with the other one.
            Arc::new(square(841, Rect::new(-10.0, 190.0, 10.0, 200.0), None)),
            Arc::new(square(842, Rect::new(-10.0, 204.0, 4.0, 210.0), Some("Ink A"))),
        ],
    );
    // The inks of two instances of the symbol pair as they are, so the blend becomes its steps.
    let held = |id: u64, n: &Node| Node::group(NodeId(id), vec![Arc::new(n.clone())]);
    for (what, first, last, live) in [
        ("groups that hold them", held(850, &at(820, 0.0)), held(860, &plain), true),
        ("a group", at(820, 0.0), plain, true),
        ("another instance", at(820, 0.0), at(840, 200.0), false),
    ] {
        let mut d = d.clone();
        let mut n = blend(at(820, 0.0));
        let NodeKind::Blend { children, spec } = &mut n.kind else { panic!("a blend") };
        *children = vec![Arc::new(first), Arc::new(last)];
        spec.spacing = vectorcraft_doc::BlendSpacing::Steps(3);
        let mut copies = d.clone();
        d.insert(Some(d.layers[0].id), 0, n.clone()).unwrap();
        d.fix_next_id();
        let kept = drawn_boxes(&d, 810, true);
        assert_eq!(kept.len(), 10, "{what}");
        assert_eq!(kept, drawn_boxes(&d, 810, false), "{what}");
        let out = keeping_spot_blends(|| bake(&d, Some((true, u64::MAX, ALL)))).unwrap();
        assert_eq!(is_live(&out, 810), live, "{what}");
        // The copies of a Repeat have no ids.
        copies.insert(Some(copies.layers[0].id), 0, grid(n)).unwrap();
        copies.fix_next_id();
        let kept = drawn_boxes(&copies, 800, true);
        assert_eq!(kept.len(), 90, "{what} in a grid");
        assert_eq!(kept, drawn_boxes(&copies, 800, false), "{what} in a grid");
    }
}

/// The steps of a blend that stays live in the copies of a Repeat count in each of them. When they do not fit,
/// the Repeat stays as it is, and the export warns.
#[test]
fn a_repeat_around_a_kept_spot_blend_counts_the_steps_of_all_its_copies() {
    let mut key = widened_square(821);
    key.appearance.set_fill(Paint::Solid { color: Color::BLACK, swatch: Some("Ink A".into()), tint: 1.0 });
    key.appearance.effects.push(fx("distort.transform", json!({"moveH": 60, "copies": 1})));
    let picture = vectorcraft_doc::ImageObject {
        key: "picture".into(),
        width: 2,
        height: 2,
        xf: craft_geom::Affine::IDENTITY,
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut recolored = Node::new(NodeId(822), NodeKind::Image(Box::new(picture)));
    recolored.appearance.effects.push(fx("adjust.brightnessContrast", json!({"brightness": 20})));
    let mut n = blend(Node::group(NodeId(820), vec![Arc::new(key), Arc::new(recolored)]));
    let NodeKind::Blend { spec, .. } = &mut n.kind else { panic!("a blend") };
    spec.spacing = vectorcraft_doc::BlendSpacing::Steps(50);
    let mut d = doc_with(grid(n));
    let mut png = std::io::Cursor::new(vec![]);
    image::RgbaImage::from_pixel(2, 2, image::Rgba([90, 90, 90, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    d.images.insert("picture".into(), vectorcraft_doc::ImageBlob::new("image/png", png.into_inner()));
    d.swatches.push(vectorcraft_color::Swatch { name: "Ink A".into(), paint: Paint::solid(Color::BLACK), global: true, spot: true });
    let baked = |limit: usize| {
        let (before, lost) = (made::LIMIT.replace(limit), art_left_out());
        let out = keeping_spot_blends(|| bake_document(&d)).unwrap_or_else(|| d.clone());
        made::LIMIT.set(before);
        // The recolored images in the document are those that its art shows.
        assert_eq!(out.images.len(), if vectorcraft_doc::live::is_live(out.node(NodeId(800)).unwrap()) { 1 } else { 2 });
        (out.node(NodeId(800)).unwrap().clone(), art_left_out() - lost)
    };
    let (whole, lost) = baked(usize::MAX);
    assert!(!vectorcraft_doc::live::is_live(&whole) && lost == 0);
    let one = drawn_objects(&d, &whole.children().unwrap()[0]);
    let all = drawn_objects(&d, &whole);
    assert!(one > 50 && all > 8 * one, "{one} in a copy, {all} in all");
    assert_eq!(baked(all), (whole, 0), "all of them fit");
    assert_eq!(baked(all - 1), (d.node(NodeId(800)).unwrap().clone(), 1), "one copy fits, and all of them do not");
}

/// Keys whose members pair in another order than they are listed, or type of several inks, are not told to
/// pair the same inks.
#[test]
fn keys_that_pair_out_of_order_are_not_in_the_same_places() {
    use vectorcraft_doc::{CharStyle, TextObject, TextRun};
    let spots = ["Ink A".to_string(), "Ink B".to_string()];
    let paint = |name: &str| Paint::Solid { color: Color::BLACK, swatch: Some(name.into()), tint: 1.0 };
    let square = |name: &str| {
        let mut n = blue_square(1, 0.0);
        n.appearance.set_fill(paint(name));
        n
    };
    let clip = |at: usize| {
        let mut members = ["Ink A", "Ink B", "Ink B"].map(square);
        members[at].set_clipping_path(true);
        let mut n = Node::group(NodeId(5), members.map(Arc::new).to_vec());
        if let NodeKind::Group { clip, .. } = &mut n.kind {
            *clip = true;
        }
        n
    };
    assert!(same_places(&clip(0), &clip(0), &spots));
    assert!(!same_places(&clip(0), &clip(1), &spots), "the clipping paths pair with each other");
    let text = |runs: &[(&str, &str)]| {
        let mut t = TextObject::point(Point::new(0.0, 0.0), "", CharStyle::default());
        t.runs = runs
            .iter()
            .map(|(text, ink)| TextRun { text: (*text).into(), style: CharStyle { fill: paint(ink), ..Default::default() }, ..t.runs[0].clone() })
            .collect();
        Node::new(NodeId(6), NodeKind::Text(Box::new(t)))
    };
    assert!(same_places(&text(&[("one", "Ink A")]), &text(&[("other", "Ink A")]), &spots));
    let (short, long) = (text(&[("a", "Ink A"), ("bbbbbbbb", "Ink B")]), text(&[("aaaaaaaa", "Ink A"), ("b", "Ink B")]));
    assert!(!same_places(&short, &long, &spots), "the runs pair by their place in the type");
}

/// The steps of a nested blend that becomes its art in a key of a kept blend knock each other out when the
/// kept blend, the key or a group around them is a Knockout Group.
#[test]
fn a_nested_blend_in_a_kept_spot_blend_keeps_the_knockout_around_it() {
    let black = Color::cmyk(0.0, 0.0, 0.0, 1.0);
    let square = |id: u64, swatch: Option<String>| {
        let mut n = widened_square(id);
        n.appearance.set_fill(Paint::Solid { color: black, swatch, tint: 1.0 });
        n
    };
    for (knockout, want) in [(None, Knockout::Neutral), (Some(800), Knockout::On), (Some(810), Knockout::On), (Some(820), Knockout::On)] {
        let nested = Node { id: NodeId(830), ..blend(square(831, None)) };
        let key = Node::group(NodeId(820), vec![Arc::new(square(821, Some("Ink A".into()))), Arc::new(nested)]);
        let mut n = blend(key.clone());
        *n.children_mut().unwrap() = vec![Arc::new(key), Arc::new(square(840, None))];
        let mut d = Document::new(400.0, 400.0);
        d.swatches.push(vectorcraft_color::Swatch { name: "Ink A".into(), paint: Paint::solid(black), global: true, spot: true });
        d.insert(Some(d.layers[0].id), 0, Node::group(NodeId(800), vec![Arc::new(n)])).unwrap();
        if let Some(id) = knockout {
            d.node_mut(NodeId(id)).unwrap().knockout = Knockout::On;
        }
        d.fix_next_id();
        let out = keeping_spot_blends(|| bake_document(&d)).unwrap();
        assert!(is_live(&out, 810), "{knockout:?}");
        let NodeKind::Repeat(once) = &out.node(NodeId(830)).unwrap().kind else { panic!("{knockout:?}") };
        assert_eq!(once.source[0].knockout, want, "{knockout:?}");
        // The same in each copy of a Repeat around the group.
        let group = d.node(NodeId(800)).unwrap().clone();
        d.remove(NodeId(800)).unwrap();
        d.insert(Some(d.layers[0].id), 0, Node { id: NodeId(850), ..grid(group) }).unwrap();
        d.fix_next_id();
        let out = keeping_spot_blends(|| bake_document(&d)).unwrap();
        let mut found = vec![];
        out.node(NodeId(850)).unwrap().walk(&mut |n| {
            if let NodeKind::Repeat(once) = &n.kind {
                found.push(once.source[0].knockout);
            }
        });
        assert_eq!(found, [want; 9], "{knockout:?} in a grid");
    }
}

/// In the keys of a kept blend, and in their opacity masks, the copies of a Repeat are where the canvas
/// draws them, also in the step between two such keys, and the Repeat in a key stays a live object, which the blend does not pair.
#[test]
fn the_repeats_in_a_kept_spot_blend_keep_the_places_of_their_copies() {
    use vectorcraft_doc::{OpacityMask, RepeatSpec};
    let black = Color::cmyk(0.0, 0.0, 0.0, 1.0);
    let square = |id: u64, swatch: Option<String>, effect: Option<Effect>| {
        let paint = Paint::Solid { color: black, swatch, tint: 1.0 };
        let mut n = Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(paint, Paint::None, 0.0));
        n.appearance.effects.extend(effect);
        n
    };
    let centers = |d: &Document, n: &Node| {
        let mut out = vec![];
        crate::expand_live_deep(Some(d), n).walk(&mut |c| {
            if matches!(c.kind, NodeKind::Path { .. }) && c.appearance.has_drawn_fill() {
                out.extend(c.geometric_bounds().map(|b| (b.center().x.round() as i64, b.center().y.round() as i64)));
            }
        });
        out
    };
    let offset = || fx("path.offsetPath", json!({"offset": 2}));
    for (effect, moved) in [(offset(), false), (fx("distort.transform", json!({"moveH": 7, "scaleV": 150})), true)] {
        type Spec = fn(Vec<Arc<Node>>) -> RepeatSpec;
        let kinds: [(&str, Spec); 3] = [
            ("grid", |source| RepeatSpec::grid(source, 5.0, 5.0)),
            ("radial", |source| RepeatSpec::radial(source, 5, Some(60.0))),
            ("mirror", |source| RepeatSpec::mirror(source, 90.0, 10.0)),
        ];
        for (what, spec) in kinds {
            let repeat_at = |id: u64| Node::new(NodeId(id), NodeKind::Repeat(spec(vec![Arc::new(square(id + 1, None, Some(effect.clone())))])));
            let repeat = || repeat_at(831);
            let alone = doc_with(repeat());
            let canvas = centers(&alone, &bake_document(&alone).unwrap().layers[0]);
            if what == "grid" && !moved {
                assert_eq!(canvas.iter().map(|(x, _)| *x).collect::<Vec<_>>(), [10, 35, 60].repeat(3));
            }
            let mut d = Document::new(400.0, 400.0);
            d.swatches.push(vectorcraft_color::Swatch { name: "Ink A".into(), paint: Paint::solid(black), global: true, spot: true });
            let mut masked = square(835, Some("Ink A".into()), None);
            masked.extras_mut().mask = Some(Box::new(OpacityMask::new(Node { id: NodeId(836), ..repeat() }, true)));
            let first = Node::group(NodeId(830), vec![Arc::new(masked), Arc::new(repeat())]);
            let mut n = blend(first.clone());
            let mut last = Node::group(NodeId(840), vec![Arc::new(square(845, None, None)), Arc::new(repeat_at(841))]);
            last.transform(craft_geom::Affine::translate((0.0, 200.0)), false);
            *n.children_mut().unwrap() = vec![Arc::new(first), Arc::new(last)];
            d.insert(Some(d.layers[0].id), 0, n).unwrap();
            d.fix_next_id();
            let all = WrittenLayers { masks: true, ..ALL };
            let out = keeping_spot_blends(|| bake(&d, Some((true, u64::MAX, all)))).unwrap();
            let whole = |keep: bool| {
                let bake = || bake_document(&d).unwrap();
                let out = if keep { keeping_spot_blends(bake) } else { bake() };
                assert_eq!(is_live(&out, 810), keep, "{what}");
                let mut centers = centers(&out, out.node(NodeId(810)).unwrap());
                centers.sort_unstable();
                centers
            };
            assert_eq!(whole(true), whole(false), "{what} with the step, moved {moved}");
            let key = out.node(NodeId(810)).unwrap().children().unwrap()[0].clone();
            let [masked, repeat] = key.children().unwrap().as_slice() else { panic!("two members") };
            assert!(vectorcraft_doc::live::is_live(repeat), "{what}");
            let NodeKind::Repeat(once) = &repeat.kind else { panic!("{what}") };
            assert_eq!((once.instances(None), repeat.id), (1, NodeId(831)), "{what}");
            assert_eq!(centers(&out, repeat), canvas, "{what}, moved {moved}");
            assert_eq!(centers(&out, &masked.extras().mask.as_ref().unwrap().art), canvas, "{what} in a mask, moved {moved}");
        }
    }
}

/// The copies of the Repeats in the keys of a kept blend count with those that effects make of them, in each
/// step.
#[test]
fn the_repeats_in_a_kept_spot_blend_count_with_their_copies() {
    let black = Color::cmyk(0.0, 0.0, 0.0, 1.0);
    let mut d = Document::new(400.0, 400.0);
    d.swatches.push(vectorcraft_color::Swatch { name: "Ink A".into(), paint: Paint::solid(black), global: true, spot: true });
    let key = |id: u64, swatch: Option<String>| {
        let mut square = widened_square(id + 1);
        square.appearance.set_fill(Paint::Solid { color: black, swatch, tint: 1.0 });
        Node::group(NodeId(id), vec![Arc::new(square), Arc::new(Node { id: NodeId(id + 2), ..grid(copied_square(id + 3, 10)) })])
    };
    let mut n = blend(key(820, Some("Ink A".into())));
    *n.children_mut().unwrap() = vec![Arc::new(key(820, Some("Ink A".into()))), Arc::new(key(840, None))];
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    d.fix_next_id();
    let baked = |limit: usize| {
        let (before, lost) = (made::LIMIT.replace(limit), art_left_out());
        let out = keeping_spot_blends(|| bake_document(&d)).unwrap_or_else(|| d.clone());
        made::LIMIT.set(before);
        (out.node(NodeId(810)).unwrap().clone(), art_left_out() - lost)
    };
    let (whole, lost) = baked(usize::MAX);
    let repeats = |n: &Node| n.children().unwrap().iter().filter(|k| matches!(k.children().unwrap()[1].kind, NodeKind::Repeat(_))).count();
    assert_eq!((repeats(&whole), lost), (2, 0));
    let drawn = drawn_objects(&d, &whole);
    assert!(drawn > 2 * 9 * 10, "the copies in each cell of both keys: {drawn}");
    assert_eq!(baked(drawn).1, 0, "all of it fits");
    let (short, lost) = baked(drawn - 1);
    assert_eq!((&short, lost), (d.node(NodeId(810)).unwrap(), 1), "one object does not fit");
}

/// A Repeat whose copies fit in the allowance but not with what their effects add stays live, and its
/// source is baked.
#[test]
fn a_repeat_past_the_allowance_with_its_effects_stays_live() {
    let mut square = Node::path(NodeId(801), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), Appearance::default_art());
    square.appearance.effects.push(fx("distort.transform", json!({"moveH": 5, "copies": 50})));
    let d = doc_with(grid(square));
    for (limit, live) in [(100, true), (10_000, false)] {
        let out = with_repeater_allowance(limit, || bake_document(&d)).unwrap();
        let n = out.node(NodeId(800)).unwrap();
        assert_eq!(matches!(n.kind, NodeKind::Repeat(_)), live, "{limit}");
        assert!(!needs_bake(n), "{limit}");
    }
}

/// `n` in an envelope, with or without Distort Pattern Fills.
fn envelope(n: Node, distort_pattern_fills: bool) -> Node {
    Node::new(
        NodeId(870),
        NodeKind::Envelope {
            content: vec![Arc::new(n)],
            kind: Box::new(vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
            frame: Box::new(Affine::IDENTITY),
            options: vectorcraft_doc::live::EnvelopeOptions { distort_appearance: true, distort_pattern_fills, ..Default::default() },
            fidelity: 50.0,
            editing: false,
        },
    )
}

/// `n` in a Grid Repeat.
fn grid(n: Node) -> Node {
    Node::new(NodeId(800), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(n)], 0.0, 0.0)))
}

fn symbol(name: &str, art: Node) -> vectorcraft_doc::Symbol {
    vectorcraft_doc::Symbol { name: name.into(), dynamic: false, art: Arc::new(art) }
}

/// An instance of the symbol named `name`.
fn shows(name: &str) -> Node {
    Node::new(NodeId(850), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY })
}

/// A document with the symbol `Copies`, a distorted Repeater, and `Outer`, which shows `Copies`.
fn doc_with_copies() -> Document {
    let mut d = Document::new(0.0, 0.0);
    d.symbols.push(symbol("Copies", distorted_repeater(900)));
    d.symbols.push(symbol("Outer", shows("Copies")));
    d
}

/// Whether a writer that writes all but hidden objects finds a distorted Repeater in `n`.
fn found(d: &Document, n: &Node) -> bool {
    holds_distorted_repeater(d, n, WrittenArt::default())
}

/// An instance with an effect that reaches the distorted Repeater in its symbol's art takes from the
/// objects of the export: with room for one, the second instance is written as its symbol's art
/// around the live Repeater, which a writer then finds, in every kind of bake.
#[test]
fn the_repeater_in_the_art_of_an_instance_shares_the_allowance() {
    let (_, group) = holders()[0];
    let mut d = doc_with(offset_instance(900, "Copies"));
    d.symbols.push(symbol("Copies", group(700)));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 1, offset_instance(910, "Copies")).unwrap();
    // The copies in the first instance get new ids, which must not include 910.
    d.fix_next_id();
    let cost = repeater_cost(&d, &offset_instance(900, "Copies"));
    assert!(cost > 0);
    for placing in [None, Some((true, u64::MAX, WrittenLayers::default()))] {
        let out = with_repeater_allowance(cost, || bake(&d, placing)).unwrap();
        let [first, second] = [900, 910].map(|id| out.node(NodeId(id)).unwrap());
        assert!(baked(Some(first)) && !holds_live(first) && first.appearance.effects.is_empty(), "{first:?}");
        assert!(baked(Some(second)) && holds_live(second), "{second:?}");
        assert_eq!(second.appearance.effects, offset_instance(910, "Copies").appearance.effects);
        assert!(found(&out, second), "a writer finds the Repeater");
        let out = with_repeater_allowance(2 * cost, || bake(&d, placing)).unwrap();
        assert!(!holds_live(out.node(NodeId(910)).unwrap()), "both fit");
    }
}

/// An instance at 0% opacity takes nothing from the objects of the export, and neither does a hidden
/// one that the export leaves out. A hidden one that it writes leaves no room for the shown one
/// after it.
#[test]
fn the_repeater_in_an_instance_that_draws_nothing_costs_nothing() {
    let (_, group) = holders()[0];
    let shown = offset_instance(910, "Copies");
    let mut d = doc_with(Node { visible: false, ..offset_instance(900, "Copies") });
    d.symbols.push(symbol("Copies", group(700)));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 1, shown.clone()).unwrap();
    // The copies in the first instance get new ids, which must not include 910.
    d.fix_next_id();
    let cost = repeater_cost(&d, &shown);
    assert!(cost > 0);
    assert_eq!(repeater_cost(&d, &Node { opacity: 0.0, ..shown }), 0, "at 0% opacity");
    let placing = |hidden_objects| Some((true, u64::MAX, WrittenLayers { hidden_objects, ..WrittenLayers::default() }));
    for (what, placing, live) in [
        ("instances left in place", None, false),
        ("hidden objects left out", placing(false), false),
        ("hidden objects written", placing(true), true),
    ] {
        let out = with_repeater_allowance(cost, || bake(&d, placing)).unwrap();
        assert_eq!(holds_live(out.node(NodeId(910)).unwrap()), live, "{what}");
    }
}

/// The steps of a blend can show a key that is hidden or at 0% opacity, so an instance that is such a
/// key, or is in a group that is one, leaves no room for the instance after the blend. In a blend that
/// draws nothing, or in the opacity mask of a key, it takes nothing. That is so when the export writes the
/// steps, and when they do not fit and it bakes the keys of the blends of two by themselves
/// ([`crowded_blend`]).
#[test]
fn the_repeater_in_an_instance_that_a_blend_can_show_is_charged() {
    for crowded in [false, true] {
        assert_instances_a_blend_can_show_are_charged(crowded);
    }
}

fn assert_instances_a_blend_can_show_are_charged(crowded: bool) {
    let (_, holder) = holders()[0];
    let hidden = Node { visible: false, ..offset_instance(900, "Copies") };
    let clear = Node { opacity: 0.0, ..offset_instance(900, "Copies") };
    let group = |n: &Node| Node::group(NodeId(820), vec![Arc::new(n.clone())]);
    let mut masked = Node::path(NodeId(840), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    // The export bakes the mask because it shows an instance of a symbol with an effect in its art.
    let mask = Node::group(NodeId(830), vec![Arc::new(shows("Moved")), Arc::new(hidden.clone())]);
    masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
    let shown = offset_instance(910, "Copies");
    let square = Node::path(NodeId(760), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let mut plain = Document::new(400.0, 400.0);
    plain.symbols.push(symbol("Copies", holder(700)));
    plain.symbols.push(symbol("Moved", with_effects(square, &[("path.offsetPath", json!({"offset": 1.0}))])));
    let cost = repeater_cost(&plain, &shown);
    assert!(cost > CROWD_ROOM);
    let crowd = |key: Node| crowded_blend(key, cost);
    let (blend, room): (&dyn Fn(Node) -> Node, _) = if crowded { (&crowd, cost + CROWD_ROOM) } else { (&blend, cost) };
    for (what, n, charged) in [
        ("a hidden key", blend(hidden.clone()), true),
        ("a key at 0% opacity", blend(clear.clone()), true),
        ("in a hidden group that is a key", blend(Node { visible: false, ..group(&hidden) }), true),
        ("in a hidden envelope that is a key", blend(Node { visible: false, ..envelope(offset_instance(900, "Copies"), false) }), true),
        ("hidden in an envelope that is a key", blend(envelope(hidden.clone(), false)), false),
        ("a hidden key with crop marks", blend(with_effects(hidden.clone(), &[("cropMarks", json!({}))])), true),
        ("the hidden one key of a blend", lone_blend(hidden.clone()), false),
        ("the one key of a blend, at 0% opacity", lone_blend(clear.clone()), false),
        ("the shown one key of a blend", lone_blend(offset_instance(900, "Copies")), true),
        ("in a hidden blend", Node { visible: false, ..blend(hidden.clone()) }, false),
        ("in a blend at 0% opacity", Node { opacity: 0.0, ..blend(clear.clone()) }, false),
        ("shown in a blend at 0% opacity", Node { opacity: 0.0, ..blend(offset_instance(900, "Copies")) }, false),
        ("in a blend in a hidden group", Node { visible: false, ..group(&blend(hidden.clone())) }, false),
        ("in the mask of a key", blend(masked.clone()), false),
    ] {
        let mut d = doc_with(n);
        d.symbols = plain.symbols.clone();
        let layer = d.layers[0].id;
        d.insert(Some(layer), 1, shown.clone()).unwrap();
        // The copies in the first instance get new ids, which must not include 910.
        d.fix_next_id();
        for placing in [None, Some((true, u64::MAX, WrittenLayers::default()))] {
            let out = with_repeater_allowance(room, || bake(&d, placing)).unwrap();
            let live = holds_live(out.node(NodeId(910)).unwrap());
            assert_eq!(live, charged, "{what}, symbols placed: {}, crowded: {crowded}", placing.is_some());
        }
    }
}

/// When the Repeaters of an instance that is a hidden key of a blend do not fit, the key keeps its
/// effect and stays hidden, and a writer finds the live Repeater in the blend.
#[test]
fn a_hidden_key_whose_repeater_does_not_fit_keeps_it_live() {
    let (_, holder) = holders()[0];
    let hidden = Node { visible: false, ..offset_instance(900, "Copies") };
    let mut d = doc_with(blend(hidden.clone()));
    d.symbols.push(symbol("Copies", holder(700)));
    for placing in [None, Some((true, u64::MAX, WrittenLayers::default()))] {
        let out = with_repeater_allowance(0, || bake(&d, placing)).unwrap();
        let key = out.node(NodeId(900)).unwrap();
        assert!(baked(Some(key)) && holds_live(key), "{key:?}");
        assert!(!key.visible);
        assert_eq!(key.appearance.effects, hidden.appearance.effects);
        assert!(found(&out, out.node(NodeId(810)).unwrap()), "a writer finds the Repeater");
    }
}

/// The objects beside a distorted Repeater that does not fit, in the art of an instance with an
/// effect, are baked with their own effects.
#[test]
fn a_refused_repeater_leaves_the_effects_beside_it_in_the_art_of_an_instance() {
    let mut square = Node::path(NodeId(750), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    square.appearance.effects.push(fx("path.offsetPath", json!({"offset": 1.0})));
    let (_, group) = holders()[0];
    let mut d = doc_with(offset_instance(900, "Copies"));
    d.symbols.push(symbol("Copies", Node::group(NodeId(740), vec![Arc::new(group(700)), Arc::new(square)])));
    let out = with_repeater_allowance(0, || bake(&d, None)).unwrap();
    let n = out.node(NodeId(900)).unwrap();
    assert!(holds_live(n), "{n:?}");
    let square = find(n, 750).unwrap();
    assert!(square.appearance.effects.is_empty(), "{square:?}");
    // The square's own offset adds 1 on each side, and the instance's effect adds nothing.
    let width = square.path_data().and_then(|p| p.bounds()).unwrap().width();
    assert!((width - 12.0).abs() < 1e-6, "{width}");
}

/// A distorted Repeater in the opacity mask of an instance still fits when the ones in the instance's
/// art do not.
#[test]
fn the_mask_of_an_instance_whose_repeater_does_not_fit_is_baked() {
    let mut large = distorted_repeater(701);
    let NodeKind::Repeat(spec) = &mut large.kind else { panic!("a Repeater") };
    let square = spec.source[0].clone();
    spec.source[0] = Arc::new(Node::group(NodeId(710), vec![square; 50]));
    let group = with_effects(Node::group(NodeId(700), vec![Arc::new(large)]), &[("distort.transform", json!({"moveV": 5}))]);
    let mut masked = offset_instance(900, "Large");
    masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(shows("Small"), true)));
    let mut d = doc_with(masked);
    d.symbols.push(symbol("Large", group));
    d.symbols.push(symbol("Small", distorted_repeater(750)));
    let small = repeater_cost(&d, &distorted_repeater(750));
    assert!(repeater_cost(&d, &offset_instance(900, "Large")) > small);
    let out = with_repeater_allowance(small, || bake(&d, Some((true, u64::MAX, WrittenLayers::default())))).unwrap();
    let n = out.node(NodeId(900)).unwrap();
    assert!(holds_live(n), "{n:?}");
    let mask = &n.extras().mask.as_ref().unwrap().art;
    assert!(baked(Some(mask)) && !holds_live(mask), "{mask:?}");
}

/// The instances that a Pathfinder operation takes in: those in a blend also when they are hidden or
/// at 0% opacity, since the blend's steps can show them, and other hidden ones when the export writes
/// hidden objects.
#[test]
fn the_instances_an_object_shows_include_the_hidden_keys_of_a_blend() {
    let hidden = |name| Arc::new(Node { visible: false, ..shows(name) });
    let clear = |name| Arc::new(Node { opacity: 0.0, ..shows(name) });
    let blend = Node::new(NodeId(810), NodeKind::Blend { children: vec![hidden("Key"), clear("Clear key")], spec: Default::default() });
    let group = Node::group(NodeId(820), vec![Arc::new(blend), Arc::new(shows("Member")), hidden("Hidden"), clear("Clear")]);
    for (hidden_objects, shown) in [(false, &["Key", "Clear key", "Member"][..]), (true, &["Key", "Clear key", "Member", "Hidden"][..])] {
        let mut names = vec![];
        shown_instances(&group, false, WrittenLayers { hidden_objects, ..Default::default() }, &mut |_, name| names.push(name.to_owned()));
        assert_eq!(names, shown, "hidden objects written: {hidden_objects}");
    }
}

/// A Pathfinder operation takes in the inline graphics of type as it does instances, so a symbol whose type
/// shows a distorted Repeater inline counts as one that shows it, and type at 0% opacity shows none.
#[test]
fn the_symbols_an_object_shows_include_the_inline_graphics_of_type() {
    let typed = |id: u64, name: &str| showing_inline(id, vec![vectorcraft_doc::InlineArt::new(name)]);
    let clear = Node { opacity: 0.0, ..typed(812, "Clear") };
    let group = Node::group(NodeId(820), vec![Arc::new(typed(811, "Inline")), Arc::new(shows("Member")), Arc::new(clear)]);
    let mut names = vec![];
    shown_instances(&group, false, WrittenLayers::default(), &mut |_, name| names.push(name.to_owned()));
    assert_eq!(names, ["Inline", "Member"]);

    let mut d = doc_with_copies();
    d.symbols.push(symbol("Typed", typed(813, "Copies")));
    d.symbols.push(symbol("Clear", Node { opacity: 0.0, ..typed(814, "Copies") }));
    let symbols = repeater_symbols(&d, WrittenLayers::default());
    assert_eq!(symbols.with[Revealed::default().place()], HashSet::from(["Copies", "Outer", "Typed"].map(String::from)));
}

/// Type as a clipping path draws its inline graphics only when its characters have a paint, so a symbol with
/// such type shows the distorted Repeater of the graphic only then.
#[test]
fn the_symbols_an_object_shows_leave_out_the_inline_graphics_of_type_that_only_clips() {
    for painted in [true, false] {
        let mut clip = showing_inline(811, vec![vectorcraft_doc::InlineArt::new("Copies")]);
        let NodeKind::Text(text) = &mut clip.kind else { panic!("expected type") };
        for run in &mut text.runs {
            run.style.fill = if painted { Paint::solid(Color::BLACK) } else { Paint::None };
        }
        let mut group = Node::group(NodeId(820), vec![Arc::new(clip), Arc::new(shows("Member"))]);
        group.set_clips(true);
        let mut names = vec![];
        shown_instances(&group, false, WrittenLayers::default(), &mut |_, name| names.push(name.to_owned()));
        assert_eq!(names, if painted { vec!["Copies", "Member"] } else { vec!["Member"] }, "painted: {painted}");

        // The steps of a blend can take the paint of the other key's type.
        let keys = vec![Arc::new(group.clone()), Arc::new(shows("Key"))];
        let blend = Node::new(NodeId(821), NodeKind::Blend { children: keys, spec: Default::default() });
        names.clear();
        shown_instances(&blend, false, WrittenLayers::default(), &mut |_, name| names.push(name.to_owned()));
        assert_eq!(names, ["Copies", "Member", "Key"], "painted: {painted}, in a blend");

        let mut d = doc_with_copies();
        d.symbols.push(symbol("Clipped", group));
        d.symbols.push(symbol("Clear", Node::group(NodeId(822), vec![Arc::new(Node { opacity: 0.0, ..shows("Copies") })])));
        // An instance can give the type a fill that the symbol does not give it, or another opacity to an object.
        let changed = |name: &str, fill: Option<Paint>, opacity: Option<f32>| {
            let mut instance = shows(name);
            instance.extras_mut().symbol_overrides = vec![vectorcraft_doc::SymbolOverride { path: vec![0], fill, opacity, ..Default::default() }];
            instance
        };
        let black = || Some(Paint::solid(Color::BLACK));
        d.symbols.push(symbol("Filled", changed("Clipped", black(), None)));
        let symbols = repeater_symbols(&d, WrittenLayers::default());
        assert_eq!(["Clipped", "Filled"].map(|name| symbols.shown_by(&shows(name), name)), [painted, true], "painted: {painted}");
        let clipped = [(Some(Paint::None), None), (None, Some(1.0)), (black(), None)].map(|(fill, opacity)| changed("Clipped", fill, opacity));
        assert_eq!(clipped.each_ref().map(|n| symbols.shown_by(n, "Clipped")), [painted, painted, true], "painted: {painted}");
        assert_eq!(clipped.each_ref().map(|n| reaches_repeater(&d, n, false)), [painted, painted, true], "painted: {painted}, left in place");
        let clear = [changed("Clear", black(), None), changed("Clear", None, Some(1.0))];
        assert_eq!(clear.map(|n| symbols.shown_by(&n, "Clear")), [false, true], "at 0% opacity");
    }
}

/// The Repeaters of an instance with an effect in perspective, or with one on its fill or stroke, take from
/// the objects of the export too. With room for one instance, the second one stays as it is and is counted
/// for the warning.
#[test]
fn the_repeaters_of_instances_in_perspective_or_with_fill_and_stroke_effects_share_the_allowance() {
    let plain = |id| instance(id, "Copies", craft_geom::Affine::IDENTITY);
    let painted = |id, stroke: bool| {
        let mut n = plain(id);
        n.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 1.0).into();
        for item in n.appearance.items.iter_mut().filter(|item| matches!(item, AppearanceItem::Stroke(_)) == stroke) {
            item.effects_mut().push(fx("distort.transform", json!({"moveV": 5})));
        }
        n
    };
    let projected = |id| {
        let projection = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.001, 0.0, 1.0];
        let at = vectorcraft_doc::PerspectiveAttachment { projection: Some(projection), ..Default::default() };
        let mut n = offset_instance(id, "Copies");
        n.extras_mut().perspective = Some(Box::new(at));
        n
    };
    let cases: [(&str, &dyn Fn(u64) -> Node); 3] =
        [("an effect in perspective", &projected), ("fill", &|id| painted(id, false)), ("stroke", &|id| painted(id, true))];
    for (what, make) in cases {
        let mut d = doc_with(make(900));
        d.symbols.push(symbol("Copies", distorted_repeater(701)));
        let layer = d.layers[0].id;
        d.insert(Some(layer), 1, make(910)).unwrap();
        // The copies in the first instance get new ids, which must not include 910.
        d.fix_next_id();
        let cost = repeater_cost(&d, &make(900));
        assert!(cost > 0, "{what}");
        for (limit, left) in [(cost, 1), (2 * cost, 0)] {
            let lost = art_left_out();
            let out = with_repeater_allowance(limit, || bake(&d, None)).unwrap();
            assert_eq!(art_left_out() - lost, left, "{what}, room for {limit} of {cost}");
            assert!(!is_instance(&out, 900), "{what}, room for {limit} of {cost}");
            assert_eq!(out.node(NodeId(910)) == d.node(NodeId(910)), left == 1, "{what}, room for {limit} of {cost}");
        }
    }
}

/// An instance can show a distorted Repeater that is at 0% opacity in its symbol. A Pathfinder group
/// around it, or around an instance of a symbol that holds it, then takes from the objects of the export.
#[test]
fn a_repeater_that_an_instance_shows_with_an_opacity_of_its_own_is_charged() {
    let shown = || {
        let mut n = shows("Clear");
        n.extras_mut().symbol_overrides.push(vectorcraft_doc::SymbolOverride { path: vec![0], opacity: Some(1.0), ..Default::default() });
        n
    };
    let max = vectorcraft_doc::live::MAX_GENERATED;
    // An instance without the override shows no Repeater, so its group needs no room.
    let cases = [("overridden", shown(), true), ("holds an overridden one", shows("Holds"), true), ("plain", shows("Clear"), false)];
    for (what, member, charged) in cases {
        let mut d = doc_with(with_effects(Node::group(NodeId(700), vec![Arc::new(member)]), &[("pathfinder.add", json!({}))]));
        let clear = Node { opacity: 0.0, ..distorted_repeater(900) };
        d.symbols.push(symbol("Clear", Node::group(NodeId(890), vec![Arc::new(clear)])));
        d.symbols.push(symbol("Holds", Node::group(NodeId(880), vec![Arc::new(shown())])));
        for limit in [0, max] {
            let out = with_repeater_allowance(limit, || bake(&d, Some((true, u64::MAX, WrittenLayers::default())))).unwrap();
            let n = out.node(NodeId(700)).unwrap();
            assert_eq!(!n.appearance.effects.is_empty(), charged && limit == 0, "{what}, room for {limit}: the effect stays");
            if charged {
                assert_eq!(holds_live(n), limit == 0, "{what}, room for {limit}");
            }
        }
    }
}

/// In a bake that leaves instances as they are, a Pathfinder group takes the Repeater from the art of
/// an instance in it too, at any depth. When it does not fit, the group keeps its effect around the
/// instance, and since a writer finds no Repeater there, the group is counted for the warning.
#[test]
fn a_pathfinder_group_charges_the_repeater_of_an_instance_that_other_bakes_leave() {
    for name in ["Copies", "Outer"] {
        let group = Node::group(NodeId(700), vec![Arc::new(shows(name))]);
        let mut d = doc_with(with_effects(group, &[("pathfinder.add", json!({}))]));
        d.symbols = doc_with_copies().symbols;
        for limit in [0, vectorcraft_doc::live::MAX_GENERATED] {
            let before = group_effects_kept();
            let baked = with_repeater_allowance(limit, || bake(&d, None));
            let out = baked.as_ref().unwrap_or(&d);
            let n = out.node(NodeId(700)).unwrap();
            assert_eq!(
                (n.appearance.effects.len(), is_instance(out, 850)),
                if limit == 0 { (1, true) } else { (0, false) },
                "{name}, room for {limit}"
            );
            assert!(!found(out, n), "{name}, room for {limit}");
            assert_eq!(group_effects_kept() - before, u64::from(limit == 0), "{name}, room for {limit}");
        }
    }
}

/// A bake that runs a second time, because an effect in it was incomplete, counts what stays live once.
#[test]
fn a_second_run_counts_a_kept_effect_once() {
    let group = Node::group(NodeId(700), vec![Arc::new(shows("Copies"))]);
    let mut d = doc_with(with_effects(group, &[("pathfinder.add", json!({}))]));
    d.symbols = doc_with_copies().symbols;
    let before = group_effects_kept();
    let mut runs = 0;
    let ((), incomplete) = with_repeater_allowance(0, || {
        crate::noting_incomplete_effects_as_drawn(|| {
            runs += 1;
            crate::note_incomplete_effect();
            drop(bake(&d, None));
        })
    });
    assert_eq!((incomplete, runs, group_effects_kept() - before), (true, 2, 1));
}

/// The distorted Repeater in an opacity mask that the effect of a group or instance moves is expanded
/// within the limit on what effects make. The first object whose mask does not fit stays as it is, and so
/// does the second one, whose mask is not expanded. Of an instance around others, only the ones in it stay
/// when it is the first: its own effect moves them and expands no mask.
#[test]
fn the_repeater_in_a_mask_that_an_effect_moves_stops_at_the_limit() {
    const ROOM: usize = 1_000_000;
    let moved = |n| with_effects(n, &[("distort.transform", json!({"moveV": 5}))]);
    let masked = |id| masked_square(id, distorted_repeater_over(960, 400.0), false);
    let group = |id| moved(Node::group(NodeId(id), vec![Arc::new(masked(id + 1))]));
    let shown = |id| moved(instance(id, "Masked", craft_geom::Affine::IDENTITY));
    let nested = |id| moved(instance(id, "Shows", craft_geom::Affine::IDENTITY));
    let around_two = |id| moved(instance(id, "Shows two", craft_geom::Affine::IDENTITY));
    // With how many instances the first object holds that stay in its place.
    type Case<'a> = (&'a str, &'a dyn Fn(u64) -> Node, u64);
    let cases: [Case; 4] = [
        ("a group", &group, 0),
        ("an instance", &shown, 0),
        ("an instance around another", &nested, 1),
        ("an instance around two others, one in a group", &around_two, 2),
    ];
    for (what, make, inside) in cases {
        let mut d = doc_with(make(900));
        d.symbols.push(symbol("Masked", masked(700)));
        d.symbols.push(symbol("Shows", shown(750)));
        d.symbols.push(symbol(
            "Shows two",
            Node::group(NodeId(760), vec![Arc::new(shown(761)), Arc::new(Node::group(NodeId(762), vec![Arc::new(shown(763))]))]),
        ));
        let layer = d.layers[0].id;
        d.insert(Some(layer), 1, make(910)).unwrap();
        d.fix_next_id();
        // The export with the limit lowered to `limit`, the objects it left, and the work done for it.
        let baked = |limit| {
            let (before, lost, mut left) = (made::LIMIT.replace(limit), art_left_out(), ROOM);
            let out = vectorcraft_doc::live::with_placement_work(&mut left, || (bake(&d, Some((true, u64::MAX, WrittenLayers::default()))), 0));
            made::LIMIT.set(before);
            (out.and_then(|(out, _)| out).unwrap_or_else(|| d.clone()), art_left_out() - lost, ROOM - left)
        };
        let (whole, lost, work) = baked(ROOM);
        assert_eq!(lost, 0, "{what}");
        let (short, lost, bounded) = baked(20);
        assert_eq!(lost, inside.max(1) + 1, "{what}");
        for id in [900, 910].map(NodeId) {
            assert_ne!(whole.node(id), d.node(id), "{what}: {id:?} fits");
            if id == NodeId(900) && inside > 0 {
                continue;
            }
            assert_eq!(short.node(id), d.node(id), "{what}: {id:?} stays as it is");
        }
        if inside > 0 {
            assert!(!is_instance(&short, 900), "{what}: the outer instance is placed");
            let mut left = 0;
            short.node(NodeId(900)).unwrap().walk(&mut |n| {
                let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return };
                assert_eq!((symbol.as_str(), n.appearance.effects.len()), ("Masked", 1), "{what}: the inner instance keeps its effect");
                assert_ne!(*xf, craft_geom::Affine::IDENTITY, "{what}: the outer effect moves the inner instance");
                left += 1;
            });
            assert_eq!(left, inside, "{what}: the inner instances stay");
        }
        assert!(bounded < work / 4, "{what}: {bounded} of {work}");
    }
}

/// The limit on masks that effects move also finds a distorted Repeater in the source of a Repeat or in a
/// symbol that the mask's art shows, and in the mask of a boundary that clips a Repeater's copies.
#[test]
fn effects_reshape_masks_with_repeaters_in_repeat_sources_symbols_or_boundaries() {
    let d = doc_with_copies();
    let mut spec = vectorcraft_doc::RepeatSpec::repeater(vec![], Arc::new(masked_square(960, distorted_repeater(900), false)));
    let vectorcraft_doc::RepeatKind::Repeater(repeater) = &mut spec.kind else { panic!("a Repeater") };
    repeater.clipped = true;
    let cases = [
        ("a Repeat source", masked_square(951, grid(distorted_repeater(900)), false)),
        ("a symbol", masked_square(951, shows("Copies"), false)),
        ("a clipping boundary", Node::new(NodeId(951), NodeKind::Repeat(spec))),
    ];
    for (what, member) in cases {
        let group = Node::group(NodeId(950), vec![Arc::new(member)]);
        assert!(!reshapes_repeater_masks(&d, &group, false), "{what} without an effect");
        let moved = with_effects(group, &[("distort.transform", json!({"moveV": 5}))]);
        assert!(reshapes_repeater_masks(&d, &moved, false), "{what} with an effect");
    }
}

/// The opacity masks in an object with an effect are looked through once while it bakes, for all the kinds
/// of art that its effects can make.
#[test]
fn the_masks_in_an_object_are_looked_through_once_while_it_bakes() {
    let member = Node::path(NodeId(951), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let group = with_effects(Node::group(NodeId(950), vec![Arc::new(member)]), &[("distort.transform", json!({"moveV": 5}))]);
    let d = doc_with(group);
    made::MASK_SCANS.take();
    let out = bake(&d, None).unwrap();
    let scans = made::MASK_SCANS.take();
    assert_ne!(out.node(NodeId(950)), d.node(NodeId(950)), "the effect is applied");
    assert_eq!(scans.iter().filter(|id| **id == NodeId(950)).count(), 1, "{scans:?}");
}

/// The symbols that hold distorted Repeaters are looked for once while the groups of an export are
/// evaluated before its raster effects, and not kept after that.
#[test]
fn the_symbols_with_repeaters_stay_known_while_groups_are_evaluated_before_raster_effects() {
    let group = with_effects(Node::group(NodeId(700), vec![Arc::new(shows("Copies"))]), &[("pathfinder.add", json!({}))]);
    let mut d = doc_with(group.clone());
    d.symbols = doc_with_copies().symbols;
    let known = evaluating_before_raster(|| {
        drop(drawn_container_before_raster(&d, &group));
        REACHED.with_borrow(|r| r.as_ref().map(|r| (r.source.len(), r.symbols.holds("Copies", Revealed::default()))))
    });
    assert_eq!(known, Some((2, true)));
    assert!(REACHED.with_borrow(Option::is_none));
}

/// A bake that asks about the symbols of a second document gets the answer for that document, and not the
/// one it keeps for the first, whose symbols have the same names.
#[test]
fn the_symbols_with_repeaters_are_known_for_each_document_apart() {
    let copies = doc_with_copies();
    let mut plain = Document::new(0.0, 0.0);
    plain.symbols.push(symbol("Copies", moved_square(900)));
    plain.symbols.push(symbol("Outer", shows("Copies")));
    let _reached = ReachedBefore::enter();
    let instance = shows("Outer");
    let reaches = [&copies, &plain, &copies].map(|d| reaches_repeater(d, &instance, false));
    assert_eq!(reaches, [true, false, true]);
}

/// A symbol dropped from a document and another one added in its place are told apart, also when the list of
/// symbols has the same length and place in memory.
#[test]
fn a_symbol_added_in_place_of_a_dropped_one_is_looked_through() {
    let mut d = Document::new(0.0, 0.0);
    d.symbols.push(symbol("Plain", moved_square(900)));
    let _reached = ReachedBefore::enter();
    let before = [reaches_repeater(&d, &shows("Plain"), false), reaches_repeater(&d, &shows("Copies"), false)];
    d.symbols.pop();
    d.symbols.push(symbol("Copies", distorted_repeater(900)));
    assert_eq!((before, reaches_repeater(&d, &shows("Copies"), false)), ([false, false], true));
}

/// A symbol that gets another name and keeps its art is found by the new name and not by the old one.
#[test]
fn a_symbol_with_a_new_name_and_the_same_art_is_looked_through() {
    let mut d = Document::new(0.0, 0.0);
    d.symbols.push(symbol("Before", distorted_repeater(900)));
    let _reached = ReachedBefore::enter();
    let found = |d: &Document| ["Before", "After"].map(|name| reaches_repeater(d, &shows(name), false));
    let before = found(&d);
    d.symbols[0].name = "After".into();
    assert_eq!([before, found(&d)], [[true, false], [false, true]]);
}

/// An instance whose only effect is a shadow on its fill stays an instance with that effect, and counts for
/// the warning, when the distorted Repeater in its symbol's art does not fit: art with the Repeater live in
/// it could not have the shadow.
#[test]
fn an_instance_with_a_shadow_on_its_fill_stays_when_its_repeater_does_not_fit() {
    let mut n = instance(900, "Copies", craft_geom::Affine::IDENTITY);
    let mut look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    look.fill_mut().unwrap().effects.push(fx("stylize.dropShadow", json!({})));
    n.appearance = look.into();
    let mut d = doc_with(n);
    d.symbols = doc_with_copies().symbols;
    for limit in [0, vectorcraft_doc::live::MAX_GENERATED] {
        let lost = art_left_out();
        let baked = with_repeater_allowance(limit, || bake(&d, None));
        let out = baked.as_ref().unwrap_or(&d);
        assert_eq!(is_instance(out, 900), limit == 0, "room for {limit}");
        assert_eq!(art_left_out() - lost, u64::from(limit == 0), "room for {limit}");
        if limit == 0 {
            assert_eq!(out.node(NodeId(900)), d.node(NodeId(900)));
        }
    }
}

/// A distorted Repeater that is hidden in the art of a symbol, or in a hidden instance, counts when
/// the export writes hidden objects: the effect that takes it in stays with the live Repeater when it
/// does not fit. Left out of the file, it does not count and the effect is applied.
#[test]
fn a_hidden_repeater_in_symbol_art_that_the_export_writes_is_charged() {
    let moved = |n: Node| with_effects(n, &[("distort.transform", json!({"moveV": 5}))]);
    let square = || Arc::new(Node::path(NodeId(950), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()));
    let add = |member| with_effects(Node::group(NodeId(900), vec![square(), Arc::new(member)]), &[("pathfinder.add", json!({}))]);
    let hidden_instance = moved(Node::group(NodeId(880), vec![Arc::new(Node { visible: false, ..shows("Copies") })]));
    let left_out = WrittenLayers::default();
    let written = WrittenLayers { hidden_objects: true, ..left_out };
    for (what, n) in [
        ("an instance with an effect", offset_instance(900, "Hides")),
        ("a Pathfinder group over an instance", add(shows("Hides"))),
        ("a Pathfinder group over a hidden instance", add(hidden_instance)),
    ] {
        let mut d = doc_with(n);
        d.symbols = doc_with_copies().symbols;
        let hidden = Node { visible: false, ..distorted_repeater(701) };
        d.symbols.push(symbol("Hides", moved(Node::group(NodeId(700), vec![Arc::new(hidden)]))));
        for (layers, limit, live) in [(left_out, 0, false), (written, 0, true), (written, vectorcraft_doc::live::MAX_GENERATED, false)] {
            let out = with_repeater_allowance(limit, || bake(&d, Some((true, u64::MAX, layers)))).unwrap();
            let n = out.node(NodeId(900)).unwrap();
            assert_eq!(holds_live(n), live, "{what}, {layers:?}, room for {limit}");
            assert_eq!(!n.appearance.effects.is_empty(), live, "{what}, {layers:?}, room for {limit}: the effect stays");
        }
    }
}

/// An instance's Offset Path reshapes the 10 pt copies of a distorted Repeater that is placed right in its
/// symbol's art, by 1 pt on each side, and they are not charged again when the art is baked. With room for
/// one object fewer, the Repeater stays live.
#[test]
fn a_repeater_that_an_instance_reshapes_is_charged_once() {
    let mut d = doc_with(offset_instance(900, "Copies"));
    d.symbols.push(symbol("Copies", distorted_repeater(701)));
    let alone = repeater_cost(&d, &distorted_repeater(701));
    let cost = repeater_cost(&d, &offset_instance(900, "Copies"));
    assert!(cost > 0 && cost < 2 * alone, "{cost} in the instance, {alone} on its own");
    for (limit, live) in [(cost, false), (cost - 1, true)] {
        let out = with_repeater_allowance(limit, || bake(&d, None)).unwrap();
        let n = out.node(NodeId(900)).unwrap();
        assert_eq!(holds_live(n), live, "room for {limit} of {cost}");
        if !live {
            let mut widths = vec![];
            n.walk(&mut |c| {
                if c.appearance.has_drawn_fill() || c.appearance.has_drawn_stroke() {
                    widths.extend(c.path_data().and_then(|p| p.bounds()).map(|b| b.width()));
                }
            });
            let count = |width: f64| widths.iter().filter(|w| (**w - width).abs() < 1e-6).count();
            assert!(count(12.0) > 1 && count(10.0) == 0, "{widths:?}");
        }
    }
}

/// A Pathfinder group whose only distorted Repeater is in the art of an instance takes from the
/// objects of the export too. When the Repeater does not fit, a writer finds it in the art that
/// takes the place of the instance.
#[test]
fn a_pathfinder_charges_the_repeater_in_the_art_of_an_instance() {
    let mut d = doc_with(with_effects(Node::group(NodeId(700), vec![Arc::new(shows("Outer"))]), &[("pathfinder.add", json!({}))]));
    d.symbols = doc_with_copies().symbols;
    let baked = |limit| {
        let placing = Some((true, u64::MAX, WrittenLayers::default()));
        with_repeater_allowance(limit, || bake(&d, placing)).unwrap()
    };
    let out = baked(0);
    let n = out.node(NodeId(700)).unwrap();
    assert!(holds_live(n) && n.appearance.effects.len() == 1 && found(&out, n), "{n:?}");
    let out = baked(vectorcraft_doc::live::MAX_GENERATED);
    let n = out.node(NodeId(700)).unwrap();
    assert!(!holds_live(n) && n.appearance.effects.is_empty(), "{n:?}");
}

/// The steps of a blend can show a key at 0% opacity, so the distorted Repeater that an effect of such
/// a key takes from the art of an instance counts too, and so does one that an effect in the art of
/// an instance that is such a key takes in. A Repeater that does not fit stays live.
#[test]
fn a_clear_key_that_shows_an_instance_is_charged() {
    let clear = |n: Node| Node { opacity: 0.0, ..n };
    let pathfinder = with_effects(Node::group(NodeId(700), vec![Arc::new(shows("Outer"))]), &[("pathfinder.add", json!({}))]);
    for (what, key) in [("a Pathfinder group over an instance", pathfinder), ("an instance", shows("Moved"))] {
        let mut d = doc_with(blend(clear(key)));
        d.symbols = doc_with_copies().symbols;
        d.symbols.push(symbol("Moved", holders()[0].1(600)));
        for limit in [0, vectorcraft_doc::live::MAX_GENERATED] {
            let placing = Some((true, u64::MAX, WrittenLayers::default()));
            let out = with_repeater_allowance(limit, || bake(&d, placing)).unwrap();
            let blend = out.node(NodeId(810)).unwrap();
            assert_eq!(holds_live(blend), limit == 0, "{what}, room for {limit}");
            assert_eq!(found(&out, blend), limit == 0, "{what}, room for {limit}");
            if what == "an instance" {
                let first = &blend.children().unwrap()[0];
                // With room for them, the keys and steps are in one group.
                let key = if limit == 0 { first } else { &first.children().unwrap()[0] };
                assert_eq!(key.opacity, 0.0, "room for {limit}");
            }
        }
    }
}

/// `blend`, whose key shows the symbol `Moved` with a hidden Repeater in its art, before a shown
/// Repeater, 910, under an effect.
fn doc_with_hidden_art_in_a_key(blend: Node) -> Document {
    let (_, holder) = holders()[0];
    let mut d = doc_with(blend);
    // The effect of the shown square makes the export place the symbol's art.
    let square = Node::path(NodeId(760), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let square = with_effects(square, &[("path.offsetPath", json!({"offset": 1.0}))]);
    let hidden = Node { visible: false, ..holder(700) };
    d.symbols.push(symbol("Moved", Node::group(NodeId(740), vec![Arc::new(hidden), Arc::new(square)])));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 1, holder(910)).unwrap();
    // The placed art gets new ids, which must not include 910.
    d.fix_next_id();
    d
}

/// The steps of a blend show the art of an instance as the instance does, so a hidden object in the
/// art of an instance that is a key takes nothing from the allowance when the steps do not fit and the
/// key is baked by itself.
#[test]
fn a_hidden_object_in_the_art_of_a_key_is_not_charged() {
    let cost = repeater_cost(&Document::new(400.0, 400.0), &holders()[0].1(910));
    assert!(cost > CROWD_ROOM);
    for opacity in [1.0, 0.0] {
        let d = doc_with_hidden_art_in_a_key(crowded_blend(Node { opacity, ..shows("Moved") }, cost));
        let before = blend_steps_left_out();
        let out = with_repeater_allowance(cost + CROWD_ROOM, || bake(&d, Some((true, u64::MAX, WrittenLayers::default())))).unwrap();
        assert_eq!(blend_steps_left_out() - before, 1, "an instance at opacity {opacity}");
        assert!(!holds_live(out.node(NodeId(910)).unwrap()), "an instance at opacity {opacity}");
    }
}

/// The effect in the art of an instance that is a key makes the export expand the blend, which takes
/// all that it generates from the allowance, the copies of a hidden Repeater in that art too. With room
/// for the shown Repeater alone, the steps do not fit and give back what they took.
#[test]
fn a_hidden_object_in_the_art_of_a_key_is_charged_with_the_expanded_blend() {
    let (_, holder) = holders()[0];
    for opacity in [1.0, 0.0] {
        let d = doc_with_hidden_art_in_a_key(blend(Node { opacity, ..shows("Moved") }));
        let cost = repeater_cost(&d, &holder(910));
        assert!(cost > 0);
        let placing = Some((true, u64::MAX, WrittenLayers::default()));
        let most = vectorcraft_doc::live::MAX_GENERATED;
        let every = most - within_allowance(most, || bake(&d, placing)).1;
        assert!(every > cost, "the expansion of the blend is charged: {every} objects, {cost} for the shown Repeater");
        for (allowance, live) in [(cost, false), (every - 1, true), (every, false)] {
            let out = with_repeater_allowance(allowance, || bake(&d, placing)).unwrap();
            assert_eq!(holds_live(out.node(NodeId(910)).unwrap()), live, "an instance at opacity {opacity}, {allowance} objects");
        }
    }
}

/// A writer finds each distorted Repeater that did not fit in the allowance in the live object it
/// draws, also as a hidden key of a blend, and none in one that was baked.
#[test]
fn a_writer_finds_the_distorted_repeaters_that_stayed_live() {
    let hidden = |id| Node { visible: false, ..distorted_repeater(id) };
    let shown = WrittenArt::default();
    for (what, n, live) in [
        ("a Repeater", distorted_repeater(900), true),
        ("in a Grid Repeat", grid(distorted_repeater(900)), true),
        ("a hidden key of a blend", blend(hidden(900)), true),
        ("the hidden one key of a blend", lone_blend(hidden(900)), false),
        ("in a hidden group of a blend", blend(Node { visible: false, ..Node::group(NodeId(820), vec![Arc::new(hidden(900))]) }), true),
        ("hidden in a Grid Repeat", grid(hidden(900)), false),
    ] {
        let d = Document::new(0.0, 0.0);
        assert_eq!(holds_distorted_repeater(&d, &n, shown), live, "{what}");
        assert!(holds_distorted_repeater(&d, &n, WrittenArt { hidden: true, ..shown }), "{what}, for a writer that writes hidden objects");
    }
    let d = doc_with(distorted_repeater(900));
    let left = |out: Document| found(&out, &out.layers[0]);
    assert!(!left(bake_document(&d).unwrap()), "the Repeater is baked");
    assert!(left(with_repeater_allowance(0, || bake_document(&d)).unwrap()), "the Repeater does not fit");
    assert_eq!(REPEATER_LEFT.with(std::cell::Cell::get), None, "the allowance ends with the call");
    // An empty group has no size to lay out, so a Repeater of one makes no copies.
    let mut empty = distorted_repeater(900);
    let NodeKind::Repeat(spec) = &mut empty.kind else { panic!("a Repeater") };
    spec.source[0] = Arc::new(Node::group(NodeId(901), vec![]));
    assert!(spec.distorted() && spec.transforms(None).is_empty());
    // A Repeater whose boundary is not a shape makes none either, whatever its source holds.
    let outer = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(distorted_repeater(900))], Arc::new(Node::group(NodeId(902), vec![])));
    assert!(outer.transforms(None).is_empty());
    let outer = Node::new(NodeId(903), NodeKind::Repeat(outer));
    let one_level = WrittenArt { nested: false, ..shown };
    for n in [grid(empty.clone()), empty, grid(outer.clone()), envelope(outer.clone(), false), outer] {
        assert!(!found(&Document::new(0.0, 0.0), &n), "a Repeater that makes no copies");
        assert!(!holds_distorted_repeater(&Document::new(0.0, 0.0), &n, one_level), "a Repeater that makes no copies, one level at a time");
    }
}

/// Symbols in a Grid Repeat stay in its copies, where the writer looks through them itself. An
/// envelope bends them into its own art.
#[test]
fn a_writer_finds_distorted_repeaters_in_the_symbols_that_an_envelope_bends() {
    let mut symbols = doc_with_copies();
    assert!(!found(&symbols, &grid(shows("Outer"))), "in a symbol that the copies show");
    assert!(found(&symbols, &envelope(shows("Outer"), false)), "in a symbol that a symbol shows, in an envelope");
    assert!(found(&symbols, &grid(envelope(grid(shows("Outer")), false))), "in a symbol in a Grid Repeat in an envelope");
    assert!(!found(&symbols, &envelope(shows("Missing"), false)), "a symbol the document doesn't hold");
    // An envelope bends the art of symbols 16 deep in one another, and one around it those in what
    // it leaves.
    for link in 0..20 {
        symbols.symbols.push(symbol(&format!("Link {link}"), shows(&if link < 19 { format!("Link {}", link + 1) } else { "Copies".into() })));
    }
    assert!(found(&symbols, &envelope(shows("Link 5"), false)), "in the 16th symbol of a chain");
    assert!(!found(&symbols, &envelope(shows("Link 4"), false)), "in the 17th symbol of a chain");
    assert!(found(&symbols, &envelope(envelope(shows("Link 4"), false), false)), "in the 17th symbol of a chain, in two envelopes");
    // An envelope leaves the graphics in type out.
    let mut text = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "Type", Default::default());
    text.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("Copies"), Default::default()));
    let text = Node::new(NodeId(855), NodeKind::Text(Box::new(text)));
    for n in [grid(text.clone()), envelope(text, true)] {
        assert!(!found(&symbols, &n), "in a graphic in type");
    }
    // A symbol that holds an envelope around itself ends the search.
    symbols.symbols.push(symbol("Loop", envelope(shows("Loop"), true)));
    assert!(!found(&symbols, &envelope(shows("Loop"), true)), "in a symbol that shows itself");
}

/// The tiles and opacity masks in a Grid Repeat stay in its copies too. An envelope bends the masks
/// that are linked and, with Distort Pattern Fills, the tiles.
#[test]
fn a_writer_finds_distorted_repeaters_in_the_tiles_and_masks_that_an_envelope_bends() {
    let mut symbols = Document::new(0.0, 0.0);
    symbols.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(distorted_repeater(900))]));
    let square = || Node::path(NodeId(860), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    assert!(!found(&symbols, &envelope(square(), true)), "a path shows neither");
    let mut tiled = square();
    tiled.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Tile"));
    assert!(!found(&symbols, &grid(tiled.clone())), "in a pattern's tile that the copies show");
    // An envelope with Distort Pattern Fills makes the tiles part of its art, also in a symbol that
    // is shown outside it too.
    symbols.symbols.push(symbol("Tiled", tiled.clone()));
    for bends in [false, true] {
        let both = Node::group(NodeId(880), vec![Arc::new(shows("Tiled")), Arc::new(envelope(shows("Tiled"), bends))]);
        assert_eq!(found(&symbols, &both), bends, "in a pattern in an envelope, tiles bend: {bends}");
    }
    // The color that a copy samples replaces its pattern, directly and in a symbol.
    for (art, colored) in [(tiled.clone(), false), (tiled.clone(), true), (shows("Tiled"), false), (shows("Tiled"), true)] {
        let mut spec = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(art)], Arc::new(square()));
        let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        if colored {
            grid.backdrop.colorizer = vectorcraft_doc::repeater::BackdropMode::BackdropContent;
        }
        let bent = envelope(Node::new(NodeId(875), NodeKind::Repeat(spec)), true);
        assert_eq!(found(&symbols, &bent), !colored, "in a pattern of the copies of a Repeater, colored: {colored}");
    }
    // Each envelope bends the tiles of one more pattern inside a pattern.
    symbols.patterns.push(vectorcraft_doc::PatternDef::new("Outer tile", vec![Arc::new(tiled.clone())]));
    let mut nested = square();
    nested.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Outer tile"));
    let one = envelope(nested, true);
    assert!(!found(&symbols, &one), "in a pattern in a pattern, in one envelope");
    assert!(found(&symbols, &envelope(one, true)), "in a pattern in a pattern, in two envelopes");
    let AppearanceItem::Fill(fill) = &mut tiled.appearance.items[0] else { panic!("a fill") };
    fill.visible = false;
    assert!(!found(&symbols, &envelope(tiled, true)), "in a pattern that a hidden fill paints with");
    for (disabled, linked) in [(false, true), (true, true), (false, false)] {
        let mut masked = square();
        let mask = vectorcraft_doc::OpacityMask { disabled, linked, ..vectorcraft_doc::OpacityMask::new(distorted_repeater(900), true) };
        masked.extras_mut().mask = Some(Box::new(mask));
        let what = format!("disabled: {disabled}, linked: {linked}");
        assert!(!found(&symbols, &grid(masked.clone())), "in an opacity mask of the copies, {what}");
        assert_eq!(found(&symbols, &envelope(masked.clone(), false)), linked && !disabled, "in an opacity mask that bends, {what}");
        let unmasked = WrittenArt { masks: false, ..Default::default() };
        assert!(!holds_distorted_repeater(&symbols, &envelope(masked.clone(), false), unmasked), "in a mask that is left out, {what}");
        // An envelope around a graph bends the unlinked masks of its copies of designs too.
        for design in [false, true] {
            masked.extras_mut().graph_design_art = design;
            let mut graph = Node::group(NodeId(870), vec![Arc::new(masked.clone())]);
            assert_eq!(found(&symbols, &envelope(graph.clone(), false)), linked && !disabled, "in a plain group, {what}");
            graph.extras_mut().graph = Some(Default::default());
            let bends = (linked || design) && !disabled;
            assert_eq!(found(&symbols, &envelope(graph.clone(), false)), bends, "in a graph, design: {design}, {what}");
            assert!(!found(&symbols, &grid(graph)), "in the copies of a graph, design: {design}, {what}");
        }
    }
}

/// An envelope bends the tiles of the fills and of the strokes that it outlines. Brushed strokes and
/// the strokes of type stay strokes, whose patterns the writer comes to itself, and hidden art in a
/// tile stays hidden.
#[test]
fn a_writer_finds_distorted_repeaters_only_in_the_tiles_that_an_envelope_draws() {
    let mut d = Document::new(0.0, 0.0);
    let pattern = |name: &str, art| vectorcraft_doc::PatternDef::new(name, vec![Arc::new(art)]);
    d.patterns.push(pattern("Tile", distorted_repeater(900)));
    d.patterns.push(pattern("Hidden", Node { visible: false, ..distorted_repeater(900) }));
    let paint = vectorcraft_doc::pattern::pattern_paint;
    let square = |fill: Paint, stroke: Paint, brush: Option<&str>| {
        let mut n = Node::path(NodeId(860), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(fill, stroke, 1.0));
        n.appearance.stroke_mut().unwrap().brush = brush.map(Into::into);
        n
    };
    let text = |fill: Paint, stroke: Paint, xf: Affine| {
        let style = vectorcraft_doc::CharStyle { fill, stroke, stroke_width: 1.0, ..Default::default() };
        let t = vectorcraft_doc::TextObject { xf, ..vectorcraft_doc::TextObject::point(Point::ZERO, "A", style) };
        Node::new(NodeId(865), NodeKind::Text(Box::new(t)))
    };
    let (even, uneven) = (Affine::scale(2.0), Affine::scale_non_uniform(2.0, 1.0));
    d.symbols.push(symbol("Type", text(Paint::None, paint("Tile"), Affine::IDENTITY)));
    d.symbols.push(symbol("Narrow type", text(Paint::None, paint("Tile"), uneven.inverse())));
    let instance_of = |name: &str, xf| Node::new(NodeId(850), NodeKind::SymbolInstance { symbol: name.into(), xf });
    let instance = |xf| instance_of("Type", xf);
    d.symbols.push(symbol("Stretched", instance_of("Narrow type", uneven)));
    // Copies that a black backdrop turns by `tone` degrees and Copy Rotation by `copy` in grid axes
    // stretched by `aspect`.
    let turned = |tone, copy, aspect| {
        let boundary = Node::path(NodeId(866), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
        let mut spec = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(instance(Affine::IDENTITY))], Arc::new(boundary));
        let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        (grid.backdrop.rotate_by_tone, grid.backdrop.tone_rotation, grid.backdrop.tone_aspect) = (true, tone, aspect);
        grid.copy_rotation = copy;
        grid.backdrop.sample = Some(Arc::new(vectorcraft_doc::repeater::BackdropSample::new(1, 1, Affine::scale(100.0), vec![[0; 3]]).unwrap()));
        Node::new(NodeId(867), NodeKind::Repeat(spec))
    };
    // A file of 100 by 100 pt that shows the type, placed `width` wide. The document stores its bytes.
    for width in [100.0, 200.0] {
        d.images.insert(format!("repeater-type-{width}"), vectorcraft_doc::ImageBlob::new("application/json", vec![]));
    }
    let placed = |width: f64| {
        let p = vectorcraft_doc::PlacedDocument {
            link: vectorcraft_doc::LinkInfo::new("/art/type.vectorcraft"),
            key: format!("repeater-type-{width}"),
            bounding: false,
            page_box: Default::default(),
            width,
            height: 100.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let mut file = Document::new(0.0, 0.0);
        file.patterns.clone_from(&d.patterns);
        let art = Node::group(NodeId(0), vec![Arc::new(text(Paint::None, paint("Tile"), Affine::IDENTITY))]);
        vectorcraft_doc::placed_document::prime(&p, Default::default(), (file, art, Rect::new(0.0, 0.0, 100.0, 100.0)));
        Node::new(NodeId(868), NodeKind::PlacedDocument(Box::new(p)))
    };
    assert!(!found(&d, &envelope(placed(100.0), true)), "in the stroke of type in a placed document");
    assert!(found(&d, &envelope(placed(200.0), true)), "in the stroke of type in a placed document scaled unevenly");
    for (what, n, bent) in [
        ("the stroke of type in copies turned by tone", turned(30.0, 0.0, 1.0), false),
        ("the stroke of type in copies sheared by a tone turn", turned(30.0, 0.0, 4.0), true),
        ("the stroke of type in copies turned by Copy Rotation", turned(0.0, 30.0, 1.0), false),
        ("the stroke of type in copies sheared by Copy Rotation", turned(0.0, 30.0, 4.0), true),
        ("the stroke of type in copies that Copy Rotation turns halfway round", turned(0.0, 180.0, 4.0), false),
        ("the stroke of type in copies that Copy Rotation turns all the way round", turned(0.0, 360.0, 4.0), false),
        ("the stroke of type in an instance", instance(even), false),
        ("the stroke of type in an instance scaled unevenly", instance(uneven), true),
        ("the stroke of narrow type in an instance", instance_of("Narrow type", even), true),
        ("the stroke of narrow type in an instance that undoes it", instance_of("Narrow type", uneven), false),
        ("the stroke of narrow type in an instance that undoes it, in another", instance_of("Stretched", even), false),
        ("the stroke of narrow type in an instance turned before it stretches", instance_of("Narrow type", uneven * Affine::rotate(0.5)), true),
        ("a fill", square(paint("Tile"), Paint::None, None), true),
        ("a stroke", square(Paint::None, paint("Tile"), None), true),
        ("a brushed stroke", square(Paint::None, paint("Tile"), Some("Pen")), false),
        ("the fill of type", text(paint("Tile"), Paint::None, even), true),
        ("the stroke of type", text(Paint::None, paint("Tile"), even), false),
        ("the stroke of type scaled unevenly", text(Paint::None, paint("Tile"), uneven), true),
        ("a tile with hidden art", square(paint("Hidden"), Paint::None, None), false),
    ] {
        let n = envelope(n, true);
        assert_eq!(found(&d, &n), bent, "in {what}");
        // The expanded art still has the pattern of a stroke that the search leaves to the writer.
        let (art, mut left) = (crate::expand_live_deep(Some(&d), &n), false);
        art.walk(&mut |n| left |= n.appearance.items.iter().any(|i| matches!(i.paint(), Paint::Pattern { .. })));
        assert_eq!(left, !bent && what.contains("stroke"), "the pattern of {what} in the expanded art");
    }
    d.set_symbol_nine_slice("Type", Some(Default::default()));
    let sliced = Node::new(NodeId(850), NodeKind::SymbolInstance { symbol: "Type".into(), xf: even });
    assert!(found(&d, &envelope(sliced, true)), "in the stroke of type that 9-slice guides can scale unevenly");
    let hidden = WrittenArt { hidden: true, ..Default::default() };
    let tiled = envelope(square(paint("Hidden"), Paint::None, None), true);
    assert!(holds_distorted_repeater(&d, &tiled, hidden), "a writer that writes hidden objects");
}

/// A writer that expands a level at a time comes to the live objects in another one itself, except
/// those in an envelope, which bends them into its own art.
#[test]
fn a_writer_of_one_level_at_a_time_finds_only_the_distorted_repeaters_of_that_level() {
    let level = WrittenArt { nested: false, ..Default::default() };
    let d = Document::new(0.0, 0.0);
    let one = |n: &Node| holds_distorted_repeater(&d, n, level);
    assert!(one(&distorted_repeater(900)), "the Repeater itself");
    assert!(!one(&grid(distorted_repeater(900))), "in a Grid Repeat");
    assert!(one(&envelope(grid(distorted_repeater(900)), false)), "in a Grid Repeat in an envelope");
    assert!(!one(&grid(envelope(distorted_repeater(900), false))), "in an envelope in a Grid Repeat");
}

/// A writer finds a distorted Repeater in a file that a placed file shows: both are read already,
/// each under its own key, from the bytes that the document showing it stores.
#[test]
fn a_writer_finds_distorted_repeaters_in_placed_documents() {
    let blob = || vectorcraft_doc::ImageBlob::new("application/json", vec![]);
    let mut symbols = doc_with_copies();
    symbols.images.insert("repeater-inner".into(), blob());
    let mut host = Document::new(0.0, 0.0);
    for name in ["outer", "symbol", "template", "template-sheared", "template-bent", "template-unnamed"] {
        host.images.insert(format!("repeater-{name}"), blob());
    }
    let placed = |key: &str| vectorcraft_doc::PlacedDocument {
        link: vectorcraft_doc::LinkInfo::new("/art/repeater.vectorcraft"),
        key: key.into(),
        bounding: false,
        page_box: Default::default(),
        width: 100.0,
        height: 100.0,
        xf: Affine::IDENTITY,
        placement: Default::default(),
    };
    let (outer, inner) = (placed("repeater-outer"), placed("repeater-inner"));
    let read = |p: &vectorcraft_doc::PlacedDocument, art| {
        // Symbols are found in the file that shows them.
        let read = (symbols.clone(), Node::group(NodeId(0), vec![Arc::new(art)]), Rect::new(0.0, 0.0, 100.0, 100.0));
        vectorcraft_doc::placed_document::prime(p, Default::default(), read);
    };
    read(&inner.within(&outer, None), Node::group(NodeId(0), vec![Arc::new(grid(distorted_repeater(900)))]));
    read(&outer, Node::new(NodeId(830), NodeKind::PlacedDocument(Box::new(inner))));
    let outer = Node::new(NodeId(840), NodeKind::PlacedDocument(Box::new(outer)));
    assert!(found(&host, &outer), "in a placed document of a placed document");
    let shown_in_file = placed("repeater-symbol");
    read(&shown_in_file, shows("Outer"));
    let shown_in_file = Node::new(NodeId(845), NodeKind::PlacedDocument(Box::new(shown_in_file)));
    assert!(!found(&host, &shown_in_file), "in a symbol that a placed document shows");
    assert!(found(&host, &envelope(shown_in_file, false)), "in a symbol that a placed document shows, in an envelope");
    // A Template Repeater takes nothing from a source with no width, which a shear gives one.
    let mut line = Node::path(NodeId(901), shapes::line(Point::new(5.0, 0.0), Point::new(5.0, 10.0)), Appearance::default_art());
    line.name = Some("Tile".into());
    let mut template = distorted_repeater(900);
    let NodeKind::Repeat(spec) = &mut template.kind else { panic!("a Repeater") };
    spec.source[0] = Arc::new(line);
    let vectorcraft_doc::RepeatKind::Repeater(cells) = &mut spec.kind else { panic!("a Repeater") };
    cells.geometry = vectorcraft_doc::repeater::RepeaterGeometry::Template;
    let area = vectorcraft_doc::repeater_template::TemplateArea { name: "Tile".into(), bounds: Rect::new(0.0, 0.0, 10.0, 10.0) };
    cells.template = vectorcraft_doc::repeater_template::RepeaterTemplate::new(vec![area]).map(Box::new);
    for (key, shear) in [("repeater-template", 0.0), ("repeater-template-sheared", 1.0)] {
        let mut p = placed(key);
        p.xf = Affine::new([1.0, 0.0, shear, 1.0, 0.0, 0.0]);
        read(&p, template.clone());
        let n = Node::new(NodeId(846), NodeKind::PlacedDocument(Box::new(p)));
        assert_eq!(found(&host, &n), shear != 0.0, "a source with no width, sheared by {shear}");
    }
    // In an envelope there too, but not when no shear can make the Repeater draw its source.
    let mut unnamed = template.clone();
    let NodeKind::Repeat(spec) = &mut unnamed.kind else { panic!("a Repeater") };
    Arc::make_mut(&mut spec.source[0]).name = None;
    for (key, art, draws) in [("repeater-template-bent", template, true), ("repeater-template-unnamed", unnamed, false)] {
        let mut p = placed(key);
        p.xf = Affine::new([1.0, 0.0, 1.0, 1.0, 0.0, 0.0]);
        read(&p, envelope(art, false));
        let n = Node::new(NodeId(846), NodeKind::PlacedDocument(Box::new(p)));
        assert_eq!(found(&host, &n), draws, "{key}");
    }
}

/// A distorted Repeater counts only in art that the writer draws: not in objects at 0% opacity that
/// it leaves out, or, in an envelope that bends tiles, in a paint that a symbol instance replaces or in
/// the paint of a boundary.
#[test]
fn a_writer_finds_distorted_repeaters_only_in_the_art_it_draws() {
    let shown = WrittenArt::default();
    let square = || Node::path(NodeId(860), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let tile = || vectorcraft_doc::pattern::pattern_paint("Tile");
    let mut tiled = square();
    tiled.appearance.set_fill(tile());
    let mut d = Document::new(0.0, 0.0);
    d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(distorted_repeater(900))]));
    for (name, art) in [("Tiled", tiled.clone()), ("Plain", square())] {
        d.symbols.push(vectorcraft_doc::Symbol { name: name.into(), dynamic: true, art: Arc::new(art) });
    }
    // At 0% opacity, also as a blend's key, which the steps can show when there is another key.
    let clear = || vec![Arc::new(Node { opacity: 0.0, ..Node::group(NodeId(890), vec![Arc::new(distorted_repeater(900))]) })];
    let grid = NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(clear(), 0.0, 0.0));
    let lone = NodeKind::Blend { children: clear(), spec: Default::default() };
    let keys = clear().into_iter().chain([Arc::new(square())]).collect();
    let blend = NodeKind::Blend { children: keys, spec: Default::default() };
    for (what, kind, left_out) in [("a Grid Repeat", grid, false), ("a blend with one key", lone, false), ("a blend", blend, true)] {
        let n = Node::new(NodeId(800), kind);
        assert!(holds_distorted_repeater(&d, &n, shown), "at 0% opacity in {what}");
        let opaque = WrittenArt { clear: false, ..shown };
        assert_eq!(holds_distorted_repeater(&d, &n, opaque), left_out, "at 0% opacity in {what}, for a writer that leaves it out");
    }
    // An instance's own paints replace the ones of its symbol's art.
    let black = vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::BLACK);
    for (name, fill, live) in [("Tiled", black, false), ("Plain", tile(), true)] {
        let plain = Node::new(NodeId(850), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY });
        let mut own = plain.clone();
        own.extras_mut().symbol_overrides = vec![vectorcraft_doc::SymbolOverride { fill: Some(fill), ..Default::default() }];
        assert_eq!(holds_distorted_repeater(&d, &envelope(own.clone(), true), shown), live, "in the pattern of an instance of {name}");
        let both = Node::group(NodeId(880), vec![Arc::new(plain), Arc::new(own)]);
        assert!(holds_distorted_repeater(&d, &envelope(both, true), shown), "in the pattern of one of two instances of {name}");
    }
    // A Repeater's boundary is not painted. Only a clipped Repeater keeps the boundary's mask.
    let mut masked = square();
    masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(distorted_repeater(900), true)));
    for clipped in [false, true] {
        let bounded = |boundary: &Node| {
            let mut spec = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(square())], Arc::new(boundary.clone()));
            let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
            grid.clipped = clipped;
            envelope(Node::new(NodeId(895), NodeKind::Repeat(spec)), true)
        };
        assert!(!holds_distorted_repeater(&d, &bounded(&tiled), shown), "in a boundary's pattern, clipped: {clipped}");
        assert_eq!(holds_distorted_repeater(&d, &bounded(&masked), shown), clipped, "in a boundary's mask, clipped: {clipped}");
    }
}

/// A square whose Transform effect makes it twice as wide.
fn widened_square(id: u64) -> Node {
    let mut n = Node::path(NodeId(id), shapes::rectangle(Rect::new(100.0, 100.0, 140.0, 140.0)), Appearance::default_art());
    n.appearance.effects.push(fx("distort.transform", json!({"scaleH": 200})));
    n
}

fn is_live(d: &Document, id: u64) -> bool {
    vectorcraft_doc::live::is_live(d.node(NodeId(id)).unwrap())
}

/// An envelope and a Repeat of art with an effect become groups of the art they draw. An allowance
/// that does not hold that art leaves them live around their baked contents, and one whose contents
/// have nothing to bake stays as it is.
#[test]
fn live_objects_with_effects_in_them_bake_to_their_art_within_the_allowance() {
    for (id, make) in [(870, (|n| envelope(n, false)) as fn(Node) -> Node), (800, grid)] {
        let d = doc_with(make(widened_square(900)));
        let out = bake_document(&d).unwrap();
        assert!(!is_live(&out, id), "{id}");
        assert!(!needs_bake(out.node(NodeId(id)).unwrap()), "{id}: no effect is left to apply");
        let kept = with_repeater_allowance(0, || bake_document(&d)).unwrap();
        assert!(is_live(&kept, id), "{id}: the art does not fit");
        let content = &kept.node(NodeId(id)).unwrap().children().unwrap()[0];
        assert!((content.geometric_bounds().unwrap().width() - 80.0).abs() < 1e-6, "{id}: its contents are baked");
        let mut plain = widened_square(900);
        plain.appearance.effects.clear();
        let mut d = doc_with(make(plain));
        d.insert(d.default_layer(), 1, widened_square(901)).unwrap();
        assert!(is_live(&bake_document(&d).unwrap(), id), "{id}: nothing in it has an effect");
    }
}

/// The live objects that one bake expands share the allowance: with room for one, the second stays live.
#[test]
fn expanded_live_objects_share_the_allowance() {
    let repeat = |id| Node { id: NodeId(id), ..grid(widened_square(id + 1)) };
    let mut d = doc_with(repeat(900));
    d.insert(d.default_layer(), 1, repeat(910)).unwrap();
    let budget = RepeaterBudget::enter();
    let before = REPEATER_LEFT.with(std::cell::Cell::get).unwrap();
    assert!(bake_object(&mut d.clone(), &repeat(900)).is_some());
    let cost = before - REPEATER_LEFT.with(std::cell::Cell::get).unwrap();
    assert!(cost > 0);
    REPEATER_LEFT.with(|c| c.set(Some(cost)));
    let out = bake(&d, None).unwrap();
    assert_eq!([900, 910].map(|id| is_live(&out, id)), [false, true]);
    drop(budget);
}

/// An envelope of an instance whose symbol's art has an effect, when an export places it, is baked as
/// the canvas draws it. An envelope measures an instance as the 20 pt square around its symbol's
/// origin, so for art that fills this square it is also baked as the envelope of that art is.
#[test]
fn an_envelope_places_a_symbols_art_before_its_effects_bake() {
    let mut art = Node::path(NodeId(900), shapes::rectangle(Rect::new(-10.0, -10.0, 10.0, 10.0)), Appearance::default_art());
    art.appearance.effects.push(fx("distort.transform", json!({"scaleH": 200})));
    let plain = doc_with(envelope(art.clone(), false));
    let mut placed = doc_with(envelope(shows("Wide"), false));
    placed.symbols.push(symbol("Wide", art));
    let exported = |d: &Document| {
        let baked = bake_document_placing_symbols(d, true, WrittenLayers::default()).unwrap();
        assert!(!is_live(&baked, 870));
        bounds(&baked, 870)
    };
    let canvas = crate::expanded_live_group_for_drawing(Some(&placed), placed.node(NodeId(870)).unwrap()).geometric_bounds().unwrap();
    let (instance, art) = (exported(&placed), exported(&plain));
    assert!(near_rect(instance, canvas), "{instance:?}, not {canvas:?} as on the canvas");
    assert!(near_rect(instance, art), "{instance:?}, not {art:?} as the art itself");
}

/// A stretched instance of a symbol with 9-slice guides, in an envelope or with an effect of its own,
/// becomes clipped cells for a writer that clips, and art without clips for one that does not.
#[test]
fn reshaped_9_sliced_art_is_placed_as_the_writer_draws_it() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let sliced = |effects: Vec<Effect>| {
        let kind = NodeKind::SymbolInstance { symbol: "Wide".into(), xf: Affine::new([3.0, 0.0, 0.0, 1.0, 0.0, 0.0]) };
        let mut n = Node::new(NodeId(850), kind);
        n.appearance.effects = effects;
        n
    };
    let offset = fx("path.offsetPath", json!({"offset": 5.0}));
    for (what, n) in [("in an envelope", envelope(sliced(vec![]), false)), ("with an effect", sliced(vec![offset]))] {
        let mut d = doc_with(n);
        let mut art = widened_square(900);
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
        art.appearance.set_fill(Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops)))));
        d.symbols.push(symbol("Wide", art));
        d.set_symbol_nine_slice("Wide", Some(Default::default()));
        let clipped = [true, false].map(|clips| {
            let out = bake_document_placing_symbols(&d, clips, WrittenLayers::default()).unwrap();
            let (mut clipped, mut live) = (false, false);
            out.layers[0].walk(&mut |n| {
                clipped |= n.clips();
                live |= matches!(n.kind, NodeKind::Envelope { .. } | NodeKind::SymbolInstance { .. });
            });
            (clipped, live)
        });
        assert_eq!(clipped, [(true, false), (false, false)], "{what}");
    }
}

/// An envelope and a Repeat of art with only a color adjustment stay live around the adjusted art.
/// Around an instance whose symbol's art has one, they become their art in an export that places
/// that art, since they measure the instance as the symbol's square and not as the placed art.
#[test]
fn live_objects_with_only_color_adjustments_in_them_stay_live() {
    for (id, make) in [(870, (|n| envelope(n, false)) as fn(Node) -> Node), (800, grid)] {
        let mut n = widened_square(900);
        n.appearance.effects = vec![fx("adjust.brightnessContrast", json!({"brightness": 40}))];
        let d = doc_with(make(n.clone()));
        assert!(needs_bake(&d.layers[0]), "{id}: the adjustment is baked");
        assert!(is_live(&bake_document(&d).unwrap(), id), "{id}");

        let mut d = doc_with(make(shows("Lighter")));
        d.symbols.push(symbol("Lighter", n));
        let out = bake_document_placing_symbols(&d, true, WrittenLayers::default()).unwrap();
        assert!(!is_live(&out, id), "{id}: an instance in it");
    }
}

/// [`keeping_spot_blends`] leaves a blend live when a key has a spot color that the next one does
/// not have. A blend of process colors becomes its art, however many paints each key has.
#[test]
fn only_blends_of_spot_colors_are_kept_live() {
    let black = || Paint::solid(Color::BLACK);
    let blend = |fill: Paint, stroke: Paint| {
        let mut key = widened_square(901);
        key.appearance = Appearance::basic(black(), stroke, 2.0).into();
        let mut first = widened_square(900);
        first.appearance.set_fill(fill);
        first.appearance.set_stroke(Paint::None);
        let children = vec![Arc::new(first), Arc::new(key)];
        doc_with(Node::new(NodeId(810), NodeKind::Blend { children, spec: Default::default() }))
    };
    let registration = Paint::Solid { color: Color::BLACK, swatch: Some(vectorcraft_doc::color::swatch::REGISTRATION.into()), tint: 1.0 };
    for (what, fill, stroke, kept) in [
        ("one paint each", black(), Paint::None, false),
        ("one paint and two", black(), black(), false),
        ("a spot color and a process color", registration.clone(), Paint::None, true),
        ("a spot color and two process colors", registration, black(), true),
    ] {
        let out = keeping_spot_blends(|| bake_document(&blend(fill, stroke))).unwrap();
        assert_eq!(is_live(&out, 810), kept, "{what}");
    }
}

/// The text wrap options of a live object stay on the art it bakes to.
#[test]
fn a_baked_live_object_keeps_its_text_wrap_options() {
    let wrap = Some(vectorcraft_doc::TextWrap { offset: 6.0, invert: true });
    let mut n = envelope(widened_square(900), false);
    n.extras_mut().wrap = wrap;
    let out = bake_document(&doc_with(n)).unwrap();
    assert!(!is_live(&out, 870));
    assert_eq!(out.node(NodeId(870)).unwrap().extras().wrap, wrap);
}

/// An envelope of art with an effect that is a clipping path becomes one path of the region it clips
/// to on the canvas, not the group of its art. A blend of art with only color adjustments, which leave
/// the region as it is, stays live there, with its contents baked.
#[test]
fn a_live_object_that_clips_is_not_baked_to_its_art() {
    let clipping = |clip: Node| {
        let art = Node::path(NodeId(950), shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 300.0)), Appearance::default_art());
        let out = bake_document(&doc_with(Node::new(NodeId(940), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true })));
        out.unwrap().node(NodeId(940)).unwrap().children().unwrap()[0].clone()
    };
    let live = envelope(widened_square(900), false);
    let region = clipping(live.clone());
    assert!(region.path_data().is_some(), "{}", region.kind_label());
    let canvas = clip_region_path(&live).unwrap().geometric_bounds().unwrap();
    assert!(near_rect(region.geometric_bounds().unwrap(), canvas));

    let adjusted = |id| {
        let mut n = widened_square(id);
        n.appearance.effects = vec![fx("adjust.brightnessContrast", json!({"brightness": 40}))];
        Arc::new(n)
    };
    let blend = Node::new(NodeId(810), NodeKind::Blend { children: vec![adjusted(900), adjusted(901)], spec: Default::default() });
    let kept = clipping(blend);
    assert!(matches!(kept.kind, NodeKind::Blend { .. }), "{}", kept.kind_label());
    assert!(!needs_bake(&kept), "its contents are baked");
}

/// A member of an Intertwine object that bakes to other art keeps the areas where it is drawn over
/// the other members.
#[test]
fn a_baked_member_keeps_its_intertwine_areas() {
    let areas = [Rect::new(110.0, 110.0, 120.0, 120.0), Rect::new(120.0, 120.0, 130.0, 130.0)].map(shapes::rectangle);
    for (id, mut member) in [(870, envelope(widened_square(900), false)), (900, distorted_repeater(900))] {
        member.extras_mut().intertwine = Some(Box::new(areas[0].clone()));
        member.extras_mut().intertwine_tiers = vec![areas[1].clone()];
        let other = Node::path(NodeId(950), shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 300.0)), Appearance::default_art());
        let n = Node::new(NodeId(940), NodeKind::Intertwine { children: vec![Arc::new(other), Arc::new(member)] });
        let out = bake_document(&doc_with(n)).unwrap();
        assert!(!is_live(&out, id), "{id}");
        let extras = out.node(NodeId(id)).unwrap().extras();
        assert_eq!((extras.intertwine.as_deref(), &extras.intertwine_tiers[..]), (Some(&areas[0]), &areas[1..]), "{id}");
    }
}

/// After a bake of a distorted Repeater panics, the next one on the thread is charged again.
#[test]
fn a_panic_in_a_distorted_repeater_leaves_the_next_one_charged() {
    let caught = std::panic::catch_unwind(|| charged_to_repeaters(NodeId(900), |_| panic!("a panic in the bake")));
    assert!(caught.is_err());
    assert!(!IN_REPEATER.with(std::cell::Cell::get));
    assert_eq!(REPEATER_SOURCE.get(), NodeId(0));
    assert_eq!(REPEATER_LEFT.with(std::cell::Cell::get), None);
}

/// A hidden distorted Repeater that the export leaves out takes nothing from the objects the
/// shown ones may generate, also in a document without symbols.
#[test]
fn distorted_repeaters_left_out_of_an_export_cost_nothing() {
    let repeater = |id: u64, visible: bool| Node { visible, ..distorted_repeater(id) };
    let live = |d: &Document, id| matches!(d.node(NodeId(id)).unwrap().kind, NodeKind::Repeat(_));
    let mut d = doc_with(repeater(900, false));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 1, repeater(910, true)).unwrap();
    // What one of them generates, as an export that writes only the second one counts it.
    let budget = RepeaterBudget::enter();
    let before = REPEATER_LEFT.with(std::cell::Cell::get).unwrap();
    assert!(bake_object(&mut d.clone(), &repeater(910, true)).is_some());
    let cost = before - REPEATER_LEFT.with(std::cell::Cell::get).unwrap();
    assert!(cost > 0);
    for (layers, baked) in [(WrittenLayers::default(), 910), (WrittenLayers { hidden_objects: true, ..WrittenLayers::default() }, 900)] {
        REPEATER_LEFT.with(|c| c.set(Some(cost)));
        let out = bake(&d, Some((true, u64::MAX, layers))).unwrap();
        for id in [900, 910] {
            assert_eq!(live(&out, id), id != baked, "{layers:?}: {id}");
        }
    }
    drop(budget);
}

/// Copies that get new IDs for the sampled symbols in their masks keep the IDs of the other mask
/// art, which seed its random Transform effects.
#[test]
fn fresh_ids_renumber_only_listed_mask_art() {
    let mut d = Document::new(100.0, 100.0);
    let mut random = Node::path(NodeId(9020), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::default_art());
    random.appearance.effects.push(fx("distort.transform", json!({ "random": true, "moveH": 4.0 })));
    let sampled = std::collections::HashSet::from([NodeId(9040)]);
    let mut seen = std::collections::HashSet::new();
    let mut renamed = vec![];
    let mut copies = vec![];
    for _ in 0..2 {
        for (id, art) in [(9010, random.clone()), (9030, instance(9040, "S", Affine::IDENTITY))] {
            let mut copy = masked_square(id, art, false);
            fresh_ids_with(&mut d, &mut copy, &mut seen, Some(&sampled), &mut |old, new| renamed.push((old, new)));
            copies.push(copy);
        }
    }
    let mask_id = |n: &Node| n.extras().mask.as_ref().map(|m| m.art.id);
    assert_eq!(mask_id(&copies[2]), Some(NodeId(9020)), "the random mask art keeps the ID that seeds it");
    assert_ne!(copies[2].id, NodeId(9010), "the repeated masked object gets a new ID");
    let instance_id = mask_id(&copies[3]).unwrap_or_else(|| panic!("the copy keeps its mask"));
    assert_ne!(instance_id, NodeId(9040), "the repeated sampled symbol in a mask gets a new ID");
    assert!(renamed.contains(&(NodeId(9040), instance_id)), "{renamed:?}");
    assert!(!renamed.iter().any(|(old, _)| *old == NodeId(9020)), "{renamed:?}");
}

/// The copies that the effect of a symbol instance, or of a group it is in, makes of the symbol's art
/// are baked while all of them together fit in the limit. Those of the instance's own effect aren't
/// among the anchors given back, as a writer counts that art as it writes it.
#[test]
fn copies_of_symbol_instances_stay_within_the_anchor_limit() {
    // GUARDS: each instance baked with as many copies as an effect makes, however many there were.
    for grouped in [false, true] {
        let doc_of = |instances: u64| {
            let mut d = Document::new(400.0, 400.0);
            d.raise_next_id(10_000);
            let art = Node::path(NodeId(900), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
            add_symbol(&mut d, "Mark", art);
            let layer = d.layers[0].id;
            for i in 0..instances {
                let mut n = instance(100 + i, "Mark", craft_geom::Affine::IDENTITY);
                if grouped {
                    n.appearance.effects.push(fx("distort.transform", json!({"moveV": 5.0})));
                    n = Node::group(NodeId(200 + i), vec![Arc::new(n)]);
                }
                n.appearance.effects.push(fx("distort.transform", json!({"moveH": 20.0, "copies": 3})));
                d.insert(Some(layer), usize::MAX, n).unwrap();
            }
            d
        };
        let baked = |instances: u64, limit: usize| {
            let (baked, copies) = with_copied_anchor_limit(limit, || bake_document(&doc_of(instances)).unwrap());
            let none = HashSet::new();
            let anchors: usize = baked.layers.iter().map(|l| vectorcraft_doc::live::drawn_anchors(l, &none)).sum();
            if !grouped {
                assert_eq!(copies.anchors, 0, "{instances} instances with room for {limit}");
            }
            (anchors, copies.left_out)
        };
        let (whole, left_out) = baked(1, usize::MAX);
        assert!(!left_out, "in groups {grouped}");
        let (plain, left_out) = baked(1, 0);
        assert!(left_out && plain > 0 && whole > plain, "in groups {grouped}: {whole} anchors, {plain} without copies");
        let room = whole - plain;
        assert_eq!(baked(3, 3 * room), (3 * whole, false), "in groups {grouped}");
        assert_eq!(baked(3, room), (whole + 2 * plain, true), "in groups {grouped}");
    }
}

/// The copies in the opacity mask of a path that needs no baking itself stay within the limit.
#[test]
fn copies_in_the_mask_of_a_plain_path_stay_within_the_anchor_limit() {
    let mut masking = instance(901, "Mark", craft_geom::Affine::IDENTITY);
    masking.appearance.effects.push(fx("distort.transform", json!({"moveH": 20.0, "copies": 3})));
    let mut d = doc_with(masked_square(900, masking, false));
    let mut art = Node::path(NodeId(910), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    art.appearance.effects.push(fx("distort.transform", json!({"moveV": 5.0})));
    add_symbol(&mut d, "Mark", art);
    let baked = |limit: usize| {
        let (baked, copies) = with_copied_anchor_limit(limit, || bake_document_placing_symbols(&d, true, ALL).unwrap());
        (vectorcraft_doc::live::drawn_anchors(baked.node(NodeId(900)).unwrap(), &HashSet::new()), copies.left_out)
    };
    // The path has 4 anchors, and so does each of the 4 squares in its mask.
    assert_eq!(baked(usize::MAX), (20, false));
    assert_eq!(baked(12), (20, false));
    // GUARDS: these copies were made without being counted.
    assert_eq!(baked(11), (8, true));
}

/// A path that Simplify takes alone, and not with a copy of it, reports the incomplete effect when the
/// copy is kept, and not when the path is baked without it.
#[test]
fn only_the_form_kept_with_or_without_copies_reports_an_incomplete_effect() {
    let points: Vec<Point> = (0..crate::addons::path::MAX_SIMPLIFY_ANCHORS * 3 / 5).map(|i| Point::new(i as f64, 0.0)).collect();
    let line = craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, false));
    let mut n = Node::path(NodeId(100), line, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
    n.appearance.effects = vec![fx("distort.transform", json!({"moveV": 20.0, "copies": 1})), fx(crate::addons::path::SIMPLIFY, json!({}))];
    let d = doc_with(n);
    for (limit, left_out) in [(usize::MAX, false), (points.len() / 2, true)] {
        let ((_, copies), incomplete) = crate::noting_incomplete_effects(|| with_copied_anchor_limit(limit, || bake_document(&d)));
        assert_eq!((copies.left_out, incomplete), (left_out, !left_out), "room for {limit}");
    }
}

/// An incomplete effect is reported when the anchor limit drops the copies, or when a Transform
/// cannot make its first copy within the geometry reach limit.
#[test]
fn incomplete_effects_are_reported_when_no_copies_are_kept() {
    let reach = crate::distort::MAX_REACH;
    let cases = [(0.0, 1, true), (reach - 15.0, usize::MAX, false)];
    for (x, limit, left_out) in cases {
        let path = shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0));
        let mut n = Node::path(NodeId(100), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        n.appearance.effects.push(fx("distort.transform", json!({"moveH": 20.0, "copies": 1})));
        if left_out {
            n.appearance.effects.push(fx("plugin.test.effects.absent", json!({})));
        }
        let d = doc_with(n);
        let ((_, copies), incomplete) = crate::noting_incomplete_effects(|| with_copied_anchor_limit(limit, || bake_document(&d)));
        assert_eq!((copies.anchors, copies.left_out, incomplete), (0, left_out, true), "room for {limit}");
    }
}

/// A group whose copies don't fit is baked without those of its type too, and with them when they do.
#[test]
fn type_in_a_group_is_copied_only_with_the_rest_of_the_group() {
    if skip_without_craft_fonts() {
        return;
    }
    let d = doc_with(type_group(vec![fx("distort.transform", json!({"moveH": 200.0, "copies": 2}))]));
    let baked = |limit: usize| {
        let (baked, copies) = with_copied_anchor_limit(limit, || bake_document(&d).unwrap());
        (type_origins(&baked).len(), copies)
    };
    let (labels, copies) = baked(usize::MAX);
    assert!(labels == 3 && copies.anchors > 0 && !copies.left_out, "{labels} labels, {copies:?}");
    // GUARDS: a group baked without the copies of its paths kept those of its type.
    assert_eq!(baked(copies.anchors), (3, copies));
    assert_eq!(baked(copies.anchors - 1), (1, BakedCopies { left_out: true, ..Default::default() }));
}

/// Type copied with crop marks around each copy, or around all of them, stays type with room for what
/// its copies hold as type. Without that room, the marks go around the original alone.
#[test]
fn copied_type_with_crop_marks_takes_the_room_of_type() {
    if skip_without_craft_fonts() {
        return;
    }
    let copying = || fx("distort.transform", json!({"moveV": 200, "copies": 1}));
    let marks = || fx("cropMarks", json!({}));
    let own = |effects: Vec<Effect>| {
        let mut n = type_node(50);
        n.appearance.effects = effects;
        n
    };
    for (case, n, sets) in [
        ("type, marks on each copy", own(vec![marks(), copying()]), 2),
        ("type, marks around the copies", own(vec![copying(), marks()]), 1),
        ("a group, marks on each copy", type_group(vec![marks(), copying()]), 2),
        ("a group, marks around the copies", type_group(vec![copying(), marks()]), 1),
    ] {
        let d = doc_with(n);
        // How many labels are type, the heights of the sets of marks, and the copies.
        let baked = |limit: usize| {
            let (baked, copies) = with_copied_anchor_limit(limit, || bake_document(&d).unwrap());
            let mut heights = vec![];
            baked.walk(|m| {
                if m.name.as_deref() == Some(vectorcraft_doc::marks::TrimMarks::GROUP_NAME) {
                    heights.extend(m.geometric_bounds().map(|b| b.height()));
                }
            });
            (type_origins(&baked).len(), heights, copies)
        };
        let (labels, heights, copies) = baked(usize::MAX);
        assert_eq!((labels, heights.len(), copies.left_out), (2, sets, false), "{case}");
        assert_eq!(heights.iter().all(|h| *h > 200.0), sets == 1, "{case}: {heights:?}");
        // GUARDS: the outlines measured to place the marks were counted, and the copies left out.
        assert_eq!(baked(copies.anchors), (labels, heights, copies), "{case}");
        if let Some(less) = copies.anchors.checked_sub(1) {
            let (labels, heights, copies) = baked(less);
            assert_eq!((labels, heights.len(), copies.left_out), (1, 1, true), "{case}");
            assert!(heights.iter().all(|h| *h < 200.0), "{case}: {heights:?}");
        }
    }
    // With stackOrder "above", the original comes first, so dropping copies must keep the original's marks.
    let single_marks_y0 = |order: &str| {
        let copying_order = fx("distort.transform", json!({"moveV": 200, "copies": 1, "stackOrder": order}));
        let d = doc_with(own(vec![marks(), copying_order]));
        let (_, copies) = with_copied_anchor_limit(usize::MAX, || bake_document(&d).unwrap());
        let less = copies.anchors.checked_sub(1).expect("copies take anchors");
        let (baked, out) = with_copied_anchor_limit(less, || bake_document(&d).unwrap());
        assert_eq!((type_origins(&baked).len(), out.left_out), (1, true), "{order}");
        let mut ys = vec![];
        baked.walk(|m| {
            if m.name.as_deref() == Some(vectorcraft_doc::marks::TrimMarks::GROUP_NAME) {
                ys.extend(m.geometric_bounds().map(|b| b.y0));
            }
        });
        assert_eq!(ys.len(), 1, "{order}: {ys:?}");
        ys[0]
    };
    assert_eq!(single_marks_y0("above"), single_marks_y0("below"), "marks stay on the original for above");
    // Marks that meet: the outlines of the original are no copy, and it is outlined without copies too.
    let meeting = fx("distort.transform", json!({"moveV": 50, "copies": 1}));
    let d = doc_with(own(vec![marks(), meeting]));
    let baked = |limit: usize| with_copied_anchor_limit(limit, || bake_document(&d).unwrap());
    let anchors = |d: &Document| {
        let held = |n: &Node| crate::written_anchors(d, n, &HashSet::new(), usize::MAX);
        d.layers.iter().map(|l| held(l)).sum::<usize>()
    };
    let (whole, copies) = baked(usize::MAX);
    assert_eq!((type_origins(&whole).len(), anchors(&whole)), (0, 2 * copies.anchors), "half of the art is the copy");
    assert_eq!(baked(copies.anchors).1, copies);
}

/// Each fill and stroke of a group's own that paints counts the anchors of the group's members again,
/// as a writer makes art of it; a hidden one doesn't.
#[test]
fn a_groups_own_paint_counts_towards_the_anchors_written() {
    let square = |id| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::default_art()));
    let mut group = Node::group(NodeId(70), vec![square(71), square(72)]);
    let written = |n: &Node| crate::written_anchors(&doc_with(n.clone()), n, &HashSet::new(), usize::MAX);
    assert_eq!(written(&group), 8);
    group.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 1.0).into();
    assert_eq!(written(&group), 24);
    for item in &mut group.appearance.items {
        if let AppearanceItem::Stroke(s) = item {
            s.visible = false;
        }
    }
    assert_eq!(written(&group), 16);
}

/// A gradient of 12 stops that fills a group counts the 10 lines past the second stop once for each of
/// the 3 shapes it paints: two squares and a compound path of two squares.
#[test]
fn a_groups_own_gradient_counts_its_lines_for_each_shape() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let square = |id| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::default_art()));
    let compound = Node::new(NodeId(73), NodeKind::Compound { children: vec![square(74), square(75)], rule: Default::default() });
    let mut group = Node::group(NodeId(70), vec![square(71), square(72), Arc::new(compound)]);
    let stops = (0..12_u8).map(|i| GradientStop::new(f32::from(i) / 11.0, Color::BLACK)).collect();
    let ramp = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    group.appearance = Appearance::basic(ramp, Paint::None, 0.0).into();
    // GUARDS: the lines of a group's gradient counted once, however many paths are painted with it.
    assert_eq!(crate::written_anchors(&doc_with(group.clone()), &group, &HashSet::new(), usize::MAX), 2 * 4 * 4 + 3 * 10);
}

/// A horizontal gradient of 12 stops that fills a group of two vertical lines, one above the other, is
/// written as a color, since the group has no width, and counts no lines. With the lines apart, it counts
/// 10 for each.
#[test]
fn a_groups_own_gradient_counts_no_lines_across_bounds_without_width() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let upright = |id, x, y| Arc::new(Node::path(NodeId(id), shapes::line(Point::new(x, y), Point::new(x, y + 5.0)), Appearance::default_art()));
    let stops = (0..12_u8).map(|i| GradientStop::new(f32::from(i) / 11.0, Color::BLACK)).collect();
    let ramp = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let written = |x: f64| {
        let mut group = Node::group(NodeId(70), vec![upright(71, 3.0, 0.0), upright(72, x, 10.0)]);
        group.appearance = Appearance::basic(ramp.clone(), Paint::None, 0.0).into();
        crate::written_anchors(&doc_with(group.clone()), &group, &HashSet::new(), usize::MAX)
    };
    assert_eq!((written(3.0), written(9.0)), (2 * 2 * 2, 2 * 2 * 2 + 2 * 10));
}

/// A group's own fill and stroke each count the glyph outlines of area or point type. The text
/// bytes and any area frame count once.
#[test]
fn a_groups_own_paint_counts_the_outlines_of_type_for_each_paint() {
    let text = "Café menu";
    let style = CharStyle { size: 24.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let point = TextObject::point(Point::new(20.0, 60.0), text, style);
    let mut area = point.clone();
    area.kind = vectorcraft_doc::text::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 200.0)) };
    for (type_object, frame_anchors) in [(area, 4), (point, 0)] {
        let member = Node::new(NodeId(71), NodeKind::Text(Box::new(type_object)));
        let mut group = Node::group(NodeId(70), vec![Arc::new(member)]);
        group.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::WHITE), 1.0).into();
        let doc = doc_with(group.clone());
        let outlines = crate::group::member_shapes(Some(&doc), &group);
        let anchors: usize = outlines.iter().map(|(path, _)| path.anchor_count()).sum();
        assert!(anchors > 0);
        let written = crate::written_anchors(&doc, &group, &HashSet::new(), usize::MAX);
        // GUARDS: each paint row counts the glyph outlines, and the text bytes and frame count once.
        assert_eq!(written, text.len() + frame_anchors + 2 * anchors);

        let square = Node::path(NodeId(72), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::default_art());
        group.children_mut().unwrap().push(Arc::new(square));
        let doc = doc_with(group.clone());
        let instances = HashSet::from([NodeId(72)]);
        // GUARDS: the group's paint skips the shape of art that replaces an instance.
        assert_eq!(crate::written_anchors(&doc, &group, &instances, usize::MAX), written);
    }
}

/// A group's own gradient counts no lines for type without glyph outlines.
#[test]
fn a_groups_own_gradient_counts_no_lines_for_type_without_outlines() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let point = TextObject::point(Point::new(20.0, 60.0), "  ", CharStyle::default());
    let member = Node::new(NodeId(71), NodeKind::Text(Box::new(point)));
    let mut group = Node::group(NodeId(70), vec![Arc::new(member)]);
    let stops = (0..12_u8).map(|i| GradientStop::new(f32::from(i) / 11.0, Color::BLACK)).collect();
    let ramp = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    group.appearance = Appearance::basic(ramp, Paint::None, 0.0).into();
    // GUARDS: only the two text bytes count for type without glyph outlines.
    assert_eq!(crate::written_anchors(&doc_with(group.clone()), &group, &HashSet::new(), usize::MAX), 2);
}

/// A gradient that repeats across a group counts, for each shape of the group, the runs that cross it.
#[test]
fn a_groups_own_repeating_gradient_counts_the_runs_over_each_shape() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientSpread, GradientStop};

    let rectangle = |id, x0, x1| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x0, 0.0, x1, 4.0)), Appearance::default_art()));
    let mut group = Node::group(NodeId(70), vec![rectangle(71, 0.0, 4.0), rectangle(72, 8.0, 16.0)]);
    for spread in [GradientSpread::Repeat, GradientSpread::Reflect] {
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
        let ramp = Gradient { spread, repeats: 4, ..Gradient::new(GradientKind::Linear, stops) };
        let ramp = Paint::Gradient(Box::new(GradientPaint::new(ramp)));
        // A fill fits to x = 0 through 16, so the two shapes paint one and two runs.
        group.appearance = Appearance::basic(ramp.clone(), Paint::None, 0.0).into();
        assert_eq!(crate::written_anchors(&doc_with(group.clone()), &group, &HashSet::new(), usize::MAX), 18);
        // The stroke fits to x = -2 through 18. Its two painted boxes cross two and three runs.
        group.appearance = Appearance::basic(Paint::None, ramp, 4.0).into();
        assert_eq!(crate::written_anchors(&doc_with(group.clone()), &group, &HashSet::new(), usize::MAX), 22);
    }
}

/// A group's own fill paints the shapes of its members alone. A mask on a member, the fill of a group
/// among the members, the art that a clip group cuts and a hidden member count once.
#[test]
fn a_groups_own_paint_counts_only_the_shapes_it_paints() {
    let square = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::default_art());
    let filled = |id, members: Vec<Node>| {
        let mut group = Node::group(NodeId(id), members.into_iter().map(Arc::new).collect());
        group.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
        group
    };
    let clip = Node::new(NodeId(80), NodeKind::Group { children: vec![Arc::new(square(81)), Arc::new(square(82))], clip: true });
    let hidden = Node { visible: false, ..square(83) };
    // GUARDS: each fill counted everything among the members again.
    for (what, member, want) in [
        ("a mask", masked_square(71, square(72), false), 4 + 4 + 4),
        ("a filled group", filled(73, vec![square(74)]), 4 + 4 + 4),
        ("a clip group", clip, 4 + 4 + 4),
        ("a hidden square", hidden, 4),
    ] {
        let group = filled(70, vec![member]);
        assert_eq!(crate::written_anchors(&doc_with(group.clone()), &group, &HashSet::new(), usize::MAX), want, "{what}");
    }
}

/// A linear gradient of 12 black stops, which counts 10 lines.
fn twelve_stops() -> Paint {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let stops = (0..12_u8).map(|i| GradientStop::new(f32::from(i) / 11.0, Color::BLACK)).collect();
    Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))))
}

/// A group's own gradient paints a clipping path made of two squares as one region, and paint separated
/// from a clipping path not at all.
#[test]
fn a_groups_own_gradient_counts_the_regions_it_paints() {
    let square = |id| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::default_art()));
    let clipping = |id, clip| Arc::new(Node::new(NodeId(id), NodeKind::Group { children: vec![clip], clip: true }));
    let filled = |members| {
        let mut group = Node::group(NodeId(70), members);
        group.appearance = Appearance::basic(twelve_stops(), Paint::None, 0.0).into();
        group
    };
    let written = |n: &Node| crate::written_anchors(&doc_with(n.clone()), n, &HashSet::new(), usize::MAX);
    let apart = Node::path(NodeId(74), shapes::rectangle(Rect::new(10.0, 0.0, 15.0, 5.0)), Appearance::default_art());
    let two = Arc::new(Node::group(NodeId(72), vec![square(73), Arc::new(apart)]));
    // GUARDS: the lines counted once for each square of the clipping path.
    assert_eq!(written(&filled(vec![clipping(71, two)])), 8 + 8 + 10);
    let mut separated = filled(vec![clipping(71, square(72)), square(73)]);
    separated.extras_mut().clip_paint_bounds = Some(Box::new(vectorcraft_doc::ClipPaintBounds { clip: NodeId(71), paint: vec![NodeId(73)] }));
    // GUARDS: the separated square counted as a shape that the group paints.
    assert_eq!(written(&separated), 8 + 4 + 10);
}

/// Art in place of a symbol instance adds no lines to a group's repeating gradient, and in a compound
/// path its opacity mask still counts.
#[test]
fn art_in_place_of_an_instance_leaves_the_other_counts_alone() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientSpread, GradientStop};
    let instances = HashSet::from([NodeId(72)]);
    let rectangle = |id, x0, x1| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x0, 0.0, x1, 4.0)), Appearance::default_art()));
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let ramp = Gradient { spread: GradientSpread::Repeat, repeats: 4, ..Gradient::new(GradientKind::Linear, stops) };
    // The second rectangle, which two runs cross, lies alone in the group or in a group of its own.
    for nested in [false, true] {
        let second = rectangle(72, 8.0, 16.0);
        let second = if nested { Arc::new(Node::group(NodeId(73), vec![second])) } else { second };
        let mut group = Node::group(NodeId(70), vec![rectangle(71, 0.0, 4.0), second]);
        group.appearance = Appearance::basic(Paint::Gradient(Box::new(GradientPaint::new(ramp.clone()))), Paint::None, 0.0).into();
        // GUARDS: the lines of the runs over the second rectangle were counted.
        assert_eq!(crate::written_anchors(&doc_with(group.clone()), &group, &instances, usize::MAX), 4 + 4, "nested {nested}");
    }

    let mask = Node::path(NodeId(75), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::default_art());
    let mut member = masked_square(72, mask, false);
    member.appearance = Appearance::basic(twelve_stops(), Paint::None, 0.0).into();
    let compound = Node::new(NodeId(74), NodeKind::Compound { children: vec![Arc::new(member)], rule: Default::default() });
    // GUARDS: the 10 lines of the member, which weren't counted, were taken off its mask's 4 anchors.
    assert_eq!(crate::written_anchors(&doc_with(compound.clone()), &compound, &instances, usize::MAX), 4);
    assert_eq!(vectorcraft_doc::live::drawn_anchors(&compound, &instances), 4);
}

/// An object baked both with and without its copies takes the room for the symbols placed in its mask
/// once, for the form that is kept.
#[test]
fn symbols_placed_in_a_discarded_form_take_no_room() {
    let copied = |id: u64| {
        let mut n = masked_square(id, instance(id + 1, "Mark", craft_geom::Affine::IDENTITY), false);
        n.appearance.effects.push(fx("distort.transform", json!({"moveH": 20.0, "copies": 3})));
        n
    };
    let mut d = doc_with(copied(900));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 1, copied(910)).unwrap();
    let mut art = Node::path(NodeId(920), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    art.appearance.effects.push(fx("distort.transform", json!({"moveV": 5.0})));
    add_symbol(&mut d, "Mark", art);
    // Whether every instance is placed when the placed art may hold `most` objects.
    let all_placed = |most: u64| {
        let out = bake(&d, Some((true, most, ALL))).unwrap();
        let mut left = 0;
        for l in &out.layers {
            vectorcraft_doc::swatches::walk_with_masks(l, &mut |n| left += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. })));
        }
        left == 0
    };
    let least = |placed: &dyn Fn(u64) -> bool| (0..200).find(|most| placed(*most)).unwrap_or_else(|| panic!("all instances fit in 200 objects"));
    let whole = least(&all_placed);
    assert!(whole > 0);
    // GUARDS: the form that was baked only to count the copies took room as well.
    assert!(with_copied_anchor_limit(usize::MAX, || all_placed(whole)).0, "with copies");
    let plain = least(&|most| vectorcraft_doc::live::without_copies(|| all_placed(most)));
    let (placed, copies) = with_copied_anchor_limit(0, || all_placed(plain));
    assert!(copies.left_out);
    assert!(placed, "without copies");
}

/// The Transform effects of a group's members share the room for copies: past it, no more copies are
/// made. With just the room that their copies need, all of them are made.
#[test]
fn the_effects_in_a_group_share_the_room_for_copies() {
    const MEMBERS: u64 = 40;
    let member = |i: u64| {
        let square = Rect::from_origin_size((0.0, 20.0 * i as f64), (10.0, 10.0));
        let mut n = Node::path(NodeId(100 + i), shapes::rectangle(square), Appearance::default_art());
        n.appearance.effects.push(fx("distort.transform", json!({"moveH": 20.0, "copies": 3})));
        Arc::new(n)
    };
    let mut group = Node::group(NodeId(90), (0..MEMBERS).map(member).collect());
    group.appearance.effects.push(fx("path.offsetPath", json!({"offset": 1.0})));
    let d = doc_with(group);
    let baked = |limit: usize| {
        crate::distort::COPIES_MADE.set(0);
        let copies = with_copied_anchor_limit(limit, || bake_document(&d).unwrap()).1;
        (copies, crate::distort::COPIES_MADE.get() as u64)
    };
    let (copies, made) = baked(usize::MAX);
    assert!(copies.anchors > 0 && !copies.left_out && made >= 3 * MEMBERS, "{copies:?}, {made} copies made");
    assert_eq!(baked(copies.anchors).0, copies);
    // GUARDS: with room for the copies of one square, those of every square were made first.
    let (copies, made) = baked(12);
    assert_eq!(copies, BakedCopies { left_out: true, ..Default::default() });
    assert!(made < 3 * MEMBERS, "{made} copies made");
}

/// Copies that Pathfinder unites into one stay when that one fits, though little is left of the limit
/// and the copies that it is made from hold more.
#[test]
fn copies_that_are_united_need_room_only_for_the_result() {
    const MEMBERS: u64 = 40;
    let copied = |id: u64, y: f64, copies: usize| {
        let square = Rect::from_origin_size((0.0, y), (10.0, 10.0));
        let mut n = Node::path(NodeId(id), shapes::rectangle(square), Appearance::default_art());
        n.appearance.effects.push(fx("distort.transform", json!({"moveH": 20.0, "copies": copies})));
        n
    };
    let mut d = doc_with(copied(80, 100.0, 200));
    let mut united = Node::group(NodeId(90), (0..MEMBERS).map(|i| Arc::new(copied(100 + i, 0.0, 1))).collect());
    united.appearance.effects.push(fx("pathfinder.add", json!({})));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 1, united).unwrap();
    let baked = |limit: usize| with_copied_anchor_limit(limit, || bake_document(&d).unwrap()).1;
    let copies = baked(usize::MAX);
    // 800 anchors in the copies of the first square, and those of the one copy of the united ones.
    assert!((801..810).contains(&copies.anchors) && !copies.left_out, "{copies:?}");
    assert_eq!(baked(copies.anchors), copies);
}

/// An object is baked with and without its copies in the document itself.
#[test]
fn counting_copies_does_not_copy_the_document() {
    let mut n = Node::path(NodeId(70), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    n.appearance.effects.push(fx("distort.transform", json!({"moveH": 20.0, "copies": 3})));
    let mut d = doc_with(n.clone());
    let holders = std::cell::RefCell::new(vec![]);
    let (_, copies) = with_copied_anchor_limit(usize::MAX, || {
        copies::counted(&mut d, &n, |d| {
            holders.borrow_mut().push(Arc::strong_count(&d.layers[0]));
            bake_node_inner(d, &n)
        })
    });
    assert_eq!(copies, BakedCopies { anchors: 12, ..Default::default() });
    // GUARDS: a copy of the document, with its list of layers, was made for each object.
    assert_eq!(holders.into_inner(), [1, 1]);
}

/// A 2 pt image with id 80, recolored by an adjustment and copied three times, and the file of its key,
/// `picture`.
fn recolored_image_with_copies() -> (Node, vectorcraft_doc::ImageBlob) {
    let picture = vectorcraft_doc::ImageObject {
        key: "picture".into(),
        width: 2,
        height: 2,
        xf: Affine::IDENTITY,
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut n = Node::new(NodeId(80), NodeKind::Image(Box::new(picture)));
    let mask = Node::path(NodeId(81), shapes::rectangle(Rect::new(0.0, 0.0, 2.0, 2.0)), Appearance::default_art());
    n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, false)));
    n.appearance.effects =
        vec![fx("adjust.brightnessContrast", json!({"brightness": 50})), fx("distort.transform", json!({"moveH": 20, "copies": 3}))];
    let mut png = std::io::Cursor::new(vec![]);
    image::RgbImage::from_pixel(2, 2, image::Rgb([90, 120, 60])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    (n, vectorcraft_doc::ImageBlob::new("image/png", png.into_inner()))
}

/// Baked with its copies counted, a document has the art, the images and the next id that it has when
/// only the form that is kept is baked: the other one leaves nothing.
#[test]
fn the_form_that_is_dropped_leaves_nothing_in_the_document() {
    let (n, blob) = recolored_image_with_copies();
    let mut d = doc_with(n);
    d.images.insert("picture".into(), blob);
    for (limit, left_out, alone) in
        [(usize::MAX, false, bake_document(&d).unwrap()), (0, true, vectorcraft_doc::live::without_copies(|| bake_document(&d)).unwrap())]
    {
        let (baked, copies) = with_copied_anchor_limit(limit, || bake_document(&d).unwrap());
        assert_eq!(copies.left_out, left_out, "room for {limit}");
        assert_eq!(baked.images.len(), 2, "room for {limit}: the picture and its recolored copy");
        assert!(baked.images.keys().eq(alone.images.keys()), "room for {limit}");
        assert_eq!((baked.peek_next_id(), &baked.layers), (alone.peek_next_id(), &alone.layers), "room for {limit}");
    }
}

/// Blend steps that give way to the copies in the keys leave nothing: with a recolored image in a key, the
/// document has the art, the images and the next id that it has when the keys alone are baked.
#[test]
fn blend_steps_that_give_way_leave_nothing_in_the_document() {
    let (image, blob) = recolored_image_with_copies();
    let squares = |ids: [u64; 2]| ids.map(|id| Arc::new(wide(blue_square(id, 250.0)))).to_vec();
    let front = Node::group(NodeId(90), vec![Arc::new(image), Arc::new(wide(blue_square(91, 10.0)))]);
    let children = vec![Arc::new(front), Arc::new(Node::group(NodeId(92), squares([93, 94])))];
    let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(5), ..Default::default() };
    let mut d = doc_with(Node::new(NodeId(810), NodeKind::Blend { children, spec: Box::new(spec) }));
    d.images.insert("picture".into(), blob);
    let alone = {
        let _keys = Flag::set(&KEYS_ALONE, true);
        bake_document(&d).unwrap()
    };
    let (_, whole) = with_copied_anchor_limit(usize::MAX, || bake_document(&d).unwrap());
    let limit = whole.anchors - 1;
    let before = blend_steps_left_out();
    let (baked, copies) = with_copied_anchor_limit(limit, || bake_document(&d).unwrap());
    assert_eq!((blend_steps_left_out() - before, copies.left_out, copies.steps_refused), (1, false, limit));
    assert_eq!(baked.images.len(), 2, "the picture and its recolored copy");
    assert!(baked.images.keys().eq(alone.images.keys()));
    assert_eq!((baked.peek_next_id(), &baked.layers), (alone.peek_next_id(), &alone.layers));
}

/// The copies that an effect of the frame of type makes stay within the limit.
#[test]
fn copies_of_the_frame_of_type_stay_within_the_anchor_limit() {
    for on_stroke in [false, true] {
        let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
        t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)) };
        let mut paint = Appearance::default_art();
        let copying = fx("distort.transform", json!({"moveH": 100.0, "copies": 3}));
        if on_stroke {
            for item in &mut paint.items {
                if let AppearanceItem::Stroke(s) = item {
                    s.effects.push(copying.clone());
                }
            }
        } else {
            paint.effects.push(copying);
        }
        t.type_path_paint = Some(Box::new(paint));
        let d = doc_with(Node::new(NodeId(70), NodeKind::Text(Box::new(t))));
        let baked = |limit: usize| with_copied_anchor_limit(limit, || bake_document(&d).unwrap()).1;
        // GUARDS: these copies were made without being counted.
        let copies = baked(usize::MAX);
        assert!(copies.anchors > 0 && !copies.left_out, "on its stroke {on_stroke}: {copies:?}");
        assert_eq!(baked(copies.anchors), copies, "on its stroke {on_stroke}");
        assert_eq!(baked(copies.anchors - 1), BakedCopies { left_out: true, ..Default::default() }, "on its stroke {on_stroke}");
    }
}

/// Each new ID that the pieces of drawn objects in mask art get is reported: those of a path's art, of a
/// symbol instance's art, and of a path's art in the mask of an object in either.
#[test]
fn fresh_ids_report_the_new_ids_of_drawn_pieces_in_masks() {
    let mut d = Document::new(100.0, 100.0);
    d.raise_next_id(10_000);
    let square = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::default_art());
    let drawn = |id, pieces: Vec<Node>, instance| {
        let mut art = Node::group(NodeId(id), pieces.into_iter().map(Arc::new).collect());
        (art.extras_mut().drawn_object, art.extras_mut().drawn_instance) = (true, instance);
        art
    };
    // The piece of a path's art has the ID of its object.
    let path = |id| drawn(id, vec![square(id)], false);
    let of_instance = drawn(9040, vec![square(9041), masked_square(9042, path(9043), false)], true);
    let mask = Node::group(NodeId(9020), vec![Arc::new(path(9030)), Arc::new(masked_square(9035, path(9036), false)), Arc::new(of_instance)]);
    let mut n = masked_square(9010, mask, false);
    let ids = |n: &Node| {
        let mut ids = vec![];
        vectorcraft_doc::swatches::walk_with_masks(n, &mut |c| ids.push(c.id));
        ids
    };
    let before = ids(&n);
    let mut renamed = vec![];
    fresh_ids_with(&mut d, &mut n, &mut HashSet::new(), None, &mut |old, new| renamed.push((old, new)));
    let mut changed: Vec<_> = before.into_iter().zip(ids(&n)).filter(|(old, new)| old != new).collect();
    changed.sort();
    renamed.sort();
    assert_eq!(changed.iter().map(|(old, _)| old.0).collect::<Vec<_>>(), [9030, 9036, 9041, 9042, 9043]);
    assert_eq!(renamed, changed, "each new ID is reported once");
}

/// A clipping path on top keeps its id over the art below it that was made of its paint, which has
/// the same id.
#[test]
fn fresh_ids_keep_the_id_of_a_clipping_path_on_top() {
    let paint = Node::path(NodeId(711), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let mut mask = paint.clone();
    mask.set_clipping_path(true);
    let mut document = doc_with(paint.clone());
    let mut clip = Node::new(NodeId(712), NodeKind::Group { children: vec![Arc::new(paint), Arc::new(mask)], clip: true });
    fresh_ids(&mut document, &mut clip, &mut HashSet::new());
    assert_eq!((clip.clipping_path_index(), clip.clipping_path().unwrap().id), (Some(1), NodeId(711)));
    assert_ne!(clip.children().unwrap()[0].id, NodeId(711));
}

/// An effect copy keeps the geometry exclusion of separated paint inside a plain group under the holder.
#[test]
fn fresh_ids_keep_grouped_clipping_paint_excluded() {
    use vectorcraft_doc::ClipPaintBounds;

    let path = |id, rect| Arc::new(Node::path(NodeId(id), shapes::rectangle(rect), Appearance::default_art()));
    let clip_path = path(710, Rect::new(0.0, 0.0, 10.0, 10.0));
    let clipped_art = path(714, Rect::new(-2.0, -2.0, 12.0, 12.0));
    let clip = Arc::new(Node::new(NodeId(715), NodeKind::Group { children: vec![clip_path, clipped_art], clip: true }));
    let paint = path(711, Rect::new(-8.0, -8.0, 18.0, 18.0));
    let group = Arc::new(Node::group(NodeId(712), vec![paint.clone()]));
    let mut holder = Node::group(NodeId(713), vec![clip.clone(), group]);
    holder.extras_mut().clip_paint_bounds = Some(Box::new(ClipPaintBounds { clip: clip.id, paint: vec![paint.id] }));
    let mut document = doc_with(holder.clone());
    let mut seen = HashSet::new();
    holder.walk(&mut |node| {
        seen.insert(node.id);
    });
    fresh_ids(&mut document, &mut holder, &mut seen);

    let children = holder.children().unwrap();
    let copied_clip = &children[0];
    let copied_group = &children[1];
    let copied_paint = &copied_group.children().unwrap()[0];
    let bounds = holder.clip_paint_bounds().unwrap();
    assert_eq!(bounds.clip, copied_clip.id);
    assert_eq!(bounds.paint, vec![copied_paint.id]);
    assert!(bounds.excludes_node(copied_group));
    assert!(!bounds.excludes_node(copied_clip));
    assert!(!bounds.excludes(paint.id));
}

/// A 10 pt square with a black fill whose Transform effect makes `copies` copies: once it is baked, a
/// group of a compound path with that many members and one.
fn copied_square(id: u64, copies: usize) -> Node {
    copied_square_by(id, copies, 1.0)
}

/// [`copied_square`] with each copy `step` pt to the right of the one before.
fn copied_square_by(id: u64, copies: usize, step: f64) -> Node {
    let mut n = Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
    let effects = vec![fx("distort.transform", json!({"moveH": step, "copies": copies}))];
    n.appearance.items = vec![AppearanceItem::Fill(FillLayer { effects, ..FillLayer::new(Paint::solid(Color::BLACK)) })];
    n
}

/// How many objects a bake that gave `out` made of those of `d`, art it dropped included: each has an id.
fn objects_made(d: &Document, out: &Document) -> usize {
    (out.peek_next_id() - d.peek_next_id()) as usize
}

/// The copies that effects make in the copies of a distorted Repeater or in the steps of a blend count
/// while they are made: one that does not fit stops at what is left, and stays live.
#[test]
fn copies_made_by_effects_in_live_objects_stop_at_the_allowance() {
    const ROOM: usize = 1_000;
    const COPIES: usize = 200;
    let mut repeater = distorted_repeater(900);
    let NodeKind::Repeat(spec) = &mut repeater.kind else { panic!("a Repeater") };
    spec.source[0] = Arc::new(copied_square(901, COPIES));
    let steps = |id: u64, a: Node, b: Node| {
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(5), ..Default::default() };
        Node::new(NodeId(id), NodeKind::Blend { children: vec![Arc::new(a), Arc::new(b)], spec: Box::new(spec) })
    };
    let inner = |id: u64| steps(id, copied_square(id + 1, COPIES), copied_square(id + 2, COPIES));
    let mut plain = repeater.clone();
    let NodeKind::Repeat(spec) = &mut plain.kind else { panic!("a Repeater") };
    let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    (grid.distorted, grid.boundary_distortion) = (false, None);
    // A writer that finds a distorted Repeater live warns of it. Another live object is counted as left
    // out, and a blend and the two in it as blends that lost their steps.
    for (what, n, counted) in
        [("a distorted Repeater", repeater, (0, 0)), ("a Repeater", plain, (1, 0)), ("a blend of blends", steps(900, inner(910), inner(920)), (0, 3))]
    {
        let d = doc_with(n);
        let live = |out: &Document| matches!(out.node(NodeId(900)).unwrap().kind, NodeKind::Repeat(_) | NodeKind::Blend { .. });
        let before = (art_left_out(), blend_steps_left_out());
        let whole = bake(&d, None).unwrap();
        assert!(!live(&whole), "{what}: there is room for all of it");
        assert!(objects_made(&d, &whole) > 5 * ROOM, "{what}: {}", objects_made(&d, &whole));
        assert_eq!((art_left_out(), blend_steps_left_out()), before, "{what}: nothing is left out");
        crate::distort::COPIES_MADE.set(0);
        let short = with_repeater_allowance(ROOM, || bake(&d, None)).unwrap();
        let copies = crate::distort::COPIES_MADE.get();
        assert!(live(&short), "{what} stays live");
        assert_eq!((art_left_out() - before.0, blend_steps_left_out() - before.1), counted, "{what}");
        // Each of the three blends can use the allowance once, as a refused one gives it back. What the
        // object holds is then baked once, outside the allowance: at most four squares.
        assert!(copies < 5 * ROOM, "{what}: the effects stop too, after {copies} copies");
        assert!(objects_made(&d, &short) < 5 * ROOM, "{what}: {}", objects_made(&d, &short));
    }
}

/// A blend or Repeater that does not fit keeps its baked contents only while the copies in them, in all
/// the steps and cells that a writer draws, fit in the limit. Past it the effects stay live, with a
/// warning.
#[test]
fn copies_in_the_steps_of_a_live_object_stop_at_the_limit() {
    let blend = |id: u64, a: Node, b: Node| {
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(5), ..Default::default() };
        Node::new(NodeId(id), NodeKind::Blend { children: vec![Arc::new(a), Arc::new(b)], spec: Box::new(spec) })
    };
    let mut repeater = distorted_repeater(900);
    let NodeKind::Repeat(spec) = &mut repeater.kind else { panic!("a Repeater") };
    spec.source[0] = Arc::new(copied_square(901, 50));
    let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    (grid.distorted, grid.boundary_distortion) = (false, None);
    assert!(spec.instances(None) > 1);
    // The Repeater is counted for its own art that did not fit as well.
    for (what, n, refused) in [("a blend", blend(900, copied_square(901, 50), copied_square(902, 50)), 0), ("a Repeater", repeater, 1)] {
        let d = doc_with(n);
        let baked = |limit: usize| {
            let before = (made::LIMIT.replace(limit), art_left_out());
            let out = with_repeater_allowance(0, || bake(&d, None)).unwrap_or_else(|| d.clone());
            made::LIMIT.set(before.0);
            (out.node(NodeId(900)).unwrap().clone(), art_left_out() - before.1)
        };
        let (whole, lost) = baked(usize::MAX);
        assert!(whole.children().unwrap()[0].count() > 50, "{what}: its copies are baked");
        assert_eq!(lost, refused, "{what}");
        let drawn = drawn_objects(&d, &whole);
        assert!(drawn > whole.count() + 50, "{what}: the steps and cells count");
        assert_eq!(baked(drawn).1, refused, "{what}: all of it fits");
        let (short, lost) = baked(drawn - 1);
        assert_eq!((&short, lost), (d.node(NodeId(900)).unwrap(), refused + 1), "{what}: one object does not fit");
    }
}

/// The masks of the objects in a Repeat are drawn in each cell, and count there toward the limit. Its own
/// mask is drawn once. The steps of a blend have only the masks in a key that they copy. An export that
/// leaves masks out does not count them.
#[test]
fn masks_in_the_steps_of_a_live_object_stop_at_the_limit() {
    const STEPS: usize = 5;
    // A mask is a group of two squares.
    const MASK: usize = 3;
    let square = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let masked = |id, disabled| masked_square(id, Node::group(NodeId(990), vec![Arc::new(square(991)), Arc::new(square(992))]), disabled);
    let blend_to = |a: Node, b: Node| {
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(STEPS as u32), ..Default::default() };
        Node::new(NodeId(900), NodeKind::Blend { children: vec![Arc::new(a), Arc::new(b)], spec: Box::new(spec) })
    };
    let blend = |a: Node| blend_to(a, Node::group(NodeId(910), vec![Arc::new(square(911))]));
    let repeater = |source: Node| {
        let mut n = distorted_repeater(900);
        let NodeKind::Repeat(spec) = &mut n.kind else { panic!("a Repeater") };
        spec.source[0] = Arc::new(source);
        let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        (grid.distorted, grid.boundary_distortion) = (false, None);
        n
    };
    let plain = repeater(square(901));
    let NodeKind::Repeat(spec) = &plain.kind else { panic!("a Repeater") };
    let cells = spec.instances(None);
    assert!(cells > 1);
    let d = doc_with(square(1));
    let more = |masked: Node, plain: Node| drawn_objects(&d, &masked) - drawn_objects(&d, &plain);
    let _restore = place_symbol_s();
    let write_masks = |masks| PLACING.with(|p| p.borrow().as_ref().unwrap().layers.set(WrittenLayers { masks, ..ALL }));
    write_masks(false);
    assert_eq!(more(repeater(masked(901, false)), repeater(square(901))), 0, "an export that leaves masks out");
    write_masks(true);
    assert_eq!(more(repeater(masked(901, false)), repeater(square(901))), cells * MASK, "a mask in each cell");
    assert_eq!(more(repeater(masked(901, true)), repeater(square(901))), 0, "a disabled mask draws nothing");
    let hidden = Node { visible: false, ..masked(901, false) };
    let bare = Node { visible: false, ..square(901) };
    assert_eq!(more(repeater(hidden), repeater(bare.clone())), 0, "the mask of an object that is not written");
    for masks in [false, true] {
        write_masks(masks);
        let written = cells * drawn_objects(&d, &square(901));
        assert_eq!(more(repeater(square(901)), repeater(bare.clone())), written, "an object that is not written, masks {masks}");
    }
    let mut whole = repeater(square(901));
    whole.extras_mut().mask = masked(1, false).extras().mask.clone();
    assert_eq!(more(whole, repeater(square(901))), MASK, "the mask of the Repeater itself");
    let mut bounded = repeater(square(901));
    let NodeKind::Repeat(spec) = &mut bounded.kind else { panic!("a Repeater") };
    let boundary = spec.source.last_mut().unwrap();
    Arc::make_mut(boundary).extras_mut().mask = masked(1, false).extras().mask.clone();
    assert_eq!(more(bounded, repeater(square(901))), 0, "the mask of the boundary is not drawn");
    let group = |member| Node::group(NodeId(920), vec![Arc::new(member)]);
    assert_eq!(more(blend(masked(901, false)), blend(square(901))), MASK, "the mask of a key");
    // How many objects of masks each key and step of the blend from `a` holds, as the blend makes them.
    let in_masks = |a: Node| -> Vec<usize> {
        let NodeKind::Blend { children, spec } = blend(a).kind else { panic!("a blend") };
        vectorcraft_doc::blend::blend_expand(&children, &spec).iter().map(|n| n.count_with_masks() - n.count()).collect()
    };
    assert_eq!(in_masks(group(masked(901, false))), [MASK, 0, 0, 0, 0, 0, 0], "steps between groups that pair have no masks");
    assert_eq!(more(blend(group(masked(901, false))), blend(group(square(901)))), MASK, "a mask in a group that pairs");
    let copied = in_masks(repeater(masked(901, false)));
    assert_eq!((copied.len(), copied[1], copied[STEPS]), (STEPS + 2, MASK, 0), "the steps near a Repeater are copies of it");
    let in_steps = more(blend(repeater(masked(901, false))), blend(repeater(square(901))));
    assert_eq!(in_steps, (1 + STEPS) * cells * MASK, "each step counts as the larger key");
    // The masked Repeater is the first member of one key and the second of the other.
    let two = |first, second| Node::group(NodeId(930), [first, second].map(|disabled| Arc::new(repeater(masked(901, disabled)))).to_vec());
    let crossed = more(blend_to(two(false, true), two(true, false)), blend_to(two(true, true), two(true, true)));
    assert_eq!(crossed, (2 + STEPS) * cells * MASK, "a step copies the members of one key");
    // Each cell of the first key holds more than one of the second, with its mask.
    let large = || repeater(Node::group(NodeId(940), (941..946).map(|id| Arc::new(square(id))).collect()));
    let beside_large = more(blend_to(large(), repeater(masked(901, false))), blend_to(large(), repeater(square(901))));
    assert_eq!(beside_large, cells * MASK, "the steps count as the larger key, which has no masks");

    // The copies that an effect makes in the mask count too.
    let d = doc_with(repeater(masked_square(901, copied_square(950, 50), false)));
    let baked = |limit: usize| {
        let (before, lost) = (made::LIMIT.replace(limit), art_left_out());
        let out = with_repeater_allowance(0, || bake(&d, Some((true, u64::MAX, ALL)))).unwrap_or_else(|| d.clone());
        made::LIMIT.set(before);
        (out.node(NodeId(900)).unwrap().clone(), art_left_out() - lost)
    };
    let (whole, lost) = baked(usize::MAX);
    assert!(matches!(whole.kind, NodeKind::Repeat(_)), "the Repeater does not fit");
    let mask = &whole.children().unwrap()[0].extras().mask.as_ref().unwrap().art;
    assert!(mask.count() > 50, "the copies in its mask are baked");
    let drawn = drawn_objects(&d, &whole);
    assert_eq!(baked(drawn), (whole.clone(), lost), "all of it fits");
    assert_eq!(baked(drawn - 1), (d.node(NodeId(900)).unwrap().clone(), lost + 1), "one object does not fit");
}

/// A bake that goes back to an earlier state goes back before the refusal too, so art that fits is made.
#[test]
fn a_bake_tried_again_in_an_instance_starts_before_the_refusal() {
    made::Counts::default().put_back();
    let before = made::LIMIT.replace(10);
    let (tries, refused) = made::in_instance(|| {
        let spent = Spent::now();
        let first = made::take(|| 11);
        spent.put_back();
        (first, made::Counts::now(), made::take(|| 10))
    });
    made::LIMIT.set(before);
    made::Counts::default().put_back();
    assert_eq!((tries, refused), ((false, made::Counts::default(), true), false));
}

/// A mask that objects in the art of an instance share counts for each of them, though it is baked once:
/// a use that does not fit is refused, and art that was refused is not kept for the next object.
#[test]
fn a_shared_mask_in_an_instance_counts_for_each_object() {
    // What baking adds to a square: the compound path, and its members.
    const EACH: usize = 1 + 50 + 1;
    let mut d = doc_with(copied_square(700, 50));
    let art = Arc::new(copied_square(800, 50));
    let budget = RepeaterBudget::enter();
    for (limit, fits) in [(2 * EACH, true), (2 * EACH - 1, false)] {
        let restore = place_symbol_s();
        made::Counts::default().put_back();
        let before = made::LIMIT.replace(limit);
        let ((first, second), refused) = made::in_instance(|| (baked_mask_art(&mut d, &art), baked_mask_art(&mut d, &art)));
        made::LIMIT.set(before);
        let first = first.expect("the first use fits");
        assert_eq!(refused, !fits, "with a limit of {limit}");
        if fits {
            assert!(second.is_some_and(|second| Arc::ptr_eq(&first, &second)), "both objects have the same art");
            assert_eq!(made::Counts::now(), made::Counts { instances: (2 * EACH, 0), ..Default::default() });
        }
        drop(restore);
    }

    // A hidden object in the mask counts as written art in a layer that writes it, and as omitted art in
    // one that does not.
    let restore = place_symbol_s();
    made::Counts::default().put_back();
    let holding = Arc::new(Node::group(NodeId(810), vec![Arc::new(Node { visible: false, ..copied_square(811, 50) })]));
    for (hidden_objects, counts) in [(true, (EACH, 0)), (false, (EACH, EACH))] {
        PLACING.with(|p| p.borrow().as_ref().unwrap().layers.set(WrittenLayers { hidden_objects, ..ALL }));
        let (_, refused) = made::in_instance(|| baked_mask_art(&mut d, &holding));
        assert_eq!((refused, made::Counts::now().instances), (false, counts), "hidden objects written: {hidden_objects}");
    }
    drop(restore);

    // Past the limit nothing is made. The next object with the mask is refused as well.
    let restore = place_symbol_s();
    made::Counts { instances: (11, 0), ..Default::default() }.put_back();
    let before = made::LIMIT.replace(10);
    let refused = [(); 2].map(|()| made::in_instance(|| baked_mask_art(&mut d, &art)).1);
    made::LIMIT.set(before);
    drop(restore);
    drop(budget);
    assert_eq!(refused, [true, true]);
}

/// Plain objects share the baked art of their opacity mask, and each use pays for the copies in it.
#[test]
fn a_shared_mask_outside_instances_counts_for_each_object() {
    const EACH: usize = 1 + 50 + 1;
    let first = masked_square(700, copied_square(800, 50), false);
    let second = Node { id: NodeId(701), ..first.clone() };
    let original = first.extras().mask.as_ref().unwrap().art.clone();
    let mut d = doc_with(first.clone());
    for (limit, fits) in [(2 * EACH, true), (EACH, false)] {
        let _budget = RepeaterBudget::enter();
        let _restore = place_symbol_s();
        let before = made::LIMIT.replace(limit);
        let lost = art_left_out();
        let baked = bake_node(&mut d, &first).expect("the first mask fits");
        let art = &baked.extras().mask.as_ref().unwrap().art;
        let other = bake_node(&mut d, &second);
        made::LIMIT.set(before);

        assert!(!Arc::ptr_eq(art, &original), "the first mask is baked");
        assert_eq!(other.is_some(), fits, "with a limit of {limit}");
        if let Some(other) = other {
            assert!(Arc::ptr_eq(art, &other.extras().mask.as_ref().unwrap().art), "both masks have the same baked art");
            assert_eq!(made::Counts::now().objects, (2 * EACH, 0));
        }
        assert_eq!(art_left_out() - lost, u64::from(!fits));
    }
}

/// The copies that effects make in the art of nested symbols count while they are made, for all the
/// instances of an export together. An instance whose art does not fit stays as it is and is counted for
/// the warning.
#[test]
fn copies_made_by_effects_in_nested_symbols_stop_at_the_limit() {
    const COPIES: usize = 50;
    // What baking adds to a square: the compound path, and its members.
    const EACH: usize = 1 + COPIES + 1;
    let four = |first: u64, symbol: &str| {
        let uses = (0..4).map(|i| Arc::new(instance(first + i, symbol, Affine::translate((0.0, 20.0 * i as f64))))).collect();
        Node::group(NodeId(first + 9), uses)
    };
    let mut d = doc_with(four(900, "Outer"));
    add_symbol(&mut d, "Inner", copied_square(800, COPIES));
    add_symbol(&mut d, "Outer", four(810, "Inner"));
    let baked = |limit: usize| {
        let (before, lost) = (made::LIMIT.replace(limit), art_left_out());
        let out = bake(&d, Some((true, u64::MAX, ALL))).unwrap();
        made::LIMIT.set(before);
        let mut left = 0;
        out.layers[0].walk(&mut |n| left += u64::from(matches!(n.kind, NodeKind::SymbolInstance { .. })));
        assert_eq!(art_left_out() - lost, left, "each instance left as it is counts, with a limit of {limit}");
        (left, objects_made(&d, &out))
    };
    let (left, all) = baked(16 * EACH);
    assert_eq!(left, 0, "all sixteen squares fit");
    assert_eq!(baked(16 * EACH - 1).0, 1, "one square does not");
    crate::distort::COPIES_MADE.set(0);
    let (left, short) = baked(3 * EACH);
    let copies = crate::distort::COPIES_MADE.get();
    assert_eq!(left, 13, "three squares fit");
    assert!(copies < 8 * COPIES, "no copies are made after the first square that does not fit: {copies}");
    assert!(short + 13 * EACH <= all, "the copies left out are not made: {short} of {all}");
}

/// The export of `d` with the limit on what effects make lowered to `limit`, how many objects it left as
/// they were, and how many copies the effects made for it.
fn baked_within(d: &Document, limit: usize) -> (Document, u64, usize) {
    let (before, lost) = (made::LIMIT.replace(limit), art_left_out());
    crate::distort::COPIES_MADE.set(0);
    let out = bake(d, Some((true, u64::MAX, ALL))).unwrap_or_else(|| d.clone());
    made::LIMIT.set(before);
    (out, art_left_out() - lost, crate::distort::COPIES_MADE.get())
}

/// The copies that effects make of objects outside symbols count while they are made, those that the
/// effect of a group makes of an object with copies included. The outermost object whose copies do not fit
/// stays as it is, and is counted for the warning.
#[test]
fn copies_of_copies_outside_symbols_stop_at_the_limit() {
    const COPIES: usize = 50;
    let mut group = Node::group(NodeId(900), vec![Arc::new(copied_square(901, COPIES))]);
    group.appearance.effects.push(fx("distort.transform", json!({"moveH": 100, "copies": 3})));
    let d = doc_with(group);
    let (whole, lost, _) = baked_within(&d, 1_000);
    assert!(whole.node(NodeId(900)).unwrap().count() > 4 * COPIES, "all four squares have their copies");
    assert_eq!(lost, 0);
    let (short, lost, copies) = baked_within(&d, 2 * COPIES);
    assert_eq!(short.node(NodeId(900)), d.node(NodeId(900)), "the group stays as it is");
    assert_eq!(lost, 1);
    assert!(copies < 4 * COPIES, "no copies are made after the first square that does not fit: {copies}");
}

/// The objects outside symbols share the limit, each member of a group without effects on its own. Those
/// that the export omits have their own.
#[test]
fn objects_outside_symbols_share_the_limit_on_copies() {
    const COPIES: usize = 50;
    // What baking adds to a square: the compound path, and its members.
    const EACH: usize = 1 + COPIES + 1;
    let d = doc_with(Node::group(NodeId(910), (900..903).map(|id| Arc::new(copied_square(id, COPIES))).collect()));
    for (limit, fit) in [(3 * EACH, 3), (3 * EACH - 1, 2), (EACH, 1)] {
        let (out, lost, copies) = baked_within(&d, limit);
        let live: Vec<bool> = (900..903).map(|id| out.node(NodeId(id)) == d.node(NodeId(id))).collect();
        assert_eq!(live, [fit < 1, fit < 2, fit < 3], "with a limit of {limit}");
        assert_eq!(lost, 3 - fit, "with a limit of {limit}");
        if fit == 1 {
            assert!(copies < 3 * COPIES, "the last square makes none: {copies}");
        }
    }

    // Effects that make no copies are applied after the limit too.
    let mut d = doc_with(copied_square(900, COPIES));
    let layer = d.layers[0].id;
    let mut moved = Node::path(NodeId(901), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    moved.appearance.effects.push(fx("distort.transform", json!({"moveH": 30})));
    d.insert(Some(layer), 1, moved).unwrap();
    let (out, lost, _) = baked_within(&d, 10);
    assert_eq!(out.node(NodeId(900)), d.node(NodeId(900)), "the copies do not fit");
    assert_ne!(out.node(NodeId(901)), d.node(NodeId(901)), "the second square is moved");
    assert_eq!(lost, 1);
}

/// The clipping path of an object whose copies do not fit clips without the effect that makes them, as
/// the object is drawn, so that a writer does not make them for the region. That is so for a clip group,
/// for one in an opacity mask that two objects share, and in the art of an instance that does not fit.
/// The effects of the clipped art stay.
#[test]
fn clipping_paths_lose_the_copies_that_do_not_fit() {
    const COPIES: usize = 50;
    let square = Rect::new(0.0, 0.0, 10.0, 10.0);
    let clipped = |id: u64| {
        let mut n = Node::group(NodeId(id), vec![Arc::new(copied_square(id + 1, COPIES)), Arc::new(copied_square(id + 2, COPIES))]);
        n.set_clips(true);
        n
    };
    let mut d = doc_with(clipped(900));
    let layer = d.layers[0].id;
    let mask = Arc::new(clipped(910));
    for (i, id) in [920, 921].into_iter().enumerate() {
        let mut n = masked_square(id, Node::clone(&mask), false);
        n.appearance = copied_square(id, COPIES).appearance;
        n.extras_mut().mask.as_mut().unwrap().art = mask.clone();
        d.insert(Some(layer), 1 + i, n).unwrap();
    }
    add_symbol(&mut d, "S", clipped(930));
    let mut copied = instance(940, "S", craft_geom::Affine::IDENTITY);
    copied.appearance.effects.push(fx("distort.transform", json!({"moveH": 1, "copies": COPIES})));
    d.insert(Some(layer), 3, copied).unwrap();
    let region = |clip: &Node| crate::clip_outline(clip.clipping_path().unwrap()).unwrap().0.bounding_box();

    let (whole, lost, _) = baked_within(&d, 10_000);
    assert_eq!(lost, 0);
    assert!(region(whole.node(NodeId(900)).unwrap()).width() > square.width() + 1.0, "the copies clip when they fit");

    let (short, lost, _) = baked_within(&d, 10);
    assert_eq!(lost, 4);
    let mask_of = |id| short.node(NodeId(id)).unwrap().extras().mask.as_ref().unwrap().art.clone();
    let (first, second) = (mask_of(920), mask_of(921));
    assert!(Arc::ptr_eq(&first, &second), "the objects still share the mask");
    for clip in [short.node(NodeId(900)).unwrap(), &first, &short.symbols[0].art] {
        assert!(near_rect(region(clip), square), "{:?}", region(clip));
        assert!(makes_copies(&clip.children().unwrap()[1]), "the clipped art keeps its effect");
    }

    // The writer that takes this document bakes the art of its symbols and masks later.
    let before = made::LIMIT.replace(10);
    let baked = bake_document(&d);
    made::LIMIT.set(before);
    let baked = baked.expect("the limit changes the clip group");
    assert!(near_rect(region(baked.node(NodeId(900)).unwrap()), square));
    assert_eq!(baked.symbols[0].art, d.symbols[0].art);
    assert_eq!(baked.node(NodeId(920)).unwrap().extras().mask.as_ref().unwrap().art, mask);
}

#[test]
fn pattern_tile_clips_without_copies_that_do_not_fit() {
    let area = Rect::new(0.0, 0.0, 10.0, 10.0);
    let paint = Paint::Pattern { pattern: "Tile".into(), xf: craft_geom::Affine::IDENTITY };
    let mut d = doc_with(Node::path(NodeId(900), shapes::rectangle(area), Appearance::basic(paint, Paint::None, 0.0)));
    let art = Node::path(NodeId(913), shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 10.0)), Appearance::default_art());
    let tile = Node::new(NodeId(911), NodeKind::Group { children: vec![Arc::new(copied_square(912, 50)), Arc::new(art)], clip: true });
    d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(tile)]));
    let region = |d: &Document| {
        let clip = d.patterns[0].art[0].clipping_path().unwrap();
        crate::clip_outline(clip).unwrap().0.bounding_box()
    };
    let (full, lost, _) = baked_within(&d, 1_000);
    assert_eq!(lost, 0);
    assert!(region(&full).width() > area.width());
    let (short, lost, _) = baked_within(&d, 10);
    assert!(lost > 0);
    assert!(near_rect(region(&short), area));
}

#[test]
fn inline_symbol_keeps_its_size_when_its_clip_shrinks() {
    use vectorcraft_doc::{InlineArt, TextRun};

    vectorcraft_doc::hit::set_clip_region(crate::reshaped_clip_outline);
    let path = |id, rect| Arc::new(Node::path(NodeId(id), shapes::rectangle(rect), Appearance::default_art()));
    let mut oval = Node::path(NodeId(913), shapes::ellipse(Rect::new(0.0, 0.0, 30.0, 30.0)), Appearance::default_art());
    oval.appearance.effects.push(fx("distort.transform", json!({"moveH": 1, "copies": 50})));
    let top = path(914, Rect::new(0.0, 24.0, 40.0, 30.0));
    let mut clip = Node::group(NodeId(912), vec![Arc::new(oval), top]);
    clip.extras_mut().clip_intersect = true;
    let covered = path(915, Rect::new(0.0, 0.0, 80.0, 30.0));
    let art = Node::new(NodeId(911), NodeKind::Group { children: vec![Arc::new(clip), covered], clip: true });

    let mut d = doc_with(copied_square(900, 50));
    add_symbol(&mut d, "S", art);
    let mut text = TextObject::point(Point::ZERO, "A", CharStyle::default());
    text.runs.push(TextRun::inline(InlineArt::new("S"), CharStyle::default()));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 1, Node::new(NodeId(920), NodeKind::Text(Box::new(text.clone())))).unwrap();

    let inline = |d: &Document, text: &TextObject| d.inline_resolved(text).runs[1].inline.as_ref().unwrap().bounds.unwrap();
    let before = inline(&d, &text);
    let (short, lost, _) = baked_within(&d, 10);
    assert!(lost > 0);
    assert!(short.symbol_art_bounds("S").unwrap().width() < before.width());
    let NodeKind::Text(written) = &short.node(NodeId(920)).unwrap().kind else { panic!("expected inline type") };
    assert_eq!(inline(&short, written), before);
}

/// A symbol instance's copies use the instance allowance even inside a plain object's scope. The
/// original opacity mask of a top-level instance uses the plain-object allowance.
#[test]
fn a_copying_instance_uses_its_own_allowance() {
    let mut n = offset_instance(900, "S");
    n.appearance.effects.push(fx("distort.transform", json!({"moveH": 30, "copies": 2})));
    let mut d = doc_with(n.clone());
    add_symbol(&mut d, "S", moved_square(800));
    let mask = masked_square(901, copied_square(810, 2), false).extras().mask.clone();
    for around in [false, true] {
        for used in [0, 81] {
            let _budget = RepeaterBudget::enter();
            let _restore = place_symbol_s();
            let before = made::LIMIT.replace(80);
            made::Counts { objects: (used, 0), ..Default::default() }.put_back();
            n.extras_mut().mask = if used == 0 { mask.clone() } else { None };
            let mut bake = || bake_node(&mut d, &n);
            let (out, refused) = if around { made::in_object(bake) } else { (bake(), false) };
            made::LIMIT.set(before);

            assert!(!refused, "the instance fits with {used} plain objects already made");
            let out = out.expect("the symbol instance is baked");
            assert!(!matches!(out.kind, NodeKind::SymbolInstance { .. }));
            let counts = made::Counts::now();
            assert!(counts.instances.0 > 0, "the instance's Transform adds objects");
            let mask_copies = if used == 0 {
                let source = &mask.as_ref().unwrap().art;
                let baked = &out.extras().mask.as_ref().unwrap().art;
                assert!(baked.count() > source.count(), "the opacity mask is baked");
                baked.count() - source.count()
            } else {
                0
            };
            assert_eq!(counts.objects, (used + mask_copies, 0), "only the mask adds plain objects");
        }
    }
}

/// A hidden object that the export omits takes nothing from the limit on the objects that it writes, also
/// in the opacity mask of one of them, and gives no warning.
#[test]
fn omitted_objects_outside_symbols_leave_room_for_written_ones() {
    let hidden = Node { visible: false, ..copied_square(901, 50) };
    let mut beside = doc_with(hidden.clone());
    let layer = beside.layers[0].id;
    beside.insert(Some(layer), 1, copied_square(902, 2)).unwrap();
    let (out, lost, _) = baked_within(&beside, 20);
    assert_eq!(out.node(NodeId(901)), beside.node(NodeId(901)), "the hidden square does not fit");
    assert_ne!(out.node(NodeId(902)), beside.node(NodeId(902)), "the shown one does");
    assert_eq!(lost, 0);

    let art = Node::group(NodeId(900), vec![Arc::new(hidden), Arc::new(copied_square(902, 2))]);
    let masked = doc_with(masked_square(890, art, false));
    let (out, lost, _) = baked_within(&masked, 20);
    assert_ne!(out.node(NodeId(890)), masked.node(NodeId(890)), "what the mask shows fits");
    assert_eq!(lost, 0);
}

/// In a bake that places no symbols, the copies of a hidden object leave room for those of a shown one.
#[test]
fn hidden_copies_leave_room_in_a_bake_without_symbols() {
    let mut d = doc_with(Node { visible: false, ..copied_square(900, 50) });
    let layer = d.layers[0].id;
    d.insert(Some(layer), 1, copied_square(901, 50)).unwrap();
    let before = made::LIMIT.replace(80);
    let out = bake_document_without_masks(&d);
    made::LIMIT.set(before);
    let out = out.expect("something is baked");
    assert_ne!(out.node(NodeId(901)), d.node(NodeId(901)), "the shown square has its copies");
}

/// An object whose members make copies stops when their subpaths exhaust the work limit.
#[test]
fn an_object_with_copies_stops_while_it_is_made() {
    let group = Node::group(NodeId(900), vec![Arc::new(copied_square(901, 50))]);
    let before = made::LIMIT.replace(10);
    let mut steps = 0;
    let ((art, spent), refused) = made::in_object(|| {
        let art = made::made(&Document::new(0.0, 0.0), &group, || {
            steps = (0..100).take_while(|_| vectorcraft_doc::live::reserve_copy_work(10)).count();
            Some(group.clone())
        });
        (art, made::spent_by_objects())
    });
    made::LIMIT.set(before);
    made::Counts::default().put_back();
    assert_eq!((steps, art, spent, refused), (4, None, true, true));
}

/// A result that fits can reserve subpaths and placed objects in both evaluation passes.
#[test]
fn an_object_with_copies_can_fit_after_two_evaluations() {
    use vectorcraft_doc::live::{reserve_copy_work, reserve_placement_work};

    let group = Node::group(NodeId(900), vec![Arc::new(copied_square(901, 10))]);
    let mut result = group.clone();
    result.children_mut().unwrap().extend((902..912).map(|id| Arc::new(Node::group(NodeId(id), vec![]))));
    let before = made::LIMIT.replace(10);
    let (art, refused) = made::in_object(|| {
        made::made(&Document::new(0.0, 0.0), &group, || {
            for _ in 0..2 {
                if !reserve_copy_work(10) || !reserve_placement_work(|| 10) {
                    return None;
                }
            }
            Some(result.clone())
        })
    });
    made::LIMIT.set(before);
    made::Counts::default().put_back();
    assert_eq!((art, refused), (Some(result), false));
}

/// Subpaths use the caller's remaining placement allowance, even when that allowance refuses the bake.
#[test]
fn an_object_with_copies_charges_the_callers_placement_budget() {
    use vectorcraft_doc::live::{reserve_copy_work, reserve_placement_work, with_placement_work};

    let group = Node::group(NodeId(900), vec![Arc::new(copied_square(901, 10))]);
    let before = made::LIMIT.replace(10);
    for (capacity, attempts, fits, caller_fits, remaining) in [(18, 1, true, true, 8), (18, 3, false, false, 1), (100, 6, false, true, 62)] {
        made::Counts::default().put_back();
        let mut left = capacity;
        let mut outcome = None;
        let outer = with_placement_work(&mut left, || {
            assert!(reserve_placement_work(|| 3));
            let copied = || (0..attempts).all(|_| reserve_copy_work(7)).then(|| group.clone());
            let (art, refused) = made::in_object(|| made::made(&Document::new(0.0, 0.0), &group, copied));
            outcome = Some((art.is_some(), refused));
            ((), 0)
        });
        assert_eq!(outcome, Some((fits, !fits)));
        assert_eq!((outer.is_some(), left), (caller_fits, remaining));
    }
    made::LIMIT.set(before);
    made::Counts::default().put_back();
}

/// A copying descendant causes the whole object to be refused before evaluation when the allowance is spent.
#[test]
fn an_object_with_copying_descendants_skips_evaluation_after_the_limit() {
    let group = Node::group(NodeId(900), vec![Arc::new(copied_square(901, 10))]);
    let before = made::LIMIT.replace(10);
    made::Counts { objects: (11, 0), ..Default::default() }.put_back();
    let mut evaluated = false;
    let (art, refused) = made::in_object(|| {
        made::made(&Document::new(0.0, 0.0), &group, || {
            evaluated = true;
            Some(group.clone())
        })
    });
    made::LIMIT.set(before);
    made::Counts::default().put_back();
    assert_eq!((evaluated, art, refused), (false, None, true));
}

/// The check before a group is evaluated leaves out the copies of a symbol instance in it, which have an
/// allowance of their own. The work limit covers them.
#[test]
fn copies_of_an_instance_do_not_block_the_group_around_it() {
    let mut inside = instance(901, "S", Affine::IDENTITY);
    inside.appearance.effects.push(fx("distort.transform", json!({"moveH": 30, "copies": 2})));
    let group = Node::group(NodeId(900), vec![Arc::new(inside)]);
    assert_eq!([true, false].map(|drawn_only| subtree_makes_copies(&group, drawn_only)), [false, true]);
}

/// The copies in a clipping path stop at the work limit while the path is made.
#[test]
fn a_clipping_path_stops_while_its_copies_are_made() {
    const MEMBERS: usize = 20;
    let member = |id| {
        let mut path = Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
        path.appearance.effects.push(fx("distort.transform", json!({"moveH": 20, "copies": 10})));
        Arc::new(path)
    };
    let clip = Node::group(NodeId(900), (901..901 + MEMBERS as u64).map(member).collect());
    let mut d = doc_with(clip.clone());
    let before = made::LIMIT.replace(10);
    crate::distort::COPIES_MADE.set(0);
    let (art, refused) = made::in_object(|| with_clipping_path(true, || bake_clip(&mut d, &clip)));
    made::LIMIT.set(before);
    made::Counts::default().put_back();
    assert_eq!((art.is_none(), refused), (true, true));
    assert!(crate::distort::COPIES_MADE.get() < 10 * MEMBERS, "the last members make no copies");
}

/// An omitted copying descendant does not prevent a group or a clip from evaluating its own move
/// after the written object allowance is spent.
#[test]
fn a_hidden_copying_descendant_does_not_block_a_move_after_the_limit() {
    let shown = Node::path(NodeId(901), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let hidden = Node { visible: false, ..copied_square(902, 2) };
    let group = with_effects(Node::group(NodeId(900), vec![Arc::new(shown), Arc::new(hidden)]), &[("distort.transform", json!({"moveH": 30}))]);
    let mut d = doc_with(group.clone());
    let _budget = RepeaterBudget::enter();
    let _restore = place_symbol_s();
    let before = made::LIMIT.replace(10);
    let spent = made::Counts { objects: (11, 0), ..Default::default() };
    spent.put_back();
    let art = bake_node(&mut d, &group);
    spent.put_back();
    let (clip, refused) = made::in_object(|| with_clipping_path(true, || bake_clip(&mut d, &group)));
    made::LIMIT.set(before);

    assert!(art.is_some(), "the group's move is baked");
    assert!(clip.is_some() && !refused, "the clipping path's move is baked");
}

/// A clipping path with a copying descendant makes no copies after the allowance is spent.
#[test]
fn a_clipping_path_with_copying_descendants_stops_before_making_copies() {
    let mut path = Node::path(NodeId(901), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
    path.appearance.effects.push(fx("distort.transform", json!({"moveH": 20, "copies": 2})));
    let clip = Node::group(NodeId(900), vec![Arc::new(path)]);
    let mut d = doc_with(clip.clone());
    let before = made::LIMIT.replace(10);
    for (used, fits) in [(0, true), (11, false)] {
        made::Counts { objects: (used, 0), ..Default::default() }.put_back();
        crate::distort::COPIES_MADE.set(0);
        let (art, refused) = made::in_object(|| with_clipping_path(true, || bake_clip(&mut d, &clip)));
        assert_eq!((art.is_some(), refused, crate::distort::COPIES_MADE.get() > 0), (fits, !fits, fits));
    }
    made::LIMIT.set(before);
    made::Counts::default().put_back();
}

/// The clipping path of a clip group outside symbols clips without its copies when they do not fit.
#[test]
fn copies_of_a_clipping_path_outside_symbols_stop_at_the_limit() {
    let square = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let mut clip = Node { appearance: Appearance::default().into(), ..square(901) };
    clip.appearance.effects.push(fx("distort.transform", json!({"moveH": 1, "copies": 50})));
    let d = doc_with(Node::new(NodeId(900), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(square(902))], clip: true }));
    for (limit, width, left) in [(1_000, 60.0, 0), (10, 10.0, 1)] {
        let (out, lost, _) = baked_within(&d, limit);
        let clip = out.node(NodeId(900)).unwrap().clipping_path().unwrap();
        let region = crate::clip_outline(clip).unwrap().0.bounding_box();
        assert!((region.width() - width).abs() < 1e-6, "with a limit of {limit}: {region:?}");
        assert_eq!((makes_copies(clip), lost), (false, left), "with a limit of {limit}");
    }
}

/// Art that is used again counts again in both limits, and takes nothing when one of them has no room.
#[test]
fn art_used_again_counts_in_both_limits() {
    let now = made::Counts { instances: (1, 0), objects: (3, 4) };
    let before = made::LIMIT.replace(5);
    let taken = [(2, 2), (2, 1), (3, 0)].map(|objects| {
        now.put_back();
        let taken = made::Counts { instances: (4, 0), objects }.take_again();
        (taken, made::Counts::now())
    });
    made::LIMIT.set(before);
    made::Counts::default().put_back();
    let after = made::Counts { instances: (5, 0), objects: (5, 5) };
    assert_eq!(taken, [(false, now), (true, after), (false, now)]);
}

/// The copies in the art of a symbol instance that its own geometry effect reshapes count toward the
/// same limit, for an instance in the art of another one too.
#[test]
fn copies_in_an_instance_with_its_own_effect_stop_at_the_limit() {
    for nested in [false, true] {
        let mut d = doc_with(if nested { instance(900, "Outer", Affine::IDENTITY) } else { offset_instance(900, "Inner") });
        // Copies that overlap become one path when they are offset, and add nothing to the art.
        add_symbol(&mut d, "Inner", copied_square_by(800, 50, 20.0));
        add_symbol(&mut d, "Outer", Node::group(NodeId(819), vec![Arc::new(offset_instance(810, "Inner"))]));
        for (limit, left) in [(1_000, 0), (10, 1)] {
            let (before, lost) = (made::LIMIT.replace(limit), art_left_out());
            let out = bake(&d, Some((true, u64::MAX, ALL))).unwrap_or_else(|| d.clone());
            made::LIMIT.set(before);
            let mut instances = 0;
            out.layers[0].walk(&mut |n| instances += u64::from(matches!(n.kind, NodeKind::SymbolInstance { .. })));
            assert_eq!((instances, art_left_out() - lost), (left, left), "nested {nested}, with a limit of {limit}");
        }
    }

    let copying = |id| {
        let mut n = offset_instance(id, "Inner");
        n.appearance.effects.push(fx("distort.transform", json!({"moveH": 1, "copies": 12})));
        n
    };
    let mut d = doc_with(copying(900));
    add_symbol(&mut d, "Inner", Node::path(NodeId(800), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()));
    check_instances_stop_making_copies(&mut d, copying);
}

/// The copies that a Transform effect makes of a clipping path, which are subpaths of one path, and crop
/// marks count toward the limit too in the art of a symbol instance.
#[test]
fn clipping_path_copies_and_crop_marks_in_a_symbol_stop_at_the_limit() {
    let square = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let mut clip = Node { appearance: Appearance::default().into(), ..square(801) };
    clip.appearance.effects.push(fx("distort.transform", json!({"moveH": 1, "copies": 50})));
    let clipped = Node::new(NodeId(800), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(square(802))], clip: true });
    let mut marked = square(800);
    marked.appearance.effects.push(fx("cropMarks", json!({})));
    for (what, art, small) in [("a clipping path", clipped, 10), ("crop marks", marked, 1)] {
        let mut d = doc_with(instance(900, "Art", Affine::IDENTITY));
        add_symbol(&mut d, "Art", art);
        for (limit, left) in [(1_000, 0), (small, 1)] {
            let (before, lost) = (made::LIMIT.replace(limit), art_left_out());
            let out = bake(&d, Some((true, u64::MAX, ALL))).unwrap_or_else(|| d.clone());
            made::LIMIT.set(before);
            assert_eq!((is_instance(&out, 900), art_left_out() - lost), (left == 1, left), "{what}, with a limit of {limit}");
        }
    }
}

/// An instance with a color adjustment is a group of its recolored art, whose effects count toward the
/// limit too: when they do not fit, the group is written without them.
#[test]
fn copies_in_a_recolored_instance_stop_at_the_limit() {
    let recolored = |id| {
        let mut n = instance(id, "Inner", Affine::IDENTITY);
        n.appearance.effects = vec![fx("adjust.brightnessContrast", json!({"brightness": 40}))];
        n
    };
    let mut d = doc_with(recolored(900));
    add_symbol(&mut d, "Inner", copied_square(800, 50));
    for (limit, left) in [(1_000, 0), (10, 1)] {
        let (before, lost) = (made::LIMIT.replace(limit), art_left_out());
        let out = bake(&d, Some((true, u64::MAX, ALL))).unwrap();
        made::LIMIT.set(before);
        assert_eq!(art_left_out() - lost, left, "with a limit of {limit}");
        let n = out.node(NodeId(900)).unwrap();
        assert!(matches!(n.kind, NodeKind::Group { .. }), "it is recolored with a limit of {limit}");
        assert_eq!(n.count() > 50, left == 0, "{} objects with a limit of {limit}", n.count());
    }

    let copying = |id| {
        let mut n = recolored(id);
        n.appearance.effects.insert(0, fx("distort.transform", json!({"moveH": 1, "copies": 12})));
        n
    };
    let mut d = doc_with(copying(900));
    let square = Node::path(NodeId(800), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let original_objects = crate::group::objects_with_copies(&square);
    add_symbol(&mut d, "Inner", square);

    let out = bake(&d, Some((true, u64::MAX, ALL))).unwrap();
    let n = out.node(NodeId(900)).unwrap();
    assert!(matches!(n.kind, NodeKind::Group { .. }));
    assert!(crate::group::objects_with_copies(n) > original_objects + 10, "the instance's own Transform makes copies");
    check_instances_stop_making_copies(&mut d, copying);
}

/// Only the first instance that exceeds the allowance makes copies.
fn check_instances_stop_making_copies(d: &mut Document, new_instance: impl Fn(u64) -> Node) {
    let copies = |d: &Document, instances: u64| {
        let (before, lost) = (made::LIMIT.replace(10), art_left_out());
        crate::distort::COPIES_MADE.set(0);
        let out = bake(d, Some((true, u64::MAX, ALL))).unwrap_or_else(|| d.clone());
        made::LIMIT.set(before);
        assert_eq!(art_left_out() - lost, instances);
        for id in 900..900 + instances {
            assert!(matches!(out.node(NodeId(id)).unwrap().kind, NodeKind::SymbolInstance { .. }), "instance {id} stays as it is");
        }
        crate::distort::COPIES_MADE.get()
    };
    let first = copies(d, 1);
    assert!(first > 0, "the first instance makes copies before it is refused");

    let layer = d.layers[0].id;
    for (index, id) in (901..904).enumerate() {
        d.insert(Some(layer), index + 1, new_instance(id)).unwrap();
    }
    assert_eq!(copies(d, 4), first, "the later instances make no copies");
}

/// A bake with its own allowance resets the counts of added objects and restores them when it finishes.
#[test]
fn a_bake_with_its_own_allowance_counts_added_objects_apart() {
    let around = made::Counts { instances: (5, 6), objects: (1, 2) };
    around.put_back();
    let inside = with_repeater_allowance(1, || {
        let count = made::Counts::now();
        made::Counts { instances: (7, 8), objects: (3, 4) }.put_back();
        count
    });
    let restored = made::Counts::now();
    made::Counts::default().put_back();
    assert_eq!((inside, restored), (made::Counts::default(), around));
}

/// A clip group whose clipping path is a square with `copies` copies, each 1 pt to the right.
fn clipped_by_copies(copies: usize) -> Node {
    let mut n = Node::group(NodeId(700), vec![Arc::new(copied_square(701, copies)), Arc::new(copied_square(702, 0))]);
    n.set_clips(true);
    n
}

/// The box of the region that clip group `n` clips to.
fn clipped_region(n: &Node) -> Rect {
    crate::clip_outline(n.clipping_path().unwrap()).unwrap().0.bounding_box()
}

/// The clipping paths in the art of a placed file count toward the object limit wherever an export places
/// the file, and lose their copies when those do not fit.
#[test]
fn clipping_paths_of_placed_files_keep_to_the_limit() {
    let mut d = doc_with(Node::group(NodeId(600), vec![]));
    let file = (Document::new(100.0, 100.0), clipped_by_copies(15));
    let first = placed_in(&mut d, "copied-clips", 710, Affine::IDENTITY, file);
    let second = Node { id: NodeId(711), ..first.clone() };
    let layer = d.layers[0].id;
    d.insert(Some(layer), 1, first).unwrap();
    d.insert(Some(layer), 2, second).unwrap();

    // The square and its copies are 16 objects at each place.
    for (limit, width, lost) in [(32, 25.0, 0), (31, 10.0, 1)] {
        let (out, left_out, _) = baked_within(&d, limit);
        let art = out.placed_file_art("copied-clips").unwrap();
        assert_eq!((clipped_region(&art.children().unwrap()[0]).width(), left_out), (width, lost), "limit {limit}");
    }

    let before = made::LIMIT.replace(31);
    let both = resources_left_incomplete(&d, ALL).file_clips;
    let layers_incomplete = layers_left_incomplete(&d, d.layers.clone(), ALL);
    d.remove(NodeId(711)).unwrap();
    let one = resources_left_incomplete(&d, ALL).file_clips;
    made::LIMIT.set(before);
    assert!(both.made && both.passed);
    assert!(one.made && !one.passed);
    assert!(!layers_incomplete);
}

/// An over-limit placed file leaves the clipping copies of an inline symbol intact.
#[test]
fn placed_file_clip_omissions_keep_local_clip_copies() {
    let mut text = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "", CharStyle::default());
    text.runs = vec![vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("Clipped"), CharStyle::default())];
    let mut d = doc_with(Node::new(NodeId(600), NodeKind::Text(Box::new(text))));
    add_symbol(&mut d, "Clipped", clipped_by_copies(2));
    let file = (Document::new(100.0, 100.0), clipped_by_copies(15));
    let placed = placed_in(&mut d, "large-clip", 710, Affine::IDENTITY, file);
    d.insert(Some(d.layers[0].id), 1, placed).unwrap();

    let (out, left_out, _) = baked_within(&d, 15);
    let file = out.placed_file_art("large-clip").unwrap();
    assert_eq!(left_out, 1);
    assert_eq!(clipped_region(&file.children().unwrap()[0]).width(), 10.0);
    assert_eq!(clipped_region(&out.symbols[0].art).width(), 12.0);
}

/// Only the places where an export draws a placed file count: not a hidden one or a pattern that nothing
/// uses, but each inline graphic that shows it.
#[test]
fn clipping_paths_of_placed_files_count_where_they_are_drawn() {
    let layers = WrittenLayers { hidden: false, hidden_objects: false, ..ALL };
    let region = |d: &Document, limit| {
        let before = made::LIMIT.replace(limit);
        let out = bake(d, Some((true, u64::MAX, layers))).unwrap();
        made::LIMIT.set(before);
        clipped_region(&out.placed_file_art("clips-by-place").unwrap().children().unwrap()[0]).width()
    };
    let placed = |d: &mut Document, id| {
        let file = (Document::new(100.0, 100.0), clipped_by_copies(15));
        placed_in(d, "clips-by-place", id, Affine::IDENTITY, file)
    };
    let mut d = doc_with(Node::group(NodeId(600), vec![]));
    let layer = d.layers[0].id;
    let shown = placed(&mut d, 710);
    d.insert(Some(layer), 1, shown.clone()).unwrap();
    d.insert(Some(layer), 2, Node { id: NodeId(711), visible: false, ..shown.clone() }).unwrap();
    d.insert(Some(layer), 3, Node { id: NodeId(715), opacity: 0.0, ..shown.clone() }).unwrap();
    let tile = Node { id: NodeId(712), ..shown.clone() };
    d.patterns.push(vectorcraft_doc::PatternDef::new("Unused", vec![Arc::new(tile)]));
    assert_eq!((region(&d, 16), region(&d, 15)), (25.0, 10.0));

    add_symbol(&mut d, "Shown", Node { id: NodeId(713), ..shown });
    let mut text = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "", vectorcraft_doc::CharStyle::default());
    let inline = vectorcraft_doc::InlineArt::new("Shown");
    text.runs = vec![vectorcraft_doc::TextRun::inline(inline, vectorcraft_doc::CharStyle::default()); 2];
    d.insert(Some(layer), 3, Node::new(NodeId(714), NodeKind::Text(Box::new(text)))).unwrap();
    assert_eq!((region(&d, 48), region(&d, 47)), (25.0, 10.0));
}

/// The clipping paths of a file that is not mounted are found in the symbols of the file.
#[test]
fn clipping_paths_in_the_symbols_of_a_placed_file_count() {
    let mut file = Document::new(100.0, 100.0);
    add_symbol(&mut file, "Clipped in the file", clipped_by_copies(15));
    let mut d = doc_with(Node::group(NodeId(600), vec![]));
    let placed = placed_in(&mut d, "clips-in-symbols", 710, Affine::IDENTITY, (file, instance(720, "Clipped in the file", Affine::IDENTITY)));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 1, placed).unwrap();
    assert!(!clip_copies_over(&d, 16));
    assert!(clip_copies_over(&d, 15));
}

fn clip_copies_over(d: &Document, limit: usize) -> bool {
    let before = made::LIMIT.replace(limit);
    let over = clip_copies_pass_limit(d, &d.layers);
    made::LIMIT.set(before);
    over
}

/// The clipping paths in the tiles of a pattern count once, in a placed file too, and each fill of a
/// clipping path makes copies of its own.
#[test]
fn clipping_paths_in_patterns_and_the_copies_of_each_fill_count() {
    let mut file = Document::new(100.0, 100.0);
    file.patterns.push(vectorcraft_doc::PatternDef::new("Clipped tile", vec![Arc::new(clipped_by_copies(15))]));
    file.patterns.push(vectorcraft_doc::PatternDef::new("Outer tile", vec![Arc::new(patterned(723, "Clipped tile"))]));
    let art = Node::group(NodeId(720), vec![Arc::new(patterned(721, "Outer tile")), Arc::new(patterned(722, "Outer tile"))]);
    let mut d = doc_with(Node::group(NodeId(600), vec![]));
    let placed = placed_in(&mut d, "clips-in-patterns", 710, Affine::IDENTITY, (file, art));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 1, placed.clone()).unwrap();
    assert!(!clip_copies_over(&d, 16));
    d.insert(Some(layer), 2, Node { id: NodeId(711), ..placed }).unwrap();
    assert!(!clip_copies_over(&d, 16));
    assert!(clip_copies_over(&d, 15));

    let mut twice = clipped_by_copies(15);
    let clip = Arc::make_mut(&mut twice.children_mut().unwrap()[0]);
    let fill = clip.appearance.items[0].clone();
    clip.appearance.items.push(fill);
    let twice = doc_with(twice);
    // The square and 15 copies for each fill.
    assert!(!clip_copies_over(&twice, 31));
    assert!(clip_copies_over(&twice, 30));
}

fn written_clip_copies_over(d: &Document, limit: usize) -> bool {
    let before = made::LIMIT.replace(limit);
    let over = left_clips::file_clip_limit(d, true, &|_| {}).0.passed;
    made::LIMIT.set(before);
    over
}

#[test]
fn placed_files_drop_clip_repeats_in_the_resources_they_draw() {
    let clipped = |id| {
        let mut row = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(copied_square(id + 1, 0))], 0.0, 0.0);
        if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut row.kind {
            (*rows, *cols) = (1, 4);
        }
        let clip = Node::new(NodeId(id + 2), NodeKind::Repeat(row));
        let art = Node::path(NodeId(id + 3), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 10.0)), Appearance::default_art());
        let mut group = Node::group(NodeId(id), vec![Arc::new(clip), Arc::new(art)]);
        group.set_clips(true);
        group
    };
    let mut file = Document::new(100.0, 100.0);
    let mut text = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "", CharStyle::default());
    text.runs = vec![vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("Repeat symbol"), CharStyle::default())];
    let inline = Node::new(NodeId(750), NodeKind::Text(Box::new(text)));
    let symbol = Node::group(NodeId(760), vec![Arc::new(inline), Arc::new(patterned(761, "Outer tile"))]);
    add_symbol(&mut file, "Outer symbol", symbol);
    add_symbol(&mut file, "Repeat symbol", clipped(700));
    file.patterns.push(vectorcraft_doc::PatternDef::new("Outer tile", vec![Arc::new(patterned(762, "Repeat tile"))]));
    file.patterns.push(vectorcraft_doc::PatternDef::new("Repeat tile", vec![Arc::new(clipped(710))]));

    let mut host = doc_with(instance(600, "Host symbol", Affine::IDENTITY));
    add_symbol(&mut host, "Host symbol", clipped(720));
    host.patterns.push(vectorcraft_doc::PatternDef::new("Host tile", vec![Arc::new(clipped(730))]));
    host.insert(Some(host.layers[0].id), 1, patterned(740, "Host tile")).unwrap();
    let masked = masked_square(770, instance(771, "Outer symbol", Affine::IDENTITY), false);
    let placed = placed_in(&mut host, "repeat-clip-resources", 780, Affine::IDENTITY, (file, masked));
    host.insert(Some(host.layers[0].id), 2, placed).unwrap();
    let mut d = host.with_placed_art().into_owned();

    let symbol = d.symbols.iter().position(|s| s.name.ends_with("Repeat symbol")).unwrap();
    let tile = d.patterns.iter().position(|p| p.name.ends_with("Repeat tile")).unwrap();
    let name = d.symbols[symbol].name.clone();
    let inline_size = d.inline_art_bounds(&name).unwrap();
    assert_eq!(clipped_region(&d.symbols[symbol].art).width().round(), 40.0);
    assert_eq!(clipped_region(&d.patterns[tile].art[0]).width().round(), 40.0);
    let before = made::LIMIT.replace(15);
    let (_, resources) = left_clips::file_clip_limit(&d, true, &|_| {});
    made::LIMIT.set(before);
    left_clips::drop_file_clip_copies(&mut d, &resources.unwrap());

    assert_eq!(clipped_region(&d.symbols[symbol].art).width().round(), 10.0);
    assert_eq!(clipped_region(&d.patterns[tile].art[0]).width().round(), 10.0);
    assert_eq!(d.inline_art_bounds(&name), Some(inline_size));
    assert_eq!(clipped_region(&d.symbols[0].art).width().round(), 40.0);
    assert_eq!(clipped_region(&d.patterns[0].art[0]).width().round(), 40.0);
}

/// A Template Repeat counts the sources its placements draw.
#[test]
fn template_repeat_sources_count_only_where_drawn() {
    use vectorcraft_doc::repeater::RepeaterGeometry;
    use vectorcraft_doc::repeater_template::{RepeaterTemplate, TemplateArea};
    use vectorcraft_doc::{RepeatKind, RepeatSpec};

    let mut d = doc_with(Node::group(NodeId(600), vec![]));
    let file = (Document::new(100.0, 100.0), clipped_by_copies(15));
    let mut shown = placed_in(&mut d, "clips-in-template-repeat", 710, Affine::IDENTITY, file);
    shown.name = Some("Shown".into());
    let other = Node { id: NodeId(711), name: Some("Other".into()), ..shown.clone() };
    let mut unused = patterned(712, "Unused tile");
    unused.name = Some("Unused".into());
    let tile = Node { id: NodeId(715), ..shown.clone() };
    d.patterns.push(vectorcraft_doc::PatternDef::new("Unused tile", vec![Arc::new(tile)]));
    let boundary = copied_square(713, 0);
    let mut r = RepeatSpec::repeater(vec![Arc::new(shown), Arc::new(other), Arc::new(unused)], Arc::new(boundary));
    let RepeatKind::Repeater(grid) = &mut r.kind else { panic!("expected a Repeater") };
    grid.geometry = RepeaterGeometry::Template;
    grid.clipped = false;
    grid.template = RepeaterTemplate::new(vec![
        TemplateArea { name: "Shown".into(), bounds: Rect::new(0.0, 0.0, 5.0, 10.0) },
        TemplateArea { name: "Other".into(), bounds: Rect::new(5.0, 0.0, 10.0, 10.0) },
    ])
    .map(Box::new);
    let count = r.instances(Some(&d));
    assert!(count > 1);
    d.insert(Some(d.layers[0].id), 1, Node::new(NodeId(714), NodeKind::Repeat(r))).unwrap();

    let limit = 16 * count;
    assert!(!written_clip_copies_over(&d, limit));
    assert!(written_clip_copies_over(&d, limit - 1));
    assert!(clip_copies_over(&d, limit));
}

/// A clipping path counts only the group members that shape its outline.
#[test]
fn copying_clipping_paths_skip_hidden_members() {
    let mut clipped = clipped_by_copies(2);
    let children = clipped.children_mut().unwrap();
    let hidden = Node { visible: false, ..copied_square(712, 50) };
    children[0] = Arc::new(Node::group(NodeId(710), vec![children[0].clone(), Arc::new(hidden)]));
    let d = doc_with(clipped);

    // The group, the visible square and its two copies.
    assert!(!clip_copies_over(&d, 4));
    assert!(clip_copies_over(&d, 3));
}

/// Hidden fill and stroke rows and a stroke without width use no pattern in an export.
#[test]
fn unwritten_paint_rows_take_no_clip_copies() {
    let fill = patterned(720, "Tile");
    let mut d = doc_with(fill);
    let file = (Document::new(100.0, 100.0), clipped_by_copies(15));
    let placed = placed_in(&mut d, "clips-in-paint", 710, Affine::IDENTITY, file);
    d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(placed)]));
    assert!(written_clip_copies_over(&d, 15));

    let paint = vectorcraft_doc::pattern::pattern_paint("Tile");
    let hidden = [
        AppearanceItem::Fill(FillLayer { visible: false, ..FillLayer::new(paint.clone()) }),
        AppearanceItem::Stroke(StrokeLayer { visible: false, ..StrokeLayer::new(paint.clone(), 1.0) }),
        AppearanceItem::Stroke(StrokeLayer::new(paint, 0.0)),
    ];
    for item in hidden {
        let art = &mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0];
        Arc::make_mut(art).appearance.items = vec![item];
        assert!(!written_clip_copies_over(&d, 15));
        assert!(clip_copies_over(&d, 15));
    }
}

/// Each Repeat instance in a clipping path counts the objects made by its source.
#[test]
fn repeats_in_copying_clipping_paths_count_each_instance() {
    let mut group = clipped_by_copies(15);
    let clip = &mut group.children_mut().unwrap()[0];
    let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![clip.clone()], 0.0, 0.0);
    if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
        (*rows, *cols) = (1, 3);
    }
    *clip = Arc::new(Node::new(NodeId(710), NodeKind::Repeat(grid)));
    let d = doc_with(group);
    // Each instance counts the Repeat, its source and the 15 Transform copies.
    assert!(!clip_copies_over(&d, 51));
    assert!(clip_copies_over(&d, 50));
}

/// A Template Repeat in a clipping path counts a source only where a placement draws it, and the boundary
/// that clips it once.
#[test]
fn template_repeats_in_copying_clipping_paths_count_drawn_sources() {
    use vectorcraft_doc::repeater::RepeaterGeometry;
    use vectorcraft_doc::repeater_template::{RepeaterTemplate, TemplateArea};
    use vectorcraft_doc::{RepeatKind, RepeatSpec};

    for clipped in [false, true] {
        let named = |id, copies, name: &str| Arc::new(Node { name: Some(name.into()), ..copied_square(id, copies) });
        let mut r = RepeatSpec::repeater(vec![named(710, 1, "Shown"), named(711, 50, "Unused")], Arc::new(copied_square(712, 0)));
        let RepeatKind::Repeater(grid) = &mut r.kind else { panic!("expected a Repeater") };
        grid.geometry = RepeaterGeometry::Template;
        grid.clipped = clipped;
        let area = TemplateArea { name: "Shown".into(), bounds: Rect::new(0.0, 0.0, 5.0, 10.0) };
        grid.template = RepeaterTemplate::new(vec![area]).map(Box::new);
        let mut group = clipped_by_copies(0);
        let repeat = Arc::new(Node::new(NodeId(713), NodeKind::Repeat(r)));
        group.children_mut().unwrap()[0] = repeat.clone();
        let d = doc_with(group);
        let NodeKind::Repeat(r) = &repeat.kind else { panic!("expected a Repeat") };
        let instances = r.instances(Some(&d));
        assert!(instances > 1);

        // Each instance counts the Repeat, its shown source and that source's copy.
        let drawn = 3 * instances + usize::from(clipped);
        assert!(!clip_copies_over(&d, drawn), "clipped: {clipped}");
        assert!(clip_copies_over(&d, drawn - 1), "clipped: {clipped}");
    }
}

/// The copies that a Repeater's boundary makes by distorting all its copies as one group count, and are
/// left out with the others. A Repeater that places nothing counts nothing.
#[test]
fn distorted_repeaters_in_clipping_paths_count_the_copies_of_the_distortion() {
    let three_copies = || vec![fx("distort.transform", json!({"moveH": 20, "copies": 3}))];
    for clipped in [false, true] {
        let mut repeat = distorted_repeater(710);
        let NodeKind::Repeat(r) = &mut repeat.kind else { panic!("expected a Repeat") };
        Arc::make_mut(r.source.last_mut().unwrap()).appearance.effects = three_copies();
        let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut r.kind else { panic!("expected a Repeater") };
        grid.clipped = clipped;
        grid.boundary_distortion.as_mut().unwrap().effects = three_copies();
        let instances = r.instances(None);
        assert!(instances > 1);
        let mut empty = r.clone();
        empty.source.remove(0);
        assert_eq!(empty.instances(None), 0);

        let mut group = clipped_by_copies(0);
        group.children_mut().unwrap()[0] = Arc::new(repeat);
        let mut d = doc_with(group.clone());
        // Each instance counts the Repeat and its source, four times with the copies.
        let drawn = 4 * (2 * instances + usize::from(clipped));
        assert!(!clip_copies_over(&d, drawn), "clipped: {clipped}");
        assert!(clip_copies_over(&d, drawn - 1), "clipped: {clipped}");

        let plain = clip_without_copies(group.clipping_path().unwrap());
        let NodeKind::Repeat(r) = &plain.kind else { panic!("expected a Repeat") };
        let vectorcraft_doc::RepeatKind::Repeater(grid) = &r.kind else { panic!("expected a Repeater") };
        assert_eq!(grid.boundary_distortion.as_ref().unwrap().effects, []);

        group.children_mut().unwrap()[0] = Arc::new(Node::new(NodeId(720), NodeKind::Repeat(empty)));
        d = doc_with(group);
        assert!(!clip_copies_over(&d, 0), "clipped: {clipped}");
    }
}

/// A tile reached through shared symbol or mask art counts once.
#[test]
fn pattern_tiles_count_once_through_cached_art() {
    for via_mask in [false, true] {
        let tile = patterned(710, "Tile");
        let mut d = doc_with(Node::group(NodeId(720), vec![]));
        let first = if via_mask {
            masked_square(721, tile, false)
        } else {
            add_symbol(&mut d, "Patterned", tile);
            instance(721, "Patterned", Affine::IDENTITY)
        };
        let layer = d.layers[0].id;
        d.insert(Some(layer), 1, first.clone()).unwrap();
        d.insert(Some(layer), 2, Node { id: NodeId(722), ..first }).unwrap();
        d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(clipped_by_copies(15))]));
        assert!(!clip_copies_over(&d, 16), "via mask: {via_mask}");
        assert!(clip_copies_over(&d, 15), "via mask: {via_mask}");
    }
}

/// A placed file in a tile counts only when the export writes tiles.
#[test]
fn unwritten_pattern_tiles_take_no_clip_copies() {
    let mut d = doc_with(patterned(720, "Tile"));
    let file = (Document::new(100.0, 100.0), clipped_by_copies(15));
    let placed = placed_in(&mut d, "clips-in-tile", 710, Affine::IDENTITY, file);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 1, placed.clone()).unwrap();
    let tile = Node { id: NodeId(711), ..placed };
    d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(tile)]));

    for (tiles, width) in [(false, 25.0), (true, 10.0)] {
        let before = made::LIMIT.replace(16);
        let out = bake(&d, Some((true, u64::MAX, WrittenLayers { tiles, ..ALL }))).unwrap();
        made::LIMIT.set(before);
        let art = out.placed_file_art("clips-in-tile").unwrap();
        assert_eq!(clipped_region(&art.children().unwrap()[0]).width(), width, "tiles: {tiles}");
    }
}

/// A placed file in a tile counts only when the tile is reached within the nesting limit.
#[test]
fn tiles_past_the_nesting_limit_take_no_clip_copies() {
    use vectorcraft_doc::pattern::MAX_TILE_DEPTH;

    let mut d = doc_with(patterned(720, "0"));
    let file = (Document::new(100.0, 100.0), clipped_by_copies(15));
    let placed = placed_in(&mut d, "nested-clip", 710, Affine::IDENTITY, file);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 1, placed.clone()).unwrap();
    for depth in 0..MAX_TILE_DEPTH {
        let next = patterned(721 + u64::from(depth), &(depth + 1).to_string());
        d.patterns.push(vectorcraft_doc::PatternDef::new(&depth.to_string(), vec![Arc::new(next)]));
    }
    let deepest = MAX_TILE_DEPTH.to_string();
    let tile = Node { id: NodeId(711), ..placed };
    d.patterns.push(vectorcraft_doc::PatternDef::new(&deepest, vec![Arc::new(tile)]));

    let width = |d: &Document| {
        let (out, _, _) = baked_within(d, 16);
        let art = out.placed_file_art("nested-clip").unwrap();
        clipped_region(&art.children().unwrap()[0]).width()
    };
    assert_eq!(width(&d), 25.0);
    // Starting one tile later reaches the placed file at the nesting limit.
    d.insert(Some(layer), 2, patterned(730, "1")).unwrap();
    assert_eq!(width(&d), 10.0);
}

/// The steps of a blend count like its keys, in the art it shows and in the clipping path it is.
#[test]
fn clipping_path_copies_count_in_blend_steps() {
    let spec = || vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(5), ..Default::default() };
    let blend = |a: Node, b: Node| Node::new(NodeId(730), NodeKind::Blend { children: vec![Arc::new(a), Arc::new(b)], spec: Box::new(spec()) });

    // Two keys and five steps of 16 objects.
    let mut shown = doc_with(blend(instance(731, "Clipped", Affine::IDENTITY), instance(732, "Clipped", Affine::IDENTITY)));
    add_symbol(&mut shown, "Clipped", clipped_by_copies(15));
    assert!(!clip_copies_over(&shown, 112));
    assert!(clip_copies_over(&shown, 111));

    // The blend, and four squares in each key and step.
    let mut clipped = clipped_by_copies(0);
    clipped.children_mut().unwrap()[0] = Arc::new(blend(copied_square(731, 3), copied_square(732, 3)));
    clipped.set_clips(true);
    let clipped = doc_with(clipped);
    assert!(!clip_copies_over(&clipped, 29));
    assert!(clip_copies_over(&clipped, 28));

    let square = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let plain_blend = || Arc::new(blend(square(731), square(732)));
    let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![plain_blend()], 0.0, 0.0);
    if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
        (*rows, *cols) = (1, 4);
    }
    let repeat = Node::new(NodeId(733), NodeKind::Repeat(grid));
    let mut transformed = Node::group(NodeId(733), vec![plain_blend()]);
    transformed.appearance.effects.push(fx("distort.transform", json!({"moveH": 10, "copies": 3})));
    for path in [repeat, transformed] {
        let mut clipped = clipped_by_copies(0);
        clipped.children_mut().unwrap()[0] = Arc::new(path);
        clipped.set_clips(true);
        let clipped = doc_with(clipped);
        // Four instances of the container, its blend, two keys, and five steps.
        let objects = 4 * (1 + 1 + 2 + 5);
        assert!(!clip_copies_over(&clipped, objects));
        assert!(clip_copies_over(&clipped, objects - 1));
    }

    // The steps show the hidden copies that the keys do not, in a clipping path and in shown art: a plain
    // square in each key, and the group with a plain square and four in each step.
    let key = |id: u64, hidden: Node| {
        let hidden = Node { visible: false, ..hidden };
        Node::group(NodeId(id), vec![Arc::new(hidden), Arc::new(copied_square(id + 1, 0))])
    };
    let hidden_copies = || blend(key(740, copied_square(745, 3)), key(750, copied_square(755, 3)));
    let mut clipped = clipped_by_copies(0);
    clipped.children_mut().unwrap()[0] = Arc::new(hidden_copies());
    clipped.set_clips(true);
    let steps_alone = 5 * 4;
    assert!(clip_copies_over(&doc_with(clipped), steps_alone));

    let clip_group = |id: u64| Node { id: NodeId(id), ..clipped_by_copies(3) };
    let sized_over = |doc: &Document, limit| {
        let before = made::LIMIT.replace(limit);
        let over = sized_clip_copies_pass_limit(doc, &doc.layers);
        made::LIMIT.set(before);
        over
    };
    let shown = doc_with(blend(key(740, clip_group(745)), key(750, clip_group(755))));
    assert!(sized_over(&shown, steps_alone - 1));

    let mut plain_clip = Node::group(NodeId(750), vec![Arc::new(square(751)), Arc::new(square(752))]);
    plain_clip.set_clips(true);
    let shown = doc_with(blend(key(740, clip_group(745)), plain_clip));
    // Steps that copy the nearer key keep its hidden clip group hidden. Only the keys count.
    assert!(!sized_over(&shown, 4));
    assert!(sized_over(&shown, 3));
}

/// A tile is not drawn when the object that it paints lies at the last level that draws, so it counts only
/// where the same art lies higher up, whichever of the two is reached first.
#[test]
fn pattern_tiles_painted_at_the_last_level_take_no_clip_copies() {
    use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;

    // The art of the last of `links` symbols lies at level `links` + 2, below the layer and the instance.
    let chained = |links: usize, last: Node| {
        let mut d = doc_with(instance(600, "0", Affine::IDENTITY));
        for i in 0..links - 1 {
            add_symbol(&mut d, &i.to_string(), instance(800 + i as u64, &(i + 1).to_string(), Affine::IDENTITY));
        }
        add_symbol(&mut d, &(links - 1).to_string(), last);
        d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(clipped_by_copies(15))]));
        d
    };
    assert!(!clip_copies_over(&chained(MAX_DRAWN_DEPTH - 2, patterned(999, "Tile")), 0));
    let higher = chained(MAX_DRAWN_DEPTH - 3, patterned(999, "Tile"));
    assert!(!clip_copies_over(&higher, 16));
    assert!(clip_copies_over(&higher, 15));

    let mut deep = chained(MAX_DRAWN_DEPTH - 3, instance(999, "Patterned", Affine::IDENTITY));
    add_symbol(&mut deep, "Patterned", patterned(710, "Tile"));
    assert!(!clip_copies_over(&deep, 0));
    for at in [0, 1] {
        let mut both = deep.clone();
        both.insert(Some(both.layers[0].id), at, instance(711, "Patterned", Affine::IDENTITY)).unwrap();
        assert!(!clip_copies_over(&both, 16), "at {at}");
        assert!(clip_copies_over(&both, 15), "at {at}");
    }
}

/// A count made at one level is not reused at another where the depth limit leaves out more or less of the
/// same art, whichever of the two is reached first.
#[test]
fn clip_counts_are_made_again_where_the_depth_limit_cuts_differently() {
    use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;

    let check_at = |mut d: Document, mut shared: Node, at: usize| {
        let layer = d.layers[0].id;
        d.insert(Some(layer), at, shared.clone()).unwrap();
        // The last symbol shows `shared` at the last level, too deep to draw its referenced art.
        let links = MAX_DRAWN_DEPTH - 2;
        for i in 0..links - 1 {
            add_symbol(&mut d, &i.to_string(), instance(800 + i as u64, &(i + 1).to_string(), Affine::IDENTITY));
        }
        shared.id = NodeId(999);
        add_symbol(&mut d, &(links - 1).to_string(), shared);
        assert!(!clip_copies_over(&d, 16), "at {at}");
        assert!(clip_copies_over(&d, 15), "at {at}");
    };
    // Below the deep chain, and above it.
    let check = |d: Document, shared: Node| {
        check_at(d.clone(), shared.clone(), 1);
        check_at(d, shared, 0);
    };
    let doc = || doc_with(instance(600, "0", Affine::IDENTITY));

    let mut symbols = doc();
    add_symbol(&mut symbols, "Shared", clipped_by_copies(15));
    check(symbols, instance(710, "Shared", Affine::IDENTITY));

    check(doc(), masked_square(710, clipped_by_copies(15), false));

    let mut files = doc();
    let file = (Document::new(100.0, 100.0), clipped_by_copies(15));
    let placed = placed_in(&mut files, "clips-at-depth", 710, Affine::IDENTITY, file);
    check(files, placed);
}

/// Symbols that each show the next at two levels are counted once a level, and only as deep as art draws.
#[test]
fn symbols_shown_at_many_levels_count_nothing_past_the_depth_limit() {
    let mut d = doc_with(instance(600, "0", Affine::IDENTITY));
    let last = 200;
    for i in 0..last {
        let next = |id| Arc::new(instance(id, &(i + 1).to_string(), Affine::IDENTITY));
        let deeper = Node::group(NodeId(1000 + i), vec![next(2000 + i)]);
        add_symbol(&mut d, &i.to_string(), Node::group(NodeId(3000 + i), vec![next(4000 + i), Arc::new(deeper)]));
    }
    add_symbol(&mut d, &last.to_string(), clipped_by_copies(15));
    assert!(!clip_copies_over(&d, 0));
}

/// Type 900 that shows symbol "0" as an inline graphic, whose art shows "1" in the same way, and so on up to
/// "20000", which the document does not have.
fn long_chain_of_inline_graphics() -> Document {
    let shows = |id, name: String| {
        let mut text = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "", CharStyle::default());
        text.runs = vec![vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new(name), CharStyle::default())];
        Node::new(NodeId(id), NodeKind::Text(Box::new(text)))
    };
    let mut d = doc_with(shows(900, "0".into()));
    for i in 0..20_000 {
        add_symbol(&mut d, &i.to_string(), shows(1000 + i, (i + 1).to_string()));
    }
    d
}

/// Symbols that show one another as inline graphics are looked into only as deep as art draws.
#[test]
fn a_long_chain_of_inline_graphics_is_measured() {
    assert!(measured_without_clip_copies(&long_chain_of_inline_graphics()).is_none());
}

/// What is around type reaches the art at the end of a long chain of inline graphics: the clip there opens
/// for measuring, but not below an effect that places art by its box.
#[test]
fn copying_clips_open_at_the_end_of_a_long_chain_of_inline_graphics() {
    for boxed in [false, true] {
        let mut d = long_chain_of_inline_graphics();
        add_symbol(&mut d, "20000", clipped_by_copies(2));
        if boxed {
            d.node_mut(NodeId(900)).unwrap().appearance.effects.push(fx("distort.transform", json!({"scaleH": 50})));
        }
        let opened = layers_with_open_clips(&d, &d.layers, &ClipRoom::new(100), &|_, clip| clip_without_copies(clip));
        assert_eq!(opened.symbols[20_000].art.clips(), boxed, "below an effect that places by the box: {boxed}");
    }
}

/// A document is measured without the copies in its clipping paths only when all of them do not fit, with
/// those in each place that shows a symbol, and the copies that a group makes of a clip group.
#[test]
fn documents_are_measured_without_clip_copies_past_the_limit() {
    let measured = |d: &Document, limit| {
        let before = made::LIMIT.replace(limit);
        let out = measured_without_clip_copies(d);
        made::LIMIT.set(before);
        out
    };
    let mut twice = doc_with(instance(900, "Clipped", Affine::IDENTITY));
    let layer = twice.layers[0].id;
    twice.insert(Some(layer), 1, instance(901, "Clipped", Affine::IDENTITY)).unwrap();
    add_symbol(&mut twice, "Clipped", clipped_by_copies(15));
    assert!(measured(&twice, 32).is_none());
    assert_eq!(clipped_region(&measured(&twice, 31).unwrap().symbols[0].art).width(), 10.0);

    let copied = with_effects(Node::group(NodeId(720), vec![Arc::new(clipped_by_copies(15))]), &[("distort.transform", json!({"copies": 2}))]);
    let copied = doc_with(copied);
    assert!(measured(&copied, 48).is_none());
    let fits = measured(&copied, 47).unwrap();
    assert_eq!(clipped_region(fits.node(NodeId(700)).unwrap()).width(), 10.0);
    assert_eq!(clipped_region(copied.node(NodeId(700)).unwrap()).width(), 25.0, "the document keeps its copies");
}

/// The instances of plain Repeats in the clipping paths of a document count together, at each place that
/// shows them. When they do not fit, each path clips by the first instance, and a warning says so.
#[test]
fn repeats_in_clipping_paths_keep_to_the_limit() {
    let clipped = |id: u64| {
        let square = |id, width| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, width, 10.0)), Appearance::default_art());
        let mut row = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(square(id + 1, 10.0))], 0.0, 0.0);
        if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut row.kind {
            (*rows, *cols) = (1, 4);
        }
        let row = Node::new(NodeId(id + 2), NodeKind::Repeat(row));
        let mut n = Node::group(NodeId(id), vec![Arc::new(row), Arc::new(square(id + 3, 100.0))]);
        n.set_clips(true);
        n
    };
    let width = |n: &Node| clipped_region(n).width().round();

    let mut d = doc_with(clipped(700));
    d.insert(Some(d.layers[0].id), 1, clipped(720)).unwrap();
    // Each of the four instances counts the Repeat and its square.
    for (limit, shown, lost) in [(16, 40.0, 0), (15, 10.0, 1)] {
        let (out, left_out, _) = baked_within(&d, limit);
        assert_eq!([700, 720].map(|id| width(out.node(NodeId(id)).unwrap())), [shown; 2], "limit {limit}");
        assert_eq!(left_out, lost, "limit {limit}");
    }

    let before = made::LIMIT.replace(15);
    let both = resources_left_incomplete(&d, ALL).clip_repeats;
    let layers_incomplete = layers_left_incomplete(&d, d.layers.clone(), ALL);
    let mut cut = d.clone();
    cut.remove(NodeId(720)).unwrap();
    let one = resources_left_incomplete(&cut, ALL).clip_repeats;
    let mut probe = BakeProbe { replacement: Some((cut.layers, ALL)), ..Default::default() };
    let every: LayersOf = &|_| ALL;
    let baked = bake_with(&d, Some((true, u64::MAX, every)), Some(ALL.masks), &[], None, Some(&mut probe));
    made::LIMIT.set(before);
    assert!(both.made && both.passed);
    assert!(one.made && !one.passed);
    assert!(!layers_incomplete);
    let baked = baked.unwrap();
    assert_eq!(width(baked.node(NodeId(700)).unwrap()), 10.0);
    assert!(baked.node(NodeId(720)).is_none());

    let mut twice = doc_with(instance(600, "Clipped", Affine::IDENTITY));
    twice.insert(Some(twice.layers[0].id), 1, instance(601, "Clipped", Affine::IDENTITY)).unwrap();
    add_symbol(&mut twice, "Clipped", clipped(700));
    for (limit, shown) in [(16, 40.0), (15, 10.0)] {
        assert_eq!(width(&baked_within(&twice, limit).0.symbols[0].art), shown, "limit {limit}");
        assert_eq!(clip_copies_over(&twice, limit), shown < 40.0, "limit {limit}");
    }
}

/// The copies that only an effect makes, beside a Repeat that shows one instance, do not count as those of
/// Repeats.
#[test]
fn a_repeat_with_one_instance_leaves_the_other_repeats_in_clipping_paths() {
    let clipped = |id: u64, copies: usize, cols: u32| {
        let mut row = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(copied_square(id + 1, copies))], 0.0, 0.0);
        if let vectorcraft_doc::RepeatKind::Grid { rows, cols: across, .. } = &mut row.kind {
            (*rows, *across) = (1, cols);
        }
        let art = Node::path(NodeId(id + 3), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 10.0)), Appearance::default_art());
        let mut n = Node::group(NodeId(id), vec![Arc::new(Node::new(NodeId(id + 2), NodeKind::Repeat(row))), Arc::new(art)]);
        n.set_clips(true);
        n
    };
    let mut d = doc_with(clipped(700, 50, 1));
    let one = open_copied_clips(&mut Arc::new(clipped(740, 0, 1)), false, &ClipRoom::new(100), &|_, clip| clip_without_copies(clip));
    assert!(!one, "one instance is no copy");
    d.insert(Some(d.layers[0].id), 1, clipped(720, 0, 4)).unwrap();
    // The Transform copies of an object beside or in a Repeat are baked, which counts them.
    let mut beside = clipped(760, 0, 1);
    let clip = Arc::new(Node::group(NodeId(770), vec![Arc::new(copied_square(771, 50)), beside.children().unwrap()[0].clone()]));
    beside.children_mut().unwrap()[0] = clip;
    d.insert(Some(d.layers[0].id), 2, beside).unwrap();
    // A Repeat that places nothing draws none of the Repeats in it.
    let mut unplaced = clipped(780, 0, 9);
    let source = unplaced.children().unwrap()[0].clone();
    let empty = Node::path(NodeId(785), craft_geom::PathData::default(), Appearance::default());
    let outer = vectorcraft_doc::RepeatSpec::repeater(vec![source], Arc::new(empty));
    unplaced.children_mut().unwrap()[0] = Arc::new(Node::new(NodeId(786), NodeKind::Repeat(outer)));
    d.insert(Some(d.layers[0].id), 3, unplaced).unwrap();
    let past = |d: &Document, limit| {
        let before = made::LIMIT.replace(limit);
        let past = left_clips::repeat_clip_limit(d, true, &|_| ()).passed;
        made::LIMIT.set(before);
        past
    };
    assert!(!past(&d, 8));
    assert!(past(&d, 7));

    // The steps of a blend of two such Repeats have as many objects as each key.
    let mut blended = clipped(800, 0, 4);
    let key = blended.children().unwrap()[0].clone();
    let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(5), ..Default::default() };
    let children = vec![key.clone(), Arc::new(Node { id: NodeId(810), ..(*key).clone() })];
    blended.children_mut().unwrap()[0] = Arc::new(Node::new(NodeId(811), NodeKind::Blend { children, spec: Box::new(spec) }));
    let blended = doc_with(blended);
    assert!(!past(&blended, 56));
    assert!(past(&blended, 55));
}

/// A Template Repeat in a clipping path that makes one placement counts only the Repeats in the source which
/// that placement draws.
#[test]
fn a_template_repeat_with_one_placement_counts_the_repeats_in_its_drawn_source() {
    use vectorcraft_doc::repeater::RepeaterGeometry;
    use vectorcraft_doc::repeater_template::{RepeaterTemplate, TemplateArea};
    use vectorcraft_doc::{RepeatKind, RepeatSpec};

    let square = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    for (drawn, objects) in [("Plain", 0), ("Repeated", 18)] {
        let mut nested = RepeatSpec::grid(vec![Arc::new(square(720))], 0.0, 0.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut nested.kind else { panic!("expected a Grid") };
        (*rows, *cols) = (3, 3);
        let nested = Node { name: Some("Repeated".into()), ..Node::new(NodeId(721), NodeKind::Repeat(nested)) };
        let plain = Node { name: Some("Plain".into()), ..square(722) };
        let mut r = RepeatSpec::repeater(vec![Arc::new(plain), Arc::new(nested)], Arc::new(square(723)));
        let RepeatKind::Repeater(grid) = &mut r.kind else { panic!("expected a Repeater") };
        grid.geometry = RepeaterGeometry::Template;
        // The template covers the whole boundary, so one placement fills it.
        let area = TemplateArea { name: drawn.into(), bounds: Rect::new(-5.0, -5.0, 15.0, 15.0) };
        grid.template = RepeaterTemplate::new(vec![area]).map(Box::new);
        assert_eq!(r.instances(None), 1, "{drawn}");
        let mut group = clipped_by_copies(0);
        group.children_mut().unwrap()[0] = Arc::new(Node::new(NodeId(724), NodeKind::Repeat(r)));
        let d = doc_with(group);
        let past = |limit| {
            let before = made::LIMIT.replace(limit);
            let past = left_clips::repeat_clip_limit(&d, true, &|_| ()).passed;
            made::LIMIT.set(before);
            past
        };
        // Each of the nine instances counts the Repeat and its square.
        assert!(!past(objects), "{drawn}");
        assert_eq!(past(17), objects > 17, "{drawn}");
    }
}

/// Each step of a blend counts the copies it draws of the nearer of the two keys beside it, without the
/// opacity mask of a key: those in a placed file, once for each member that the file pairs with, in an
/// ordinary clip group and in a blend in a clipping path, and the instances of Repeats. Of three steps, one
/// is nearer the first key and two take after the last.
#[test]
fn blend_steps_count_the_clip_copies_of_their_keys() {
    let blended = |id, first: Node, last: Node| {
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(3), ..Default::default() };
        Node::new(NodeId(id), NodeKind::Blend { children: vec![Arc::new(first), Arc::new(last)], spec: Box::new(spec) })
    };
    let limits = |over: &dyn Fn(usize) -> bool, copies: usize| {
        assert!(!over(copies), "{copies} copies fit");
        assert!(over(copies - 1), "{copies} copies pass a lower limit");
    };

    let mut d = doc_with(Node::group(NodeId(600), vec![]));
    let file = (Document::new(100.0, 100.0), clipped_by_copies(15));
    let first = placed_in(&mut d, "clips-in-steps", 710, Affine::IDENTITY, file);
    let last = Node { id: NodeId(711), ..first.clone() };
    let mut shared = d.clone();
    d.insert(Some(d.layers[0].id), 1, blended(720, first.clone(), last)).unwrap();
    // The square and 15 copies in each of two keys and three steps.
    limits(&|limit| written_clip_copies_over(&d, limit), 5 * 16);
    limits(&|limit| clip_copies_over(&d, limit), 5 * 16);

    // The file pairs with each of three squares, so the step nearer to it draws it three times.
    let one = Node::group(NodeId(721), vec![Arc::new(first)]);
    let three = Node::group(NodeId(722), (723..726).map(|id| Arc::new(copied_square(id, 0))).collect());
    shared.insert(Some(shared.layers[0].id), 1, blended(727, one, three)).unwrap();
    limits(&|limit| written_clip_copies_over(&shared, limit), (1 + 3) * 16);
    limits(&|limit| clip_copies_over(&shared, limit), (1 + 3) * 16);

    let key = Node { id: NodeId(730), ..clipped_by_copies(15) };
    limits(&|limit| clip_copies_over(&doc_with(blended(731, key.clone(), copied_square(732, 0))), limit), 2 * 16);
    limits(&|limit| clip_copies_over(&doc_with(blended(731, copied_square(732, 0), key.clone())), limit), 3 * 16);
    let masked = masked_square(733, key, false);
    limits(&|limit| clip_copies_over(&doc_with(blended(734, masked.clone(), copied_square(735, 0))), limit), 16);
    // A member without a partner grows out of a point, without its mask too.
    let group = |id, members: Vec<Node>| Node::group(NodeId(id), members.into_iter().map(Arc::new).collect());
    let one = group(760, vec![group(761, vec![copied_square(762, 0)])]);
    let two = group(763, vec![group(764, vec![copied_square(765, 0)]), masked]);
    limits(&|limit| clip_copies_over(&doc_with(blended(766, one.clone(), two.clone())), limit), 16);

    let mut clipped = clipped_by_copies(0);
    clipped.children_mut().unwrap()[0] = Arc::new(blended(740, copied_square(741, 15), copied_square(742, 0)));
    // The blend, 16 objects in the first key and in the step nearer to it, and one in the other key and steps.
    limits(&|limit| clip_copies_over(&doc_with(clipped.clone()), limit), 1 + 2 * 16 + 3);
    // Each step draws three groups around a square of the pair and the copies of the member without a partner,
    // 20 objects, and the one nearer the first key 15 copies more. The keys are 18 and 20.
    let one = group(770, vec![group(771, vec![copied_square(772, 15)])]);
    let two = group(773, vec![group(774, vec![copied_square(775, 0)]), group(776, vec![copied_square(777, 15)])]);
    clipped.children_mut().unwrap()[0] = Arc::new(blended(778, one, two));
    limits(&|limit| clip_copies_over(&doc_with(clipped.clone()), limit), 1 + 18 + 20 + 35 + 2 * 20);
    // The step nearer to a hidden member of a key shows it. It counts in the key as well.
    let hidden = Node { visible: false, ..copied_square(780, 15) };
    let blend = blended(781, group(782, vec![hidden]), group(783, vec![copied_square(784, 0)]));
    clipped.children_mut().unwrap()[0] = Arc::new(blend);
    limits(&|limit| clip_copies_over(&doc_with(clipped.clone()), limit), 1 + 17 + 2 + 17 + 2 * 2);

    let mut row = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(copied_square(751, 0))], 0.0, 0.0);
    let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut row.kind else { panic!("expected a Grid") };
    (*rows, *cols) = (1, 4);
    let mut repeated = clipped_by_copies(0);
    repeated.children_mut().unwrap()[0] = Arc::new(Node::new(NodeId(750), NodeKind::Repeat(row)));
    let d = doc_with(blended(752, repeated, copied_square(753, 0)));
    let repeats = |limit| {
        let before = made::LIMIT.replace(limit);
        let past = left_clips::repeat_clip_limit(&d, true, &|_| ()).passed;
        made::LIMIT.set(before);
        past
    };
    limits(&repeats, 2 * 8);
}

/// The effects of a step come from the key nearer in color, which need not be the one nearer in shape. The
/// step then counts the effects that make more copies.
#[test]
fn blend_steps_count_the_clip_copies_of_the_key_nearer_in_color() {
    let square = |id, copies: usize| {
        let mut n = copied_square(id, 0);
        n.appearance.effects.push(fx("distort.transform", json!({"moveH": 1, "copies": copies})));
        Arc::new(n)
    };
    let keys = vec![square(701, 3), square(702, 0)];
    for (color_shift, sides, steps) in [(0.0, [[1, 0], [0, 2]], 4 + 1 + 1), (100.0, [[1, 0], [2, 0]], 4 + 4 + 4)] {
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(3), color_shift, ..Default::default() };
        assert_eq!(vectorcraft_doc::blend::blend_steps_by_side(&keys, &spec), [sides], "shift {color_shift}");
        let mut clipped = clipped_by_copies(0);
        let blend = NodeKind::Blend { children: keys.clone(), spec: Box::new(spec) };
        clipped.children_mut().unwrap()[0] = Arc::new(Node::new(NodeId(703), blend));
        let d = doc_with(clipped);
        // The blend, its keys and the steps.
        let copies = 1 + 4 + 1 + steps;
        assert!(!clip_copies_over(&d, copies), "shift {color_shift}");
        assert!(clip_copies_over(&d, copies - 1), "shift {color_shift}");
    }
}

/// A step takes the only fill of its keys whole, with the copies that the fill makes, whichever key has it. A
/// stroke grows into the steps from the last key alone.
#[test]
fn blend_steps_count_the_clip_copies_of_a_fill_or_stroke_that_one_key_has() {
    let bare = |id| Node { appearance: Appearance::default().into(), ..copied_square(id, 0) };
    let stroked = |id| {
        let mut n = copied_square(id, 3);
        let effects = n.appearance.items[0].effects().to_vec();
        let mut stroke = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
        stroke.effects = effects;
        n.appearance.items = vec![AppearanceItem::Stroke(stroke)];
        n
    };
    // Of three steps, one is nearer the first key.
    let cases = [
        ("fill first", copied_square(701, 3), bare(702), 3 * 4),
        ("fill last", bare(701), copied_square(702, 3), 3 * 4),
        ("stroke first", stroked(701), bare(702), 4 + 2),
        ("stroke last", bare(701), stroked(702), 3 * 4),
    ];
    for (what, first, last, steps) in cases {
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(3), ..Default::default() };
        let mut clipped = clipped_by_copies(0);
        let blend = NodeKind::Blend { children: vec![Arc::new(first), Arc::new(last)], spec: Box::new(spec) };
        clipped.children_mut().unwrap()[0] = Arc::new(Node::new(NodeId(703), blend));
        let d = doc_with(clipped);
        let copies = 1 + 4 + 1 + steps;
        assert!(!clip_copies_over(&d, copies), "{what}");
        assert!(clip_copies_over(&d, copies - 1), "{what}");
    }
}

/// An instance counts the copies in the art that it shows: not in an object that its overrides take to 0%
/// opacity, and in one that they bring back. A clipping path beside it keeps its Repeat within the limit.
#[test]
fn symbol_overrides_decide_which_clip_copies_count() {
    let clipped = |id: u64, opacity: f32| {
        let mut row = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(copied_square(id + 1, 0))], 0.0, 0.0);
        let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut row.kind else { panic!("expected a Grid") };
        (*rows, *cols) = (1, 4);
        let art = Node::path(NodeId(id + 3), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 10.0)), Appearance::default_art());
        let mut n = Node::group(NodeId(id), vec![Arc::new(Node::new(NodeId(id + 2), NodeKind::Repeat(row))), Arc::new(art)]);
        n.set_clips(true);
        n.opacity = opacity;
        n
    };
    // Four instances of the Repeat and its square.
    const ROW: usize = 8;
    for (opacity, over, shown) in [(1.0, None, ROW), (1.0, Some(0.0), 0), (0.0, None, 0), (0.0, Some(1.0), ROW)] {
        let mut shows = instance(600, "Switched", Affine::IDENTITY);
        if over.is_some() {
            shows.extras_mut().symbol_overrides =
                vec![vectorcraft_doc::symbol_overrides::SymbolOverride { path: vec![0], opacity: over, ..Default::default() }];
        }
        let mut d = doc_with(shows);
        add_symbol(&mut d, "Switched", Node::group(NodeId(650), vec![Arc::new(clipped(700, opacity)), Arc::new(copied_square(710, 0))]));
        d.insert(Some(d.layers[0].id), 1, clipped(720, 1.0)).unwrap();
        for (limit, width) in [(ROW + shown, 40.0), (ROW + shown - 1, 10.0)] {
            let (out, _, _) = baked_within(&d, limit);
            let region = clipped_region(out.node(NodeId(720)).unwrap()).width();
            assert!((region - width).abs() < 1e-6, "{opacity} with {over:?} in {limit}: {region}, not {width}");
        }
    }
}

/// An object that the guides of 9-slice scaling draw in several cells counts the copies in its mask once in
/// each, and once where the instance is not resized.
#[test]
fn nine_slice_cells_count_the_clip_copies_that_they_draw() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let solid = masked_square(710, clipped_by_copies(15), false);
    let mut art = solid.clone();
    art.appearance.set_fill(gradient.clone());
    let wide = |id, scale: f64| instance(id, "Wide", Affine::new([scale, 0.0, 0.0, 1.0, 0.0, 0.0]));
    // An override can give an object the gradient that the cells draw one by one.
    let mut overridden = wide(600, 3.0);
    let filled = vectorcraft_doc::symbol_overrides::SymbolOverride { fill: Some(gradient), ..Default::default() };
    overridden.extras_mut().symbol_overrides = vec![filled];
    let cases = [(wide(600, 1.0), &art, 1), (wide(600, 3.0), &art, 9), (wide(600, 3.0), &solid, 1), (overridden, &solid, 9)];
    for (i, (shows, art, cells)) in cases.into_iter().enumerate() {
        let mut d = doc_with(shows);
        add_symbol(&mut d, "Wide", art.clone());
        d.set_symbol_nine_slice("Wide", Some(Default::default()));
        assert!(!clip_copies_over(&d, cells * 16), "case {i}: {cells} cells fit");
        assert!(clip_copies_over(&d, cells * 16 - 1), "case {i}: {cells} cells pass a lower limit");
    }

    // An instance in the center cell of another is resized with it, and can lose its own center.
    let outer = |ids_and_scales: &[(u64, f64)]| {
        let mut d = doc_with(Node::group(NodeId(600), vec![]));
        for &(id, scale) in ids_and_scales {
            let n = instance(id, "Outer", Affine::new([scale, 0.0, 0.0, 1.0, 0.0, 0.0]));
            d.insert(Some(d.layers[0].id), 0, n).unwrap();
        }
        add_symbol(&mut d, "Wide", art.clone());
        let inner = instance(720, "Wide", Affine::new([1.0, 0.0, 0.0, 1.0, 45.0, 45.0]));
        let square = Node::path(NodeId(721), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
        add_symbol(&mut d, "Outer", Node::group(NodeId(722), vec![Arc::new(square), Arc::new(inner)]));
        for name in ["Wide", "Outer"] {
            d.set_symbol_nine_slice(name, Some(Default::default()));
        }
        (0..1000).find(|&limit| !clip_copies_over(&d, limit)).unwrap()
    };
    let (small, large) = (outer(&[(601, 0.6)]), outer(&[(601, 3.0)]));
    assert_eq!((small, large), (6 * 16, 9 * 16));
    for both in [[(601, 0.6), (602, 3.0)], [(601, 3.0), (602, 0.6)]] {
        assert_eq!(outer(&both), small + large);
    }
}

/// Where the copies do not fit, a painted clipping path is measured with those of its effects, and with one
/// instance of its Repeat only when the export keeps one.
#[test]
fn painted_clips_are_measured_with_the_copies_that_an_export_keeps() {
    let mut row = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(copied_square(701, 0))], 0.0, 0.0);
    let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut row.kind else { panic!("expected a Grid") };
    (*rows, *cols) = (1, 4);
    let mut repeated = Node::group(NodeId(703), vec![Arc::new(Node::new(NodeId(702), NodeKind::Repeat(row))), Arc::new(copied_square(704, 0))]);
    repeated.set_clips(true);
    // The fill of the group paints the shape of its Repeat.
    repeated.appearance = Appearance::default_art().into();
    let mut d = doc_with(repeated.clone());
    d.insert(Some(d.layers[0].id), 1, Node { id: NodeId(720), ..clipped_by_copies(15) }).unwrap();
    // An export writes nothing of a group at 0% opacity, so its Repeat takes no room.
    d.insert(Some(d.layers[0].id), 2, Node { id: NodeId(730), opacity: 0.0, ..repeated }).unwrap();
    // The Repeat makes 8 objects and the effect 16.
    for (limit, widths) in [(8, [40.0, 25.0]), (7, [10.0, 25.0])] {
        let before = made::LIMIT.replace(limit);
        let measured = measured_layers_without_clip_copies(&d, &d.layers, HiddenClips::LeftOut);
        made::LIMIT.set(before);
        let (measured, clips) = measured.unwrap();
        for (id, width) in [703, 720].into_iter().zip(widths) {
            let region = clipped_region(measured.node(NodeId(id)).unwrap()).width();
            assert!((region - width).abs() < 1e-6, "{id} in {limit}: {region}, not {width}");
            let n = d.node(NodeId(id)).unwrap();
            let alone = clips.art(false, n);
            let region = clipped_region(alone.as_ref().unwrap_or(n)).width();
            assert!((region - width).abs() < 1e-6, "{id} alone in {limit}: {region}, not {width}");
        }
    }
}

/// A tile used in two layers of which the export writes different art counts once, with the masks that only
/// one of the layers has written, whichever of the two comes first.
#[test]
fn tiles_in_layers_written_differently_count_where_most_is_written() {
    let square = |id| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()));
    let mut row = vectorcraft_doc::RepeatSpec::grid(vec![square(701)], 0.0, 0.0);
    let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut row.kind else { panic!("expected a Grid") };
    (*rows, *cols) = (1, 4);
    let row = Arc::new(Node::new(NodeId(702), NodeKind::Repeat(row)));
    let mut clipped = Node::group(NodeId(703), vec![row, square(704)]);
    clipped.set_clips(true);

    let mut d = doc_with(patterned(710, "Masked tile"));
    let layer = d.add_layer(None);
    d.insert(Some(layer), 0, patterned(711, "Masked tile")).unwrap();
    d.patterns.push(vectorcraft_doc::PatternDef::new("Masked tile", vec![Arc::new(masked_square(705, clipped, false))]));
    let width = |limit, masked: usize| {
        let written = |l: &Node| WrittenLayers { masks: l.id == d.layers[masked].id, ..ALL };
        let before = made::LIMIT.replace(limit);
        let out = bake_document_placing_symbols_by_layer(&d, true, &written);
        made::LIMIT.set(before);
        let out = out.as_ref().unwrap_or(&d);
        let mask = out.pattern("Masked tile").unwrap().art[0].extras().mask.as_ref().unwrap();
        clipped_region(&mask.art).width().round()
    };
    for masked in [0, 1] {
        // Four instances of the Repeat and its square, counted once.
        assert_eq!((width(8, masked), width(7, masked)), (40.0, 10.0), "masks in layer {masked}");
    }
}

/// The tile of a pattern that only the hidden one of two layers shows is baked for an export that writes
/// hidden objects in that layer alone, whichever of the two comes first.
#[test]
fn tiles_that_only_one_layer_has_written_are_baked() {
    for hidden in [0, 1] {
        let mut d = doc_with(patterned(710, "None"));
        d.add_layer(None);
        let layer = d.layers[hidden].id;
        d.insert(Some(layer), 0, patterned(711, "Tile")).unwrap();
        Arc::make_mut(&mut d.layers[hidden]).visible = false;
        d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(moved_square(800))]));
        let written = |l: &Node| WrittenLayers { hidden: !l.visible, hidden_objects: !l.visible, ..ALL };
        let out = bake_document_placing_symbols_by_layer(&d, true, &written);
        assert!(out.is_some_and(|d| tile_moved(&d, "Tile")), "layer {hidden} is hidden");
    }
}

/// With room for one distorted Repeater, a hidden one in a tile takes nothing from the shown one beside it
/// where the export writes hidden objects only in a layer that does not show the tile. Where that layer shows
/// the tile too, the hidden one, which comes first, takes the room.
#[test]
fn a_hidden_repeater_in_a_tile_is_charged_only_where_a_layer_has_it_written() {
    for shown in [false, true] {
        let mut d = doc_with(patterned(700, "Tile"));
        let layer = d.add_layer(None);
        if shown {
            d.insert(Some(layer), 0, patterned(701, "Tile")).unwrap();
        }
        d.node_mut(layer).unwrap().visible = false;
        let hidden = Node { visible: false, ..distorted_repeater(900) };
        d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(hidden), Arc::new(distorted_repeater(910))]));
        let room = repeater_cost(&d, &distorted_repeater(910));
        let written = |l: &Node| WrittenLayers { hidden: !l.visible, hidden_objects: !l.visible, ..ALL };
        let out = with_repeater_allowance(room, || bake_document_placing_symbols_by_layer(&d, true, &written)).unwrap();
        let live: Vec<bool> = out.patterns[0].art.iter().map(|n| matches!(n.kind, NodeKind::Repeat(_))).collect();
        assert_eq!(live, [!shown, shown], "in the hidden layer: {shown}");
    }
}

/// The size of a file counts the copies in what shows: a hidden clip group and a pattern tile count only
/// for the rest. A Repeat without instances counts its source, which a crop can show.
#[test]
fn sizes_count_the_clip_copies_of_shown_art() {
    let over = |d: &Document| {
        let before = made::LIMIT.replace(15);
        let over = [clip_copies_pass_limit(d, &d.layers), sized_clip_copies_pass_limit(d, &d.layers)];
        made::LIMIT.set(before);
        over
    };
    let shown = clipped_by_copies(15);
    assert_eq!(over(&doc_with(shown.clone())), [true, true]);
    assert_eq!(over(&doc_with(Node { visible: false, ..shown.clone() })), [true, false]);

    let mut tiled = doc_with(patterned(720, "Tile"));
    tiled.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(shown.clone())]));
    assert_eq!(over(&tiled), [true, false]);

    let empty = Node::path(NodeId(721), craft_geom::PathData::default(), Appearance::default());
    let none = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(shown)], Arc::new(empty));
    assert_eq!(none.instances(None), 0);
    assert_eq!(over(&doc_with(Node::new(NodeId(722), NodeKind::Repeat(none)))), [true, true]);
}

#[test]
fn sizes_skip_the_clip_copies_on_top_level_template_layers() {
    let mut d = doc_with(clipped_by_copies(15));
    let NodeKind::Layer { template, .. } = &mut Arc::make_mut(&mut d.layers[0]).kind else { panic!("expected a layer") };
    *template = true;
    let before = made::LIMIT.replace(15);
    let over = sized_clip_copies_pass_limit(&d, &d.layers);
    made::LIMIT.set(before);
    assert!(!over);
    assert!(clip_copies_over(&d, 15));
}

/// Hidden art that the export omits and whose copies do not fit loses the copies in its own clipping paths
/// only: those of a symbol drawn inline in type stay.
#[test]
fn omitted_art_past_the_limit_leaves_the_clip_copies_of_written_art() {
    let mut text = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "", CharStyle::default());
    text.runs = vec![vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("Clipped"), CharStyle::default())];
    let mut d = doc_with(Node::new(NodeId(600), NodeKind::Text(Box::new(text))));
    add_symbol(&mut d, "Clipped", clipped_by_copies(2));
    d.insert(Some(d.layers[0].id), 1, Node { visible: false, ..clipped_by_copies(50) }).unwrap();

    let (out, left_out, _) = baked_within(&d, 20);
    assert_eq!(left_out, 0);
    assert_eq!(clipped_region(out.node(NodeId(700)).unwrap()).width(), 10.0, "the hidden clip group");
    assert_eq!(clipped_region(&out.symbols[0].art).width(), 12.0, "the symbol in type");
}

/// Copies that do not fit in an opacity mask take the copies out of the clipping paths that stay live in the
/// other art, as that of a symbol drawn inline in type does, and leave the next instance as it is, only when
/// the export writes masks. A clipping path whose copies fit is baked to its region, which keeps them.
#[test]
fn a_mask_that_is_left_out_past_the_limit_leaves_the_written_art() {
    let mut d = doc_with(masked_square(950, instance(970, "Many", craft_geom::Affine::IDENTITY), false));
    add_symbol(&mut d, "Clipped", clipped_by_copies(2));
    add_symbol(&mut d, "Many", copied_square(800, 50));
    add_symbol(&mut d, "Few", copied_square(810, 5));
    let mut text = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "", CharStyle::default());
    text.runs = vec![vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("Clipped"), CharStyle::default())];
    let layer = d.layers[0].id;
    d.insert(Some(layer), 1, clipped_by_copies(2)).unwrap();
    d.insert(Some(layer), 2, instance(960, "Few", craft_geom::Affine::IDENTITY)).unwrap();
    d.insert(Some(layer), 3, Node::new(NodeId(600), NodeKind::Text(Box::new(text)))).unwrap();
    for (masks, width) in [(true, 10.0), (false, 12.0)] {
        let (before, lost) = (made::LIMIT.replace(20), art_left_out());
        let out = bake(&d, Some((true, u64::MAX, WrittenLayers { masks, ..ALL })));
        made::LIMIT.set(before);
        let out = out.expect("something is baked");
        assert!(mask_art(out.node(NodeId(950)).unwrap()).0, "the mask keeps its instance, masks: {masks}");
        assert_eq!(clipped_region(&out.symbols[0].art).width(), width, "the symbol, masks: {masks}");
        let name = inline_symbols(out.node(NodeId(600)).unwrap()).next().unwrap();
        let drawn = clipped_region(&out.symbols.iter().find(|s| s.name == name).unwrap().art).width();
        // Type of 12 pt draws the square of 10 pt 1.2 times as large, and the two copies stay 1 pt apart there.
        let kept = if masks { 10.0 } else { 10.0 + 2.0 / 1.2 };
        assert!((drawn - kept).abs() < 1e-9, "the symbol that the type draws is {drawn} wide, masks: {masks}");
        let baked = out.node(NodeId(700)).unwrap();
        assert_eq!(clipped_region(baked).width(), 12.0, "the clip group, masks: {masks}");
        assert!(!needs_bake(baked), "the clip group, masks: {masks}");
        assert_eq!(is_instance(&out, 960), masks, "masks: {masks}");
        assert_eq!(art_left_out() > lost, masks, "masks: {masks}");
    }
}

/// A hidden object in the clipping path of written art that does not fit still takes the copies out of the
/// clipping paths there.
#[test]
fn a_refusal_in_a_clipping_path_counts_for_the_art_it_clips() {
    let hidden = Node { visible: false, ..copied_square(901, 50) };
    let left_live = || {
        left_clips::note_left();
        None
    };
    let noted = [false, true].map(|clipping| left_clips::noting_left(|| with_clipping_path(clipping, || made::omitted(&hidden, left_live))).1);
    assert_eq!(noted, [false, true]);
}

/// A document opened for measuring shows all the members of its copying clip groups, those of symbols too,
/// and type keeps the size of the symbols it shows inline.
#[test]
fn copying_clips_open_without_changing_inline_graphics() {
    let mut clipped = clipped_by_copies(2);
    clipped.children_mut().unwrap()[1] =
        Arc::new(Node::path(NodeId(702), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 10.0)), Appearance::default_art()));
    let mut d = doc_with(clipped.clone());
    add_symbol(&mut d, "Clipped", clipped);
    let opened = layers_with_open_clips(&d, &d.layers, &ClipRoom::new(100), &|_, clip| clip_without_copies(clip));
    let group = opened.node(NodeId(700)).unwrap();
    assert!(!group.clips() && !opened.symbols[0].art.clips());
    assert_eq!(group.geometric_bounds().unwrap().width(), 100.0);
    assert_eq!(opened.inline_art_bounds("Clipped"), d.inline_art_bounds("Clipped"));
    assert!(d.inline_art_bounds("Clipped").unwrap().width() < 100.0);
}

/// A clip that opens is told whether a group around it paints its shape: through other groups and a placed
/// file, but not as a member that another clipping path clips.
#[test]
fn opened_clips_tell_whether_a_group_around_them_paints_their_shape() {
    let opened = |d: &Document| {
        let told = std::cell::RefCell::new(vec![]);
        let open = |painted, clip: &Arc<Node>| {
            told.borrow_mut().push(painted);
            clip_without_copies(clip)
        };
        layers_with_open_clips(d, &d.layers, &ClipRoom::new(100), &open);
        told.into_inner()
    };
    let group = |id, look: &Appearance, members: Vec<Node>| {
        let mut n = Node::group(NodeId(id), members.into_iter().map(Arc::new).collect());
        n.appearance = look.clone().into();
        n
    };
    let (plain, fill) = (Appearance::default(), Appearance::default_art());
    let clipped = clipped_by_copies(2);
    for (look, painted) in [(&plain, false), (&fill, true)] {
        let within = group(720, look, vec![group(721, &plain, vec![clipped.clone()])]);
        assert_eq!(opened(&doc_with(within)), [painted]);

        let mut around = group(722, &plain, vec![copied_square(723, 0), clipped.clone()]);
        around.set_clips(true);
        assert_eq!(opened(&doc_with(group(724, look, vec![around]))), [false]);

        let mut d = doc_with(Node::group(NodeId(600), vec![]));
        let file = (Document::new(100.0, 100.0), clipped.clone());
        let placed = placed_in(&mut d, "clip-in-painted-group", 710, Affine::IDENTITY, file);
        d.insert(Some(d.layers[0].id), 1, group(725, look, vec![placed])).unwrap();
        assert_eq!(opened(&d), [painted]);

        // The group is in a placed file that nothing around it paints, and holds another file.
        let mut d = doc_with(Node::group(NodeId(600), vec![]));
        let mut outer = Document::new(100.0, 100.0);
        let file = (Document::new(100.0, 100.0), clipped.clone());
        let inner = placed_in(&mut outer, "inner-clip", 711, Affine::IDENTITY, file);
        // Mounting the outer file reads the inner one again, under this name.
        let NodeKind::PlacedDocument(p) = &inner.kind else { panic!("a placed document") };
        let mounted = PlacedDocument { key: "placed:holds-painted-group/inner-clip".into(), ..(**p).clone() };
        let art = Node::group(NodeId(0), vec![Arc::new(clipped.clone())]);
        let read = (Document::new(100.0, 100.0), art, Rect::new(0.0, 0.0, 100.0, 100.0));
        vectorcraft_doc::placed_document::prime(&mounted, outer.images["inner-clip"].bytes.clone(), read);
        let placed = placed_in(&mut d, "holds-painted-group", 710, Affine::IDENTITY, (outer, group(726, look, vec![inner])));
        d.insert(Some(d.layers[0].id), 1, placed).unwrap();
        assert_eq!(opened(&d), [painted]);
    }
}

/// Type `id` that shows each of `graphics` inline, twice the size of its characters.
fn showing_inline(id: u64, graphics: Vec<vectorcraft_doc::InlineArt>) -> Node {
    let mut text = TextObject::point(Point::new(10.0, 40.0), "A", CharStyle::default());
    text.xf = craft_geom::Affine::scale(2.0);
    text.runs.extend(graphics.into_iter().map(|art| vectorcraft_doc::TextRun::inline(art, CharStyle::default())));
    Node::new(NodeId(id), NodeKind::Text(Box::new(text)))
}

/// The symbols that type `n` shows inline in `d`, each with the box of its art where the type draws it.
fn inline_art(d: &Document, n: &Node) -> Vec<(String, Rect)> {
    let NodeKind::Text(t) = &n.kind else { panic!("expected type") };
    let t = d.inline_resolved(t);
    let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    let shown = laid.inlines.iter().map(|graphic| {
        let name = t.runs[graphic.run].inline.as_ref().unwrap().symbol.clone();
        let mut art = Node::clone(&d.symbols.iter().find(|s| s.name == name).unwrap().art);
        d.inline_placement(&name, t.xf * graphic.xf).place(&mut art);
        (name, art.geometric_bounds().unwrap())
    });
    shown.collect()
}

/// Type shows the art of an inline graphic with the effects in it applied at the size the type gives it, as
/// the canvas does: a Transform effect moves the scaled art its 100 pt. Graphics of the same size share one
/// symbol, and the symbol of the document keeps its art.
#[test]
fn placing_symbols_bakes_the_art_of_inline_graphics_at_their_size() {
    use vectorcraft_doc::InlineArt;
    let small = InlineArt { scale: 0.5, ..InlineArt::new("S") };
    let mut d = doc_with(showing_inline(900, vec![InlineArt::new("S"), InlineArt::new("S"), small]));
    add_symbol(&mut d, "S", moved_square(800));

    let out = bake_document_placing_symbols(&d, true, ALL).unwrap();
    let unmoved = inline_art(&d, d.node(NodeId(900)).unwrap());
    let shown = inline_art(&out, out.node(NodeId(900)).unwrap());
    assert_eq!((unmoved.len(), shown.len()), (3, 3));
    for ((_, before), (name, after)) in unmoved.iter().zip(&shown) {
        assert!(near_rect(*after, *before + craft_geom::Vec2::new(100.0, 0.0)), "{name}: {before:?} to {after:?}");
    }
    assert_eq!(shown[0].0, shown[1].0);
    assert_ne!(shown[0].0, shown[2].0);
    assert_eq!(out.symbols.len(), 3);
    assert_eq!(out.symbols[0].art.appearance.effects.len(), 1);
}

/// Inline graphics of symbols with different natural sizes get separate baked art even when they share the source art.
#[test]
fn inline_graphics_of_symbols_with_shared_art_bake_separately() {
    use vectorcraft_doc::{InlineArt, SYMBOL_SIZES, Symbol};

    // Both graphics fit the same cap height, so the type scales the larger symbol half as much.
    let mut d = doc_with(showing_inline(900, vec![InlineArt::new("Small"), InlineArt::new("Large")]));
    let art = Arc::new(moved_square(800));
    d.symbols.push(Symbol { name: "Small".into(), art: art.clone(), dynamic: false });
    d.symbols.push(Symbol { name: "Large".into(), art, dynamic: false });
    d.unknown.insert(SYMBOL_SIZES.into(), json!({"Small": [20, 20], "Large": [40, 40]}));

    let out = bake_document_placing_symbols(&d, true, ALL).unwrap();
    let names: Vec<_> = inline_symbols(out.node(NodeId(900)).unwrap()).collect();
    assert_eq!(names.len(), 2);
    assert_ne!(names[0], names[1]);
    assert!(names.iter().all(|name| out.symbols.iter().skip(d.symbols.len()).any(|s| s.name == *name)));
}

/// Generating a symbol for an inline graphic leaves a separate graphic of a missing symbol unresolved.
#[test]
fn baking_inline_graphics_keeps_missing_symbols_missing() {
    use vectorcraft_doc::InlineArt;

    let mut d = doc_with(showing_inline(900, vec![InlineArt::new("S"), InlineArt::new("S 1")]));
    add_symbol(&mut d, "S", moved_square(800));

    let out = bake_document_placing_symbols(&d, true, ALL).unwrap();
    let names: Vec<_> = inline_symbols(out.node(NodeId(900)).unwrap()).collect();
    assert_eq!(names.len(), 2);
    assert_ne!(names[0], "S");
    assert_eq!(names[1], "S 1");
    assert!(out.symbols.iter().all(|s| s.name != names[1]));
}

/// Inline graphics at different positions keep separate baked art when a nested mask stays in place.
#[test]
fn inline_graphics_with_an_unlinked_mask_bake_at_each_position() {
    use vectorcraft_doc::{InlineArt, OpacityMask};

    let text = showing_inline(900, vec![InlineArt::new("S"), InlineArt::new("S")]);
    let mut d = doc_with(text);
    let mut art = moved_square(800);
    let mut mask = OpacityMask::new(moved_square(801), false);
    mask.linked = false;
    art.extras_mut().mask = Some(Box::new(mask));
    add_symbol(&mut d, "S", Node::group(NodeId(802), vec![Arc::new(art)]));

    let out = bake_document_placing_symbols(&d, true, ALL).unwrap();
    let names: Vec<_> = inline_symbols(out.node(NodeId(900)).unwrap()).collect();
    assert_eq!(names.len(), 2);
    assert!(names.iter().all(|name| *name != "S"));
    assert_ne!(names[0], names[1]);
}

/// Inline graphics share baked art only when their effects move with them.
#[test]
fn inline_graphics_with_page_position_effects_bake_at_each_position() {
    use vectorcraft_doc::InlineArt;

    let cases = [
        (crate::addons::halftone::HALFTONE, false),
        ("video.deinterlace", false),
        ("pixelate.colorHalftone", true),
        ("sketch.halftonePattern", true),
    ];
    for (id, shares) in cases {
        for layer in ["object", "fill", "stroke"] {
            let mut art = moved_square(800);
            let look = &mut art.appearance;
            let effects = match layer {
                "fill" => &mut look.fill_mut().unwrap().effects,
                "stroke" => &mut look.stroke_mut().unwrap().effects,
                _ => &mut look.effects,
            };
            effects.push(fx(id, json!({})));
            let mut d = doc_with(showing_inline(900, vec![InlineArt::new("S"), InlineArt::new("S")]));
            add_symbol(&mut d, "S", art);

            let out = bake_document_placing_symbols(&d, true, ALL).unwrap();
            let names: Vec<_> = inline_symbols(out.node(NodeId(900)).unwrap()).collect();
            assert_eq!(names.len(), 2);
            assert!(names.iter().all(|name| *name != "S"), "{id} on {layer}");
            assert_eq!(names[0] == names[1], shares, "{id} on {layer}");
        }
    }
}

/// A collapsed inline graphic leaves the placed and dropped art allowances alone.
#[test]
fn a_collapsed_inline_graphic_spends_no_placed_art_allowance() {
    let mut d = Document::new(100.0, 100.0);
    add_symbol(&mut d, "S", moved_square(800));
    let placing = Rc::new(placing_no_symbols(ALL));
    let counts = (5, 7);
    let _restore = Restore(
        PLACING.with(|p| p.replace(Some(placing.clone()))),
        PLACED_NODES.replace(counts.0),
        DROPPED_NODES.replace(counts.1),
        LEVEL.get(),
        UNWRITTEN.get(),
        COUNTING.get(),
        CLIPPING_PATH.get(),
        DRAWN_HEIGHTS.with(|heights| heights.take()),
    );
    let placement = d.inline_placement("S", craft_geom::Affine::scale_non_uniform(1.0, 0.0));

    assert!(graphics::symbol_for(&mut d, &placing, "S", placement).is_none());
    assert_eq!((PLACED_NODES.get(), DROPPED_NODES.get()), counts);
}

/// A discarded bake removes the inline symbols it adds and keeps those made before it.
#[test]
fn discarding_a_bake_removes_its_inline_symbols_and_sizes() {
    use vectorcraft_doc::InlineArt;

    let mut d = Document::new(100.0, 100.0);
    add_symbol(&mut d, "S", moved_square(800));
    d.unknown.insert(vectorcraft_doc::SYMBOL_SIZES.into(), json!({"S": [30, 20]}));
    let placing = Rc::new(Placing { symbols: HashSet::from(["S".into()]), ..placing_no_symbols(ALL) });
    let _restore = Restore(PLACING.with(|p| p.replace(Some(placing.clone()))), 0, 0, 0, false, false, false, OnceCell::new());
    let show = |d: &mut Document, scale| {
        let text = showing_inline(900, vec![InlineArt { scale, ..InlineArt::new("S") }]);
        let baked = graphics::bake_inline_graphics(d, &text).unwrap();
        inline_symbols(&baked).next().unwrap().to_owned()
    };
    let kept = show(&mut d, 1.0);
    let attempt = copies::ImageAdditions::start(&d);
    let dropped = show(&mut d, 0.5);
    assert_ne!(dropped, kept);
    assert!(d.inline_art_bounds(&dropped).is_some());
    let natural = d.symbol_natural_xf("S");
    assert_eq!([&kept, &dropped].map(|name| d.symbol_natural_xf(name)), [natural; 2]);
    attempt.discard(&mut d);

    assert_eq!(d.symbols.len(), 2);
    assert_eq!(d.inline_art_bounds(&dropped), None);
    assert_eq!([&kept, &dropped].map(|name| d.symbol_natural_xf(name)), [natural, craft_geom::Affine::IDENTITY]);
    assert_eq!(placing.graphics.borrow().len(), 1);
    assert!(!placing.graphic_objects.borrow().contains_key(&dropped));
    assert_eq!(show(&mut d, 1.0), kept);
}

/// The copies in an inline graphic that is in written art and in the art of an opacity mask that the export
/// leaves out count as written art and as omitted art, whichever is baked first.
#[test]
fn an_inline_graphic_counts_as_omitted_art_in_an_omitted_mask() {
    use vectorcraft_doc::InlineArt;

    for mask_first in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        add_symbol(&mut d, "S", copied_square(800, 50));
        let placing = Rc::new(Placing { symbols: HashSet::from(["S".into()]), ..placing_no_symbols(ALL) });
        let _restore = Restore(PLACING.with(|p| p.replace(Some(placing.clone()))), 0, 0, 0, false, false, false, OnceCell::new());
        let room = UNWRITTEN_MASKS_LEFT.replace(Some(1_000));
        made::Counts::default().put_back();
        let text = showing_inline(900, vec![InlineArt::new("S")]);
        for in_mask in [mask_first, !mask_first] {
            let _mask = in_mask.then(|| UnwrittenMask::enter().unwrap());
            assert!(graphics::bake_inline_graphics(&mut d, &text).is_some());
        }
        let made::Counts { instances: (written, omitted), .. } = made::Counts::now();
        made::Counts::default().put_back();
        UNWRITTEN_MASKS_LEFT.set(room);
        assert!(written > 0, "mask first: {mask_first}");
        assert_eq!(written, omitted, "mask first: {mask_first}");
    }
}

/// Type that paints as the clipping path of a clip group draws its inline graphics with that paint, so they
/// show baked art. Those of type without a paint, or in a clip group that is a clipping path itself, draw
/// nothing and keep their symbol.
#[test]
fn placing_symbols_bakes_the_inline_graphics_of_type_that_paints_as_a_clipping_path() {
    let square = |id| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art()));
    let clipped = |id, mut clip: Node| {
        clip.set_clipping_path(true);
        Node::new(NodeId(id), NodeKind::Group { children: vec![Arc::new(clip), square(id + 1)], clip: true })
    };
    for (painted, clips, own) in [(true, false, true), (false, false, false), (true, true, false)] {
        let mut text = showing_inline(900, vec![vectorcraft_doc::InlineArt::new("S")]);
        if let NodeKind::Text(t) = &mut text.kind {
            for run in &mut t.runs {
                run.style.fill = if painted { Paint::solid(Color::BLACK) } else { Paint::None };
            }
        }
        let mut group = clipped(910, text);
        if clips {
            group = clipped(920, group);
        }
        let mut d = doc_with(group);
        add_symbol(&mut d, "S", moved_square(800));

        let out = bake_document_placing_symbols(&d, true, ALL).unwrap_or_else(|| d.clone());
        let text = out.node(NodeId(900)).unwrap();
        let what = format!("painted: {painted}, in a clipping path: {clips}");
        assert!(text.is_clipping_path(), "{what}");
        let name = inline_symbols(text).next().unwrap();
        assert_eq!(name != "S", own, "{what}");
        let art = &out.symbols.iter().find(|s| s.name == name).unwrap().art;
        assert_eq!(art.appearance.effects.is_empty(), own, "{what}");
    }
}

/// The type in the art of a symbol that other type shows inline shows its own graphics baked too.
#[test]
fn placing_symbols_bakes_inline_graphics_in_inline_graphics() {
    use vectorcraft_doc::InlineArt;
    let mut d = doc_with(showing_inline(900, vec![InlineArt::new("Outer")]));
    add_symbol(&mut d, "Inner", moved_square(800));
    add_symbol(&mut d, "Outer", showing_inline(801, vec![InlineArt::new("Inner")]));

    let out = bake_document_placing_symbols(&d, true, ALL).unwrap();
    let shown = |n: &Node| {
        let name = inline_symbols(n).next().unwrap().to_string();
        out.symbols.iter().find(|s| s.name == name).unwrap()
    };
    let outer = shown(out.node(NodeId(900)).unwrap());
    assert_ne!(outer.name, "Outer");
    let inner = shown(&outer.art);
    assert_ne!(inner.name, "Inner");
    assert!(inner.art.appearance.effects.is_empty());

    // The type in the art and the square that it shows take two objects from the limit.
    for (most, own) in [(1, false), (2, true)] {
        let out = bake(&d, Some((true, most, ALL))).unwrap_or_else(|| d.clone());
        let name = inline_symbols(out.node(NodeId(900)).unwrap()).next().unwrap();
        let shown = &out.symbols.iter().find(|s| s.name == name).unwrap().art;
        assert_eq!(inline_symbols(shown).next().unwrap() != "Inner", own, "room for {most} objects");
    }
}

/// Inline graphics take their art from the objects that the art of symbol instances can have, and one that
/// does not fit keeps the symbol it shows.
#[test]
fn inline_graphics_keep_to_the_limit_on_placed_art() {
    let mut d = doc_with(showing_inline(900, vec![vectorcraft_doc::InlineArt::new("S")]));
    add_symbol(&mut d, "S", moved_square(800));
    for (most, own) in [(0, false), (1, true)] {
        let out = bake(&d, Some((true, most, ALL))).unwrap_or_else(|| d.clone());
        let name = inline_symbols(out.node(NodeId(900)).unwrap()).next().unwrap();
        assert_eq!(name != "S", own, "room for {most} objects");
    }
}

/// Hidden instances that the export omits have their own allowance for copies.
#[test]
fn copies_in_omitted_instances_leave_room_for_visible_instances() {
    let copying = |id, visible, copies| {
        let mut n = offset_instance(id, "Square");
        n.visible = visible;
        n.appearance.effects.push(fx("distort.transform", json!({"moveH": 1, "copies": copies})));
        n
    };
    let mut d = doc_with(copying(900, false, 50));
    add_symbol(&mut d, "Square", Node::path(NodeId(800), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 1, copying(901, false, 50)).unwrap();
    d.insert(Some(layer), 2, copying(902, true, 2)).unwrap();

    let before = made::LIMIT.replace(20);
    let layers = WrittenLayers { hidden_objects: false, ..ALL };
    let out = bake(&d, Some((true, u64::MAX, layers)));
    made::LIMIT.set(before);
    let out = out.unwrap();

    for id in [900, 901] {
        let n = out.node(NodeId(id)).unwrap();
        assert!(matches!(n.kind, NodeKind::SymbolInstance { .. }), "hidden instance {id} exceeds the allowance");
    }
    let visible = out.node(NodeId(902)).unwrap();
    assert!(matches!(visible.kind, NodeKind::Group { .. }), "the visible instance fits");
}

/// The outlines of type have the art of its inline graphics, which the faces of a 3D effect leave out, and that of
/// its color glyphs, which the faces draw in one paint.
#[test]
fn type_with_graphics_or_color_glyphs_has_more_than_one_look() {
    use vectorcraft_doc::{InlineArt, TextRun};
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colr_family, colr_font};
    vectorcraft_text::FontDb::global().add_font(colr_font(false).expect("the test font builds"));
    let style = CharStyle { font_family: colr_family(false).into(), font_style: "Regular".into(), size: 40.0, ..CharStyle::default() };
    let of = |runs: Vec<TextRun>| {
        let mut t = TextObject::point(Point::new(20.0, 60.0), "", style.clone());
        t.runs = runs;
        Node::new(NodeId(1), NodeKind::Text(Box::new(t)))
    };
    let letters = || TextRun::new("I", style.clone());
    let graphic = || TextRun::inline(InlineArt::new("Dot"), style.clone());
    let color = TextRun::new(COLOUR_CHAR.to_string(), style.clone());
    let cases = [
        ("letters", vec![letters()], false),
        ("letters and a graphic", vec![letters(), graphic()], true),
        ("a graphic", vec![graphic()], true),
        ("a color glyph", vec![color], true),
    ];
    for (what, runs, more) in cases {
        assert_eq!(paints_type_in_more_than_one_look(&of(runs)), more, "{what}");
    }

    let mut framed = of(vec![letters()]);
    let NodeKind::Text(t) = &mut framed.kind else { panic!("type") };
    t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 70.0)) };
    assert!(!paints_type_in_more_than_one_look(&framed), "a frame without paint");
    let NodeKind::Text(t) = &mut framed.kind else { panic!("type") };
    t.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::rgb8(0, 128, 0)), Paint::None, 0.0)));
    assert!(paints_type_in_more_than_one_look(&framed), "a painted frame");

    // Characters without paint, and a fill of the type itself.
    let NodeKind::Text(t) = &mut framed.kind else { panic!("type") };
    t.runs[0].style.fill = Paint::None;
    framed.appearance = Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), Paint::None, 0.0).into();
    assert!(paints_type_in_more_than_one_look(&framed), "a painted frame around letters in the type's own fill");
    let NodeKind::Text(t) = &mut framed.kind else { panic!("type") };
    t.type_path_paint = None;
    assert!(!paints_type_in_more_than_one_look(&framed), "letters in the type's own fill alone");
}

/// The strokes that a writer draws share the limit on what the effects in brush art make: art that no
/// longer fits stays as it is and counts for the warning. A stroke drawn again counts once. Art without
/// effects isn't touched.
#[test]
fn brush_art_of_all_strokes_shares_one_limit() {
    let d = doc_with(copied_square(900, 1));
    let baker = BrushArtBaker::default();
    let square = |x: f64| {
        let mut n = copied_square(0, 50);
        n.transform(Affine::translate((x, 0.0)), false);
        vec![n]
    };
    let plain = || {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        vec![Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look)]
    };
    let (before, lost) = (made::LIMIT.replace(80), art_left_out());
    let measured = [0.0, 20.0].map(|x| baker.measure(&d, square(x)).iter().map(Node::count).sum::<usize>());
    let counts = [0.0, 0.0, 20.0, 0.0].map(|x| baker.bake(&d, square(x)).iter().map(Node::count).sum::<usize>());
    baker.measure(&d, square(40.0));
    // The same square with other effects is another stroke.
    let other = baker.bake(&d, vec![copied_square(0, 60)]).iter().map(Node::count).sum::<usize>();
    let untouched = baker.bake(&d, plain());
    let lost_here = art_left_out();
    let mut e = d.clone();
    e.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: Arc::new(copied_square(910, 1)) });
    let elsewhere = baker.bake(&e, square(60.0)).iter().map(Node::count).sum::<usize>();
    assert_eq!(art_left_out() - lost_here, 1);
    let placed = baker.bake(&e, vec![Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY })]);
    made::LIMIT.set(before);
    assert!(!matches!(placed[0].kind, NodeKind::SymbolInstance { .. }), "the symbols of the other document count: {placed:?}");
    assert!(counts[0] > 50, "{counts:?}");
    assert_eq!(counts, [counts[0], counts[0], 1, counts[0]], "only the copies of the second stroke don't fit");
    assert_eq!(measured, [counts[0]; 2], "measuring takes nothing");
    assert_eq!(other, 1, "the copies of the other effect don't fit");
    assert_eq!(art_left_out() - lost, 3, "the strokes that didn't fit");
    assert_eq!(elsewhere, 1, "another document shares the limit");
    assert_eq!(untouched, plain());
}

/// The reach of live effects in brush art is their distance at the size of each copy: a half-size stamp is
/// offset as far as a whole one. It counts for a stroke in a group and in the art of a symbol too, and a
/// stamped symbol counts with the effects in its own art. Art without effects adds nothing.
#[test]
fn live_effects_in_brush_art_reach_past_the_stroke() {
    use vectorcraft_brush::{Brush, BrushKind, BrushLookup, Scatter};
    let square = |effects: Vec<Effect>| {
        let mut n = Node::path(
            NodeId(0),
            shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        n.appearance.effects = effects;
        n
    };
    let offset = || square(vec![fx("path.offsetPath", json!({"offset": 40}))]);
    let stamp = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Stamp".into(), xf: Affine::IDENTITY });
    let line = || {
        let path = shapes::line(Point::new(100.0, 200.0), Point::new(140.0, 200.0));
        let mut n = Node::path(NodeId(1), path, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
        n.appearance.stroke_mut().unwrap().brush = Some("Stamps".into());
        n
    };
    let reach = |art: Node, size: f64, n: Node| {
        let mut d = doc_with(square(vec![]));
        d.symbols.extend([symbol("Stamp", offset()), symbol("Line", line())]);
        vectorcraft_brush::store(
            &mut d,
            &[Brush { name: "Stamps".into(), kind: BrushKind::Scatter(Scatter { art, size: (size, size), ..Default::default() }) }],
        );
        let (baker, symbols, brushes) = (BrushArtBaker::default(), d.symbol_boxes(), BrushLookup::default());
        let (reach, past_path) = (baker.reach(&symbols, &brushes, &n), baker.reach_past_paths(&symbols, &brushes, &n));
        // The path has no width, so the distance from it is up to half the stroke more.
        assert!(
            if reach == 0.0 { past_path == 0.0 } else { (past_path - reach - 0.25).abs() < 0.3 },
            "{past_path} past the path, {reach} past the box"
        );
        reach
    };
    // The stroke is 1 pt wide, and its box can end at the ends of the line.
    let near = |got: f64, want: f64, what: &str| assert!((got - want).abs() < 0.6, "{what}: {got}, not {want}");
    near(reach(offset(), 100.0, line()), 44.5, "a whole stamp");
    near(reach(offset(), 50.0, line()), 42.0, "a half-size stamp");
    // A brush places a symbol by its origin, here a corner of the square, and not by the middle of its art.
    near(reach(stamp, 100.0, line()), 49.5, "a stamped symbol");
    near(reach(offset(), 100.0, Node::group(NodeId(2), vec![Arc::new(line())])), 44.5, "a group");
    let instance = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "Line".into(), xf: Affine::IDENTITY });
    near(reach(offset(), 100.0, instance), 44.5, "a symbol instance");
    assert_eq!(reach(square(vec![]), 100.0, line()), 0.0, "art without effects");
    assert_eq!(reach(offset(), 100.0, square(vec![])), 0.0, "an object without a brush");
}

#[test]
fn anchors_in_baked_brush_art_use_the_reach_budget() {
    use vectorcraft_brush::{Brush, BrushKind, BrushLookup, Scatter, piece_size, stroke_pieces_within};

    let mut art =
        Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    art.appearance.effects.push(fx("distort.zigZag", json!({"size": 2, "ridges": 100, "points": "corner"})));
    let mut d = doc_with(art.clone());
    let brush = Brush { name: "Stamps".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) };
    vectorcraft_brush::store(&mut d, std::slice::from_ref(&brush));
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    look.stroke_mut().unwrap().brush = Some(brush.name.clone());
    let path = |y| shapes::line(Point::new(100.0, y), Point::new(140.0, y));
    let first = Arc::new(Node::path(NodeId(1), path(200.0), look.clone()));
    let second = Arc::new(Node::path(NodeId(2), path(220.0), look.clone()));
    let group = Node::group(NodeId(3), vec![first.clone(), second]);
    let (baker, symbols, brushes) = (BrushArtBaker::default(), d.symbol_boxes(), BrushLookup::default());

    let mut plain_left = usize::MAX;
    let mut plain_box = |path: &_, stroke: &_, left: &mut usize| brushes.box_along(&symbols, path, stroke, left);
    assert!(matches!(crate::brush_box::brush_art_box(&d, &group, &mut plain_left, &mut plain_box), Some(Some(_))));
    let plain_cost = usize::MAX - plain_left;
    let mut piece_left = usize::MAX;
    let pieces = stroke_pieces_within(&d, &brush, &path(200.0).to_bezpath(), look.stroke().unwrap(), &mut piece_left);
    let plain_piece_cost = usize::MAX - piece_left;
    assert!(plain_piece_cost > 0);
    let baked = baker.measure(&d, pieces);
    let baked_nodes = baked.iter().map(Node::count_with_masks).sum::<usize>();
    let budget = plain_cost + baked_nodes + 1;
    assert!(baked.iter().map(piece_size).sum::<usize>() > budget);

    let mut group_left = budget;
    assert_eq!(baker.reach_past_paths_within(&symbols, &brushes, &group, &mut group_left), UNMEASURED_REACH);
    let mut first_left = budget;
    let reach = baker.reach_past_paths_within(&symbols, &brushes, &first, &mut first_left);
    assert!(reach > 0.0 && reach < UNMEASURED_REACH, "{reach}");

    for mut left in [0, plain_piece_cost] {
        let start = left;
        assert_eq!(baker.reach_past_paths_within(&symbols, &brushes, &first, &mut left), UNMEASURED_REACH, "budget {start}");
    }
}

/// A line at `y` with the brush `Stamps`.
fn stamped_line(y: f64) -> Node {
    let path = shapes::line(Point::new(100.0, y), Point::new(140.0, y));
    let mut n = Node::path(NodeId(1), path, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
    n.appearance.stroke_mut().unwrap().brush = Some("Stamps".into());
    n
}

/// Stores the Art brush `Stamps` of a square with 50 copies, each 1 pt to the right of the one before.
fn store_stamps(d: &mut Document) {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind};
    let art = ArtBrush { art: copied_square(0, 50), ..Default::default() };
    vectorcraft_brush::store(d, &[Brush { name: "Stamps".into(), kind: BrushKind::Art(art) }]);
}

/// The strokes whose reach is measured share a limit on what the effects in their brush art make, apart
/// from that of the strokes written. One that no longer fits can reach anywhere, and one measured again
/// takes nothing more.
#[test]
fn measuring_the_reach_of_many_strokes_makes_no_more_than_the_limit() {
    let mut d = doc_with(copied_square(900, 1));
    store_stamps(&mut d);
    let (boxes, brushes) = (d.symbol_boxes(), vectorcraft_brush::BrushLookup::default());
    let before = made::LIMIT.replace(80);
    let baker = BrushArtBaker::default();
    let lost = art_left_out();
    let measured = [200.0, 220.0, 200.0].map(|y| baker.reach(&boxes, &brushes, &stamped_line(y)));
    let baked = baker.bake(&d, vec![copied_square(0, 50)])[0].count();
    let culling = BrushArtBaker::default();
    let past_paths = [200.0, 220.0, 200.0].map(|y| culling.reach_past_paths(&boxes, &brushes, &stamped_line(y)));
    let lost = art_left_out() - lost;
    made::LIMIT.set(before);
    assert!((measured[0] - 50.0).abs() < 1.0, "the last copy is 50 pt past the line: {measured:?}");
    assert_eq!(measured, [measured[0], vectorcraft_doc::MAX_COORD, measured[0]]);
    assert!((past_paths[0] - 50.0).abs() < 1.5, "the last copy is 50 pt past the path: {past_paths:?}");
    assert_eq!(past_paths, [past_paths[0], UNMEASURED_REACH, past_paths[0]]);
    assert!(baked > 50, "measuring takes nothing from what is written: {baked}");
    assert_eq!(lost, 0, "measuring leaves nothing out");
}

/// The strokes looked at for an incomplete effect share a limit on what the effects in their brush art make,
/// apart from that of the strokes written. The copies of one that no longer fits are the last made, and the
/// strokes past the limit count without a look at where they show.
#[test]
fn looking_for_incomplete_effects_in_many_strokes_makes_no_more_than_the_limit() {
    const COPIES: usize = 50;
    let d = doc_with(copied_square(900, 1));
    let stroke = |x: f64| {
        let mut n = copied_square(0, COPIES);
        n.transform(Affine::translate((x, 0.0)), false);
        n
    };
    let before = made::LIMIT.replace(80);
    let baker = BrushArtBaker::default();
    let (lost, counted, mut asked) = (art_left_out(), crate::incomplete_brush_art(), 0);
    crate::distort::COPIES_MADE.set(0);
    for x in 0..20 {
        baker.note_incomplete(&d, &stroke(20.0 * f64::from(x)), || {
            asked += 1;
            false
        });
    }
    let made = crate::distort::COPIES_MADE.get();
    let (lost, counted) = (art_left_out() - lost, crate::incomplete_brush_art() - counted);
    let baked = baker.bake(&d, vec![stroke(0.0)])[0].count();
    made::LIMIT.set(before);
    assert!((COPIES..=2 * COPIES).contains(&made), "only the first stroke fits in the limit: {made} copies");
    assert_eq!((counted, asked), (19, 0), "strokes past the limit, and how many were asked where they show");
    assert!(baked > COPIES, "looking takes nothing from what is written: {baked}");
    assert_eq!(lost, 0, "looking leaves nothing out");
}

/// Brush art is looked for in a symbol that shows itself, in its own art or through another symbol, as in
/// any other: one without a brush adds no reach, and a brush is found from each symbol that shows it.
#[test]
fn live_brush_art_is_looked_for_in_symbols_that_show_themselves() {
    let brushes = vectorcraft_brush::BrushLookup::default();
    let mut d = doc_with(copied_square(900, 1));
    store_stamps(&mut d);
    let group = |members: Vec<Node>| Node::group(NodeId(2), members.into_iter().map(Arc::new).collect());
    let show = |name: &str| instance(3, name, Affine::IDENTITY);
    add_symbol(&mut d, "Loop", group(vec![copied_square(0, 1), show("Loop")]));
    add_symbol(&mut d, "There", group(vec![copied_square(0, 1), show("Back")]));
    add_symbol(&mut d, "Back", group(vec![copied_square(0, 1), show("There")]));
    add_symbol(&mut d, "Brushed", group(vec![stamped_line(200.0), show("Through")]));
    add_symbol(&mut d, "Through", group(vec![copied_square(0, 1), show("Brushed")]));
    let boxes = d.symbol_boxes();
    let names = ["Loop", "There", "Back", "Through", "Brushed"];
    let found = names.map(|name| draws_live_brush_art(&boxes, &brushes, &show(name)));
    assert_eq!(found, [false, false, false, true, true], "{names:?}");
    assert_eq!(BrushArtBaker::default().reach(&boxes, &brushes, &show("Loop")), 0.0);
}

/// Measuring brush art leaves the count of the blends whose steps were left out as it was, and baking it
/// adds to it.
#[test]
fn measuring_brush_art_counts_no_lost_blend_steps() {
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let shape = |id: u64, x: f64| ring(id, x, vectorcraft_doc::ShapeMode::Subtract, blue);
    let pieces = || vec![three_steps(&shape(820, 0.0), &shape(830, 200.0))];
    let (d, baker) = (doc_with(copied_square(900, 1)), BrushArtBaker::default());
    let before = blend_steps_left_out();
    with_repeater_allowance(0, || baker.measure(&d, pieces()));
    assert_eq!(blend_steps_left_out(), before);
    with_repeater_allowance(0, || baker.bake(&d, pieces()));
    assert_eq!(blend_steps_left_out(), before + 1);
}

/// Measuring brush art leaves the allowance for images as it was, also when the art is an image whose colors
/// are adjusted. Baking the art takes that image from it.
#[test]
fn measuring_brush_art_takes_no_image_from_the_allowance() {
    use crate::render_allowance::{Allowance, with_allowance};
    use vectorcraft_brush::{Brush, BrushKind, BrushLookup, Scatter};

    let images = adjusted_image_blend();
    let photo = || images.node(NodeId(830)).unwrap().clone();
    let mut d = doc_with(copied_square(900, 1));
    d.images = images.images.clone();
    let kind = BrushKind::Scatter(Scatter { art: photo(), ..Default::default() });
    vectorcraft_brush::store(&mut d, &[Brush { name: "Stamps".into(), kind }]);
    let (baker, symbols, brushes, line) = (BrushArtBaker::default(), d.symbol_boxes(), BrushLookup::default(), stamped_line(200.0));
    let one = Allowance { images: 1, pixels: 1, refused: false };
    let left = |work: &dyn Fn()| with_allowance(one, work).1;
    assert_eq!(left(&|| drop(baker.measure(&d, vec![photo()]))), one, "the art alone");
    assert_eq!(left(&|| assert!(baker.reach(&symbols, &brushes, &line) < vectorcraft_doc::MAX_COORD)), one, "past the box");
    assert_eq!(left(&|| assert!(baker.reach_past_paths(&symbols, &brushes, &line) < UNMEASURED_REACH)), one, "past the path");
    assert_eq!(left(&|| drop(baker.bake(&d, vec![photo()]))), Allowance { images: 0, pixels: 0, refused: false }, "baked");
}

/// An effect left incomplete in brush art counts once for the warning, in a stamped symbol too, and not when
/// the art is only measured.
#[test]
fn an_incomplete_effect_in_brush_art_counts_once_it_is_baked() {
    let mut art = copied_square(0, 2);
    art.appearance.effects.push(fx("plugin.test.effects.absent", json!({})));
    let mut d = doc_with(copied_square(900, 1));
    d.symbols.push(symbol("Stamp", art.clone()));
    let stamp = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Stamp".into(), xf: Affine::IDENTITY });
    for (what, piece) in [("a path", art), ("a symbol instance", stamp)] {
        let baker = BrushArtBaker::default();
        let before = crate::incomplete_bakes();
        let brush_before = crate::incomplete_brush_art();
        let measured = baker.measure(&d, vec![piece.clone()]);
        assert_eq!(crate::incomplete_bakes(), before, "{what}, measured");
        assert_eq!(crate::incomplete_brush_art(), brush_before, "{what}, measured");
        let baked = baker.bake(&d, vec![piece]);
        assert_eq!(crate::incomplete_bakes(), before + 1, "{what}, baked");
        assert_eq!(crate::incomplete_brush_art(), brush_before + 1, "{what}, baked");
        let boxes = |pieces: &[Node]| pieces.iter().map(Node::geometric_bounds).collect::<Vec<_>>();
        assert_eq!(boxes(&measured), boxes(&baked), "{what}");
    }
}

/// Hide color adjustments on art that takes plate ink. The mask keeps its own colors and adjustments.
#[test]
fn hiding_adjustments_keeps_them_in_opacity_masks() {
    let green = || fx("adjust.hueSaturation", json!({"hue": 120}));
    let mut square = copied_square(0, 50);
    square.appearance.effects.push(green());
    square.appearance.items[0].effects_mut().push(green());
    let mask = with_effects(copied_square(0, 0), &[("adjust.hueSaturation", json!({"hue": 120}))]);
    let masked = square.with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true))));
    let mut framed = type_node(0);
    let NodeKind::Text(t) = &mut framed.kind else { panic!("type") };
    let mut frame = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    frame.effects.push(green());
    t.type_path_paint = Some(Box::new(frame));
    let mut group = Node::group(NodeId(0), vec![Arc::new(masked), Arc::new(framed)]);
    crate::hide_adjustments(&mut group);
    let [masked, framed] = &group.children().unwrap()[..] else { panic!("two objects") };
    let fill = masked.appearance.items[0].effects();
    let shown = [&masked.appearance.effects[0], &fill[1], &fill[0]].map(|e| e.visible);
    assert_eq!(shown, [false, false, true], "the object's adjustment, the fill's adjustment and the Transform effect");
    assert!(crate::has_adjustment(&masked.extras().mask.as_ref().unwrap().art), "the art of its mask");
    let NodeKind::Text(t) = &framed.kind else { panic!("type") };
    assert!(!t.type_path_paint.as_ref().unwrap().effects[0].visible, "the frame of type");
}

#[test]
fn baking_brush_art_keeps_the_document_symbol_of_an_inline_graphic() {
    if skip_without_craft_fonts() {
        return;
    }
    let mut d = Document::new(100.0, 100.0);
    add_symbol(&mut d, "S", moved_square(800));
    let text = showing_inline(901, vec![vectorcraft_doc::InlineArt::new("S")]);
    let stamp = instance(902, "S", Affine::IDENTITY);
    let group = Node::group(NodeId(900), vec![Arc::new(text), Arc::new(stamp)]);
    let baked = BrushArtBaker::default().bake(&d, vec![group]);
    let [text, stamp] = &baked[0].children().unwrap()[..] else { panic!("type and a stamp") };
    assert_eq!(inline_symbols(text).collect::<Vec<_>>(), [d.symbols[0].name.as_str()]);
    assert!(!matches!(stamp.kind, NodeKind::SymbolInstance { .. }), "the stamp was baked");
}

/// Strokes whose art lies elsewhere count apart toward the limits, whatever the art is made of.
#[test]
fn the_brush_art_of_two_strokes_counts_apart() {
    let image = |x: f64| {
        let kind = NodeKind::Image(Box::new(vectorcraft_doc::ImageObject {
            key: "k".into(),
            width: 10,
            height: 10,
            xf: Affine::translate((x, 0.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        }));
        Node::new(NodeId(0), kind)
    };
    let instance = |x: f64| Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::translate((x, 0.0)) });
    let text = |x: f64| Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(x, 0.0), "Ab", CharStyle::default()))));
    let path = |x: f64| Node::path(NodeId(0), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default());
    let kinds: [(&str, &dyn Fn(f64) -> Node); _] = [("an image", &image), ("a symbol instance", &instance), ("type", &text), ("a path", &path)];
    for (what, make) in kinds {
        let key = |xs: &[f64]| brush_art::key(&xs.iter().map(|x| make(*x)).collect::<Vec<_>>());
        assert_eq!(key(&[0.0, 20.0]), key(&[0.0, 20.0]), "{what}, drawn again");
        assert_ne!(key(&[0.0, 20.0]), key(&[5.0, 25.0]), "{what} in another place");
        assert_ne!(key(&[0.0, 20.0]), key(&[0.0]), "{what} once less");
        let with = |params: serde_json::Value| {
            let mut n = make(0.0);
            n.appearance.effects = vec![fx("distort.transform", params)];
            brush_art::key(&[n])
        };
        assert_ne!(with(json!({"copies": 1})), with(json!({"copies": 2})), "{what} with other effects");
    }
    let closed = path(0.0);
    let mut open = closed.clone();
    open.path_data_mut().unwrap().subpaths[0].closed = false;
    assert_ne!(brush_art::key(&[closed]), brush_art::key(&[open]), "open and closed paths");

    let regular = text(0.0);
    let mut large = regular.clone();
    let NodeKind::Text(t) = &mut large.kind else { panic!("type") };
    t.runs[0].style.size *= 2.0;
    assert_ne!(brush_art::key(&[regular]), brush_art::key(&[large]), "different type sizes");
}

/// Baking an image with a color adjustment makes a new image, which the document of the writer doesn't
/// have: the piece holds its pixels.
#[test]
fn a_recolored_image_in_brush_art_holds_its_pixels() {
    let mut d = Document::new(100.0, 100.0);
    let png = craft_image_codecs::Image::from_raw(
        1,
        1,
        craft_image_codecs::ChannelLayout::Rgba,
        craft_image_codecs::SampleType::U8,
        vec![200, 40, 40, 255],
    )
    .unwrap();
    let png = craft_image_codecs::encode(&png, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    d.images.insert("k".into(), vectorcraft_doc::ImageBlob::new("image/png", png));
    let mut n = Node::new(
        NodeId(0),
        NodeKind::Image(Box::new(vectorcraft_doc::ImageObject {
            key: "k".into(),
            width: 1,
            height: 1,
            xf: Affine::scale(20.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    n.appearance.effects.push(fx("adjust.hueSaturation", json!({"hue": 120})));
    let baked = BrushArtBaker::default().bake(&d, vec![Node::group(NodeId(0), vec![Arc::new(n)])]);
    let mut keys = vec![];
    baked[0].walk(&mut |n| {
        if let NodeKind::Image(im) = &n.kind {
            assert!(d.image_blob(im).is_some(), "{}", im.key);
            keys.push(im.key.clone());
        }
    });
    assert!(keys.len() == 1 && keys[0] != "k", "{keys:?}");
}
