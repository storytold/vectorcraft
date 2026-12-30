//! Pathfinder panel operations on groups and compound shapes with a live Pathfinder effect, a
//! geometry effect or hidden members: they take part as the shapes that show, as the canvas draws them.

use craft_geom::{Rect, shapes};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::stroke_geometry::stretched::HAIRLINE;
use vectorcraft_doc::{Appearance, AppearanceItem, Effect, Node, NodeKind};

use crate::cmd::pathops::{node_path, operated_leaves, shown_pf_leaves};
use crate::*;

include!("support/pathfinder_effects.rs");

/// The shapes that a Shape Mode takes from `n`, which holds no inline graphics.
fn shape_count(n: &Node) -> usize {
    crate::cmd::pathops::shape_count(&vectorcraft_doc::Document::new(800.0, 600.0), n, crate::cmd::OperandTaker::ShapeMode)
}

fn area(n: &Node) -> f64 {
    let (path, rule) = node_path(n).unwrap();
    craft_pathops::area(&path, rule).abs()
}

/// The area `op` gives, or why it gives none.
fn area_of(s: &mut Session, op: &str) -> std::result::Result<f64, String> {
    run(s, op).map(|n| area(&n)).map_err(|e| e.to_string())
}

#[track_caller]
fn assert_area(got: std::result::Result<f64, String>, want: f64) {
    let got = got.unwrap();
    assert!((got - want).abs() < 1.0, "{got}, want {want}");
}

/// A group from 0 to 150 whose Subtract effect leaves its back member's part from 0 to 50.
fn cut_group(s: &mut Session) -> NodeId {
    let back = bar(s, 0.0, 100.0, red());
    let front = bar(s, 50.0, 150.0, blue());
    group(s, &[back, front], "pathfinder.subtract")
}

/// Among other objects a group is the one shape its effect leaves, with that shape's paint, so the
/// parts the effect removes are neither added nor subtracted.
#[test]
fn a_group_among_other_objects_takes_part_as_its_effect_leaves_it() {
    let mut s = session();
    let g = cut_group(&mut s);
    let far = bar(&mut s, 200.0, 300.0, yellow());
    select(&mut s, &[g, far]);
    assert_area(area_of(&mut s, "unite"), 15_000.0);

    let mut s = session();
    let g = cut_group(&mut s);
    let over = bar(&mut s, 25.0, 40.0, yellow());
    select(&mut s, &[g, over]);
    let n = run(&mut s, "minusFront").unwrap();
    assert_area(Ok(area(&n)), 3_500.0);
    assert_eq!(n.appearance.fill_paint(), red());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, g).appearance.effects.len(), 1, "Undo brings the live group back");
}

/// A group with an effect inside the selected group is one of the shapes the operation combines.
#[test]
fn a_nested_group_takes_part_as_its_effect_leaves_it() {
    for (op, want) in [("unite", 5_000.0), ("exclude", 2_500.0), ("intersect", 2_500.0)] {
        let mut s = session();
        let inner = cut_group(&mut s);
        let front = bar(&mut s, 0.0, 25.0, yellow());
        select(&mut s, &[inner, front]);
        s.execute("object.group", &json!({})).unwrap();
        assert_area(area_of(&mut s, op), want);
    }
}

/// Divide cuts the shapes the effect leaves: the front member it removes gives no piece.
#[test]
fn divide_makes_no_piece_of_what_the_effect_removes() {
    let mut s = session();
    let g = cut_group(&mut s);
    let over = bar(&mut s, 25.0, 75.0, yellow());
    select(&mut s, &[g, over]);
    let made = run(&mut s, "divide").unwrap();
    let mut pieces: Vec<(Paint, f64)> = made.children().unwrap().iter().map(|c| (c.appearance.fill_paint(), area(c).round())).collect();
    pieces.sort_by(|a, b| a.1.total_cmp(&b.1).then((a.0 == yellow()).cmp(&(b.0 == yellow()))));
    assert_eq!(pieces, [(red(), 2_500.0), (yellow(), 2_500.0), (yellow(), 2_500.0)]);
}

/// A hidden effect and a Trap effect leave the members as they are.
#[test]
fn a_hidden_effect_and_a_trap_effect_leave_the_members() {
    for (effect, visible) in [("pathfinder.subtract", false), ("pathfinder.trap", true)] {
        let mut s = session();
        let (back, front) = (bar(&mut s, 0.0, 100.0, red()), bar(&mut s, 50.0, 150.0, blue()));
        select(&mut s, &[back, front]);
        s.execute("object.group", &json!({})).unwrap();
        let g = s.doc().unwrap().selection.objects[0];
        add_effect(&mut s, g, effect, visible);
        assert!(operated_leaves(&s.doc().unwrap().doc, &node(&s, g)).is_none(), "{effect}");
        let far = bar(&mut s, 200.0, 300.0, yellow());
        select(&mut s, &[g, far]);
        assert_area(area_of(&mut s, "unite"), 25_000.0);
    }
}

/// A compound shape with Crop draws nothing: it adds nothing to Unite, Intersect with it is empty,
/// and alone it is refused with the reason. An error leaves the document as it was.
#[test]
fn an_object_its_effect_leaves_nothing_of_is_an_operand_without_area() {
    let mut s = session();
    let (a, b) = (bar(&mut s, 0.0, 100.0, red()), bar(&mut s, 50.0, 150.0, red()));
    let gone = compound(&mut s, &[a, b], "add", red(), "pathfinder.crop");
    let over = bar(&mut s, 100.0, 200.0, yellow());
    let before = s.doc().unwrap().doc.clone();

    select(&mut s, &[gone, over]);
    let e = area_of(&mut s, "intersect").unwrap_err();
    assert!(e.contains("empty result"), "{e}");
    let e = area_of(&mut s, "minusFront").unwrap_err();
    assert!(e.contains("empty result"), "nothing is left at the back: {e}");
    select(&mut s, &[gone]);
    for op in ["unite", "minusFront", "intersect", "exclude", "divide", "trim", "merge", "crop", "outline", "minusBack", "trap"] {
        let e = area_of(&mut s, op).unwrap_err();
        assert!(e.contains("effects of the selected art leave nothing"), "{op}: {e}");
    }
    assert_eq!(s.doc().unwrap().doc, before);

    select(&mut s, &[gone, over]);
    assert_area(area_of(&mut s, "unite"), 10_000.0);
}

/// A group with a Pathfinder effect around a Shaper group that has one too and shows no face draws
/// nothing: Intersect leaves it out, original shapes included.
#[test]
fn a_shaper_group_without_a_face_takes_no_part() {
    let mut s = session();
    let originals = bar(&mut s, 0.0, 100.0, red());
    let shaper = group(&mut s, &[originals], "pathfinder.add");
    edit(&mut s, shaper, |n| n.extras_mut().shaper = Some(Box::default()));
    let around = group(&mut s, &[shaper], "pathfinder.add");
    let (a, b) = (bar(&mut s, 100.0, 200.0, yellow()), bar(&mut s, 150.0, 250.0, yellow()));
    select(&mut s, &[around, a, b]);
    assert_area(area_of(&mut s, "intersect"), 5_000.0);
}

/// A compound shape's pieces have its fill, opacity and blend mode: with Outline, the outlines of a
/// ring take part filled, the hole included, as on the canvas.
#[test]
fn a_compound_shapes_pieces_have_its_paint_and_transparency() {
    let mut s = session();
    let (outer, hole) = frame(&mut s);
    let ring = compound(&mut s, &[outer, hole], "subtract", red(), "pathfinder.outline");
    edit(&mut s, ring, |n| (n.opacity, n.blend) = (0.5, vectorcraft_color::BlendMode::Multiply));
    select(&mut s, &[ring]);
    let made = run(&mut s, "divide").unwrap();
    let pieces = made.children().unwrap();
    assert_area(Ok(pieces.iter().map(|c| area(c)).sum()), 10_000.0);
    for c in pieces {
        assert_eq!((c.appearance.fill_paint(), c.opacity, c.blend), (red(), 0.5, vectorcraft_color::BlendMode::Multiply));
    }
}

/// The stroke Outline gives a compound shape's area lies among the shape's own fills and strokes
/// where its contents slot says.
#[test]
fn a_compound_shapes_paint_keeps_its_order_around_the_outline() {
    let mut s = session();
    let (a, b) = (bar(&mut s, 0.0, 100.0, blue()), bar(&mut s, 50.0, 150.0, blue()));
    let shape = compound(&mut s, &[a, b], "add", red(), "pathfinder.outline");
    edit(&mut s, shape, |n| {
        let effects = n.appearance.effects.clone();
        n.appearance = Appearance { effects, ..Appearance::basic(red(), blue(), 4.0) }.into();
    });
    // Each paint, with a stroke's weight.
    let order = |s: &Session| -> Vec<(Paint, Option<f64>)> {
        let lv = operated_leaves(&s.doc().unwrap().doc, &node(s, shape)).unwrap();
        assert_eq!(lv.len(), 1, "one outline around the area");
        let weight = |i: &AppearanceItem| match i {
            AppearanceItem::Stroke(s) => Some(s.width),
            AppearanceItem::Fill(_) => None,
        };
        lv[0].appearance.items.iter().map(|i| (i.paint().clone(), weight(i))).collect()
    };
    let (outline, fill, stroke) = ((red(), Some(HAIRLINE)), (red(), None), (blue(), Some(4.0)));
    assert_eq!(order(&s), [outline.clone(), fill.clone(), stroke.clone()]);
    edit(&mut s, shape, |n| n.appearance.set_contents_at(1));
    assert_eq!(order(&s), [fill, outline, stroke]);
}

/// Each piece that Merge leaves has the name of a member that shows in it, not that of another member
/// with the same fill, which lies elsewhere or is hidden behind the art in front.
#[test]
fn a_piece_that_merge_leaves_has_the_name_of_a_member_that_shows_in_it() {
    // The red bars are at 0 to 20 and 60 to 80; the blue bar covers the first one or lies between.
    for (left, right, want) in [(30.0, 50.0, vec!["back", "between", "front"]), (0.0, 50.0, vec!["between", "front"])] {
        let mut s = session();
        let members = [bar(&mut s, 0.0, 20.0, red()), bar(&mut s, left, right, blue()), bar(&mut s, 60.0, 80.0, red())];
        for (id, name) in members.iter().zip(["back", "between", "front"]) {
            edit(&mut s, *id, |n| n.name = Some(name.into()));
        }
        let g = group(&mut s, &members, "pathfinder.merge");
        let pieces = operated_leaves(&s.doc().unwrap().doc, &node(&s, g)).unwrap();
        let mut names: Vec<&str> = pieces.iter().filter_map(|p| p.name.as_deref()).collect();
        names.sort_unstable();
        assert_eq!(names, want, "the blue bar from {left} to {right}: {pieces:?}");
    }
}

/// A Shaper group without an effect takes part in the panel's operations, Trap and a compound
/// shape's paint as what it draws, whether it is selected or inside a selected group.
#[test]
fn a_shaper_groups_original_shapes_take_no_part_in_the_panels_operations() {
    for nested in [false, true] {
        let mut s = session();
        let (original, face) = (bar(&mut s, 0.0, 50.0, yellow()), bar(&mut s, 50.0, 100.0, blue()));
        let shaper = shaper_group(&mut s, original, face);
        assert_eq!(shape_count(&node(&s, shaper)), 1);
        let mut root = shaper;
        if nested {
            select(&mut s, &[shaper]);
            s.execute("object.group", &json!({})).unwrap();
            root = s.doc().unwrap().selection.objects[0];
        }
        select(&mut s, &[root]);
        let e = s.execute("object.pathfinder.trap", &json!({})).unwrap_err().to_string();
        assert!(e.contains("select two or more objects"), "nested: {nested}: {e}");
        let over = bar(&mut s, 0.0, 60.0, red());
        select(&mut s, &[root, over]);
        assert_area(area_of(&mut s, "intersect"), 1_000.0);
    }

    // One without a face gives a compound shape no paint.
    let mut s = session();
    let back = bar(&mut s, 0.0, 100.0, red());
    let (original, face) = (bar(&mut s, 0.0, 50.0, yellow()), bar(&mut s, 50.0, 100.0, blue()));
    let shaper = shaper_group(&mut s, original, face);
    edit(&mut s, shaper, |n| n.children_mut().unwrap().truncate(1));
    select(&mut s, &[back, shaper]);
    let made = s.execute("object.compoundShape.make", &json!({"mode": "add"})).unwrap();
    assert_eq!(node(&s, NodeId(made["id"].as_u64().unwrap())).appearance.fill_paint(), red());
}

/// A group whose symbol instance has an effect that leaves nothing is an operand without area:
/// Intersect refuses and leaves the art as it was.
#[test]
fn an_instance_its_effect_leaves_nothing_of_is_an_operand_without_area() {
    let mut s = session();
    let apart = [bar(&mut s, 0.0, 50.0, red()), bar(&mut s, 100.0, 150.0, red())];
    let gone = group(&mut s, &apart, "pathfinder.intersect");
    select(&mut s, &[gone]);
    let instance = NodeId(s.execute("symbol.new", &json!({"name": "Apart"})).unwrap()["id"].as_u64().unwrap());
    let around = group(&mut s, &[instance], "pathfinder.add");
    let (a, b) = (bar(&mut s, 100.0, 200.0, yellow()), bar(&mut s, 150.0, 250.0, yellow()));
    let before = s.doc().unwrap().doc.clone();
    select(&mut s, &[around, a, b]);
    let e = area_of(&mut s, "intersect").unwrap_err();
    assert!(e.contains("empty result"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
}

/// The traps of a Trap effect are operands of an Intersect effect after it, as on the canvas, which
/// draws far less than the 5,000 sq pt where the two members overlap.
#[test]
fn a_trap_effect_before_another_effect_gives_it_operands() {
    let mut s = session();
    let members = [bar(&mut s, 0.0, 100.0, yellow()), bar(&mut s, 50.0, 150.0, blue())];
    let g = group(&mut s, &members, "pathfinder.trap");
    add_effect(&mut s, g, "pathfinder.intersect", true);
    let (d, n) = (&s.doc().unwrap().doc, node(&s, g));
    let drawn: f64 = vectorcraft_render::effects::pathfinder_children(Some(d), &n, None).unwrap().iter().map(|p| area(p)).sum();
    let taken: f64 = operated_leaves(d, &n).unwrap().iter().map(area).sum();
    assert!(drawn < 1_000.0, "{drawn}");
    assert!((taken - drawn).abs() < 0.01, "{taken}, drawn {drawn}");
}

/// The Pathfinder panel counts a blend in a group whose visible effect takes the blend's art, so that
/// the operations that need two shapes are available for the group. The canvas does not apply the
/// effect to a clip group, whose blend does not count.
#[test]
fn a_blend_in_a_group_with_an_effect_counts_as_a_shape() {
    for (visible, clips, want) in [(true, false, 2), (false, false, 1), (true, true, 1)] {
        let mut s = session();
        let ends = [bar(&mut s, 0.0, 20.0, red()), bar(&mut s, 80.0, 100.0, red())];
        select(&mut s, &ends);
        let blend = NodeId(s.execute("object.blend.make", &json!({"steps": 1})).unwrap()["id"].as_u64().unwrap());
        let over = bar(&mut s, 10.0, 50.0, blue());
        let g = group(&mut s, &[blend, over], "pathfinder.divide");
        edit(&mut s, g, |n| {
            n.appearance.effects[0].visible = visible;
            let NodeKind::Group { clip, .. } = &mut n.kind else { panic!("a group") };
            *clip = clips;
        });
        assert_eq!(shape_count(&node(&s, g)), want, "visible: {visible}, clips: {clips}");
    }
}

/// Past the budget of a live Pathfinder the canvas draws the members, and so the shown ones take
/// part, those of a compound shape too.
#[test]
fn past_the_effects_budget_the_members_take_part() {
    let s = session();
    // Each of 130 columns crosses each of 129 shown rows: more than 16,384 pairs. The last row is
    // hidden.
    let bars = |i: usize| {
        let at = 4.0 * (i % 130) as f64;
        let r = if i < 130 { Rect::new(at, 0.0, at + 2.0, 520.0) } else { Rect::new(0.0, at, 520.0, at + 2.0) };
        let mut n = Node::path(NodeId(1_000 + i as u64), shapes::rectangle(r), Appearance::default());
        n.visible = i != 259;
        std::sync::Arc::new(n)
    };
    let d = &s.doc().unwrap().doc;
    for compound in [false, true] {
        let mut g = Node::group(NodeId(999), (0..260).map(bars).collect());
        g.extras_mut().compound_shape = compound;
        g.appearance.effects.push(Effect { id: "pathfinder.subtract".into(), params: json!({}), visible: true });
        assert!(operated_leaves(d, &g).is_none(), "compound: {compound}");
        let mut lv = vec![];
        shown_pf_leaves(d, &g, &mut lv);
        assert_eq!(lv.len(), 259, "compound: {compound}");
    }
    // The members that come back for a Shaper group do not hold its original shapes.
    let originals = std::sync::Arc::new(Node::group(NodeId(998), vec![bars(0)]));
    let mut g = Node::group(NodeId(999), std::iter::once(originals).chain((0..260).map(bars)).collect());
    g.extras_mut().shaper = Some(Box::default());
    g.appearance.effects.push(Effect { id: "pathfinder.subtract".into(), params: json!({}), visible: true });
    assert!(operated_leaves(d, &g).is_none(), "Shaper group");
    let mut lv = vec![];
    shown_pf_leaves(d, &g, &mut lv);
    assert_eq!(lv.len(), 259, "Shaper group");
}

/// Move the members of group `g` into a clipping layer in it, with `effects`: the first member, a
/// path, becomes the clipping path.
fn clip_members_in_a_layer(s: &mut Session, g: NodeId, effects: Vec<Effect>) {
    s.edit("test", |d, _| {
        let mut layer = Node::layer(d.alloc_id(), "Clipped", vectorcraft_doc::LayerColor::Preset(0));
        layer.appearance.effects = effects;
        let members = d.node_mut(g).unwrap().children_mut().unwrap();
        let NodeKind::Layer { children, clip, .. } = &mut layer.kind else { panic!("a layer") };
        (*children, *clip) = (std::mem::take(members), true);
        let NodeKind::Path { clipping, .. } = &mut std::sync::Arc::make_mut(&mut children[0]).kind else { panic!("a path") };
        *clipping = true;
        members.push(std::sync::Arc::new(layer));
        Ok(())
    })
    .unwrap();
}

/// Clicks and Expand Appearance take every piece that Trim makes of a clipping layer's members, also
/// those past its clipping path, with Trim alone and with a Transform effect.
#[test]
fn clicks_and_expand_appearance_take_every_pathfinder_piece_of_a_clipping_layer() {
    let trim = || Effect { id: "pathfinder.trim".into(), params: json!({}), visible: true };
    let down = Effect { id: "distort.transform".into(), params: json!({"moveV": 2}), visible: true };
    for effects in [vec![trim()], vec![trim(), down]] {
        let case = format!("{} effects", effects.len());
        let mut s = session();
        let mask = bar(&mut s, 0.0, 60.0, Paint::None);
        let (near, far) = (bar(&mut s, 0.0, 100.0, red()), bar(&mut s, 200.0, 300.0, blue()));
        select(&mut s, &[mask, near, far]);
        s.execute("object.group", &json!({})).unwrap();
        let g = s.doc().unwrap().selection.objects[0];
        clip_members_in_a_layer(&mut s, g, effects);
        for (x, want) in [(30.0, Some(near)), (80.0, Some(near)), (150.0, None), (250.0, Some(far))] {
            let hit = vectorcraft_doc::hit::hit_test(&s.doc().unwrap().doc, craft_geom::Point::new(x, 50.0), Default::default());
            assert_eq!(hit.map(|h| h.leaf), want, "{case}: a click at x {x}");
        }

        s.execute("effect.expandAppearance", &json!({"ids": [g.0]})).unwrap();
        let expanded = node(&s, g);
        let layer = &expanded.children().unwrap()[0];
        assert!(!layer.clips() && layer.appearance.effects.is_empty(), "{case}: the expanded layer holds the pieces as plain art");
        let mut pieces = vec![];
        layer.walk(&mut |n| {
            if n.path_data().is_some() {
                pieces.push((n.appearance.fill_paint(), area(n).round()));
            }
        });
        assert_eq!(pieces, [(red(), 10_000.0), (blue(), 10_000.0)], "{case}");
    }
}

/// The selection tools take nothing at the stored outline of a clipping layer's clipping path when
/// the layer's effects draw the art elsewhere, nor on a piece without paint that Divide makes of it.
/// Without effects, with hidden ones and in Outline view the outline is hit where it is stored.
#[test]
fn a_press_takes_a_clipping_path_only_where_the_layers_effects_draw_it() {
    let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
    let across = || effect("distort.transform", json!({"moveH": 200}));
    let hidden = Effect { visible: false, ..effect("pathfinder.exclude", json!({})) };
    let of = |effects: Vec<Effect>, paint: Paint| {
        let mut s = session();
        let (mask, art) = (bar(&mut s, 0.0, 60.0, paint), bar(&mut s, 30.0, 100.0, red()));
        select(&mut s, &[mask, art]);
        s.execute("object.group", &json!({})).unwrap();
        let g = s.doc().unwrap().selection.objects[0];
        clip_members_in_a_layer(&mut s, g, effects);
        (s, mask, art)
    };
    let press = |s: &Session, x: f64, outline: bool| {
        let opt = vectorcraft_doc::hit::HitOptions { tol: 3.0, clip_outlines: true, outline, ..Default::default() };
        vectorcraft_doc::hit::hit_test(&s.doc().unwrap().doc, craft_geom::Point::new(x, 50.0), opt).map(|h| h.leaf)
    };
    for id in ["pathfinder.exclude", "pathfinder.divide", "pathfinder.subtract"] {
        let (s, mask, art) = of(vec![effect(id, json!({})), across()], Paint::None);
        assert_eq!([0.0, 60.0].map(|x| press(&s, x, false)), [None, None], "{id}: the stored outline");
        // The clipping path's left edge as drawn: Exclude gives it the front member's paint, and the
        // other two leave a piece without paint there.
        assert_eq!(press(&s, 200.0, false), (id == "pathfinder.exclude").then_some(art), "{id}: the drawn left edge");
        assert_eq!(press(&s, 280.0, false), (id != "pathfinder.subtract").then_some(art), "{id}: the drawn art");
        assert_eq!(press(&s, 0.0, true), Some(mask), "{id}: Outline view");
    }
    let (s, mask, _) = of(vec![effect("pathfinder.divide", json!({})), across()], blue());
    assert_eq!([0.0, 210.0].map(|x| press(&s, x, false)), [None, Some(mask)], "a painted piece is taken where it is drawn");
    for effects in [vec![], vec![hidden]] {
        let (s, mask, art) = of(effects, Paint::None);
        assert_eq!([0.0, 60.0, 45.0].map(|x| press(&s, x, false)), [Some(mask), Some(mask), Some(art)], "the plain clipping layer");
    }
}

/// A clipping layer in a group takes part as its effect leaves it: the canvas combines the clipping
/// path with the other members and does not clip the result. With the other members hidden it is the
/// shape of the clipping path.
#[test]
fn a_clipping_layers_effect_combines_its_clipping_path_with_the_members() {
    let mut s = session();
    let mask = bar(&mut s, 0.0, 60.0, Paint::None);
    let (back, front) = (bar(&mut s, 0.0, 100.0, red()), bar(&mut s, 50.0, 150.0, blue()));
    select(&mut s, &[mask, back, front]);
    s.execute("object.group", &json!({})).unwrap();
    let g = s.doc().unwrap().selection.objects[0];
    clip_members_in_a_layer(&mut s, g, vec![Effect { id: "pathfinder.add".into(), params: json!({}), visible: true }]);
    // Trap finds the edge at 150, which lies outside the clipping path.
    let beside = bar(&mut s, 150.0, 200.0, yellow());
    select(&mut s, &[g, beside]);
    s.execute("object.pathfinder.trap", &json!({"thickness": 2})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();

    select(&mut s, &[g]);
    let n = run(&mut s, "unite").unwrap();
    assert_area(Ok(area(&n)), 15_000.0);
    assert_eq!(n.appearance.fill_paint(), blue());
    s.execute("edit.undo", &json!({})).unwrap();

    assert_eq!(shape_count(&node(&s, g)), 3);
    for id in [back, front] {
        edit(&mut s, id, |n| n.visible = false);
    }
    assert_eq!(shape_count(&node(&s, g)), 1);
    select(&mut s, &[g]);
    assert_area(area_of(&mut s, "unite"), 6_000.0);
}

/// `ids` as one group without effects.
fn plain_group(s: &mut Session, ids: &[NodeId]) -> NodeId {
    select(s, ids);
    s.execute("object.group", &json!({})).unwrap();
    s.doc().unwrap().selection.objects[0]
}

/// Two overlapping shown bars from 0 to 150 in a group, with a yellow one from 25 to 300 in front of
/// them that is hidden, in a hidden group of its own when `nested`.
fn group_with_a_hidden_member(s: &mut Session, nested: bool) -> NodeId {
    let (back, front) = (bar(s, 0.0, 100.0, red()), bar(s, 50.0, 150.0, blue()));
    let mut hidden = bar(s, 25.0, 300.0, yellow());
    if nested {
        hidden = plain_group(s, &[hidden]);
    }
    let g = plain_group(s, &[back, front, hidden]);
    edit(s, hidden, |n| n.visible = false);
    g
}

/// A hidden member, or everything in a hidden group, takes no part in the panel's operations, and
/// the panel does not count it. The result replaces the group in one undo step.
#[test]
fn hidden_members_take_no_part() {
    for nested in [false, true] {
        let mut s = session();
        let g = group_with_a_hidden_member(&mut s, nested);
        assert_eq!(shape_count(&node(&s, g)), 2, "nested: {nested}");
        let before = s.doc().unwrap().doc.clone();
        let undo = s.doc().unwrap().history.undo.len();
        for (op, want, paint) in [("unite", 15_000.0, blue()), ("minusFront", 5_000.0, red())] {
            select(&mut s, &[g]);
            let n = run(&mut s, op).unwrap();
            assert_area(Ok(area(&n)), want);
            assert_eq!(n.appearance.fill_paint(), paint, "{op}, nested: {nested}");
            assert!(s.doc().unwrap().doc.node(g).is_none(), "{op} replaces the group");
            assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "{op}, nested: {nested}");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().doc, before, "{op}, nested: {nested}");
        }
        select(&mut s, &[g]);
        let made = run(&mut s, "divide").unwrap();
        let areas: Vec<f64> = made.children().unwrap().iter().map(|c| area(c).round()).collect();
        assert_eq!(areas, [5_000.0; 3], "nested: {nested}");
    }
}

/// A selected group or compound shape whose members are all hidden, and a selected hidden object, stay
/// in the document beside the result, and alone they give an operation nothing to take.
#[test]
fn selected_art_that_is_all_hidden_stays() {
    for kind in ["object", "group", "compound shape"] {
        let mut s = session();
        let (a, b) = (bar(&mut s, 0.0, 100.0, red()), bar(&mut s, 50.0, 150.0, blue()));
        let hidden = [bar(&mut s, 200.0, 300.0, yellow()), bar(&mut s, 250.0, 350.0, yellow())];
        let kept = match kind {
            "object" => hidden[0],
            "group" => plain_group(&mut s, &hidden),
            _ => {
                select(&mut s, &hidden);
                let made = s.execute("object.compoundShape.make", &json!({"mode": "add"})).unwrap();
                NodeId(made["id"].as_u64().unwrap())
            }
        };
        for id in hidden {
            edit(&mut s, id, |n| n.visible = false);
        }
        assert_eq!(shape_count(&node(&s, kept)), 0, "{kind}");
        let before = s.doc().unwrap().doc.clone();
        select(&mut s, &[kept]);
        for op in ["unite", "minusFront", "divide"] {
            let e = area_of(&mut s, op).unwrap_err();
            assert!(e.contains("select paths, compound paths, groups or text"), "{op}, {kind}: {e}");
        }
        assert_eq!(s.doc().unwrap().doc, before, "{kind}");

        select(&mut s, &[a, b, kept]);
        assert_area(area_of(&mut s, "unite"), 15_000.0);
        assert!(s.doc().unwrap().doc.node(kept).is_some(), "{kind}");
    }
}

/// A compound shape whose only member is hidden takes no part inside a clip group or a group with an
/// effect: Intersect gives the overlap of the shapes that show.
#[test]
fn a_nested_compound_shape_that_is_all_hidden_takes_no_part() {
    for effect in [false, true] {
        let mut s = session();
        let mask = bar(&mut s, 0.0, 400.0, Paint::None);
        let (a, b) = (bar(&mut s, 0.0, 100.0, red()), bar(&mut s, 50.0, 150.0, blue()));
        let hidden = bar(&mut s, 200.0, 300.0, yellow());
        let empty = plain_group(&mut s, &[hidden]);
        edit(&mut s, empty, |n| n.extras_mut().compound_shape = true);
        edit(&mut s, hidden, |n| n.visible = false);
        let g = if effect { plain_group(&mut s, &[a, b, empty]) } else { plain_group(&mut s, &[mask, a, b, empty]) };
        if effect {
            add_effect_with(&mut s, g, "distort.transform", json!({"moveH": 10.0}));
        } else {
            clip_by_back_member(&mut s, g);
        }
        select(&mut s, &[g]);
        assert_area(area_of(&mut s, "intersect"), 5_000.0);
    }
}

/// A selected object inside a hidden group takes no part and stays there.
#[test]
fn selected_art_inside_a_hidden_group_stays() {
    let mut s = session();
    let (a, b) = (bar(&mut s, 0.0, 100.0, red()), bar(&mut s, 50.0, 150.0, blue()));
    let kept = bar(&mut s, 100.0, 250.0, yellow());
    let hidden = plain_group(&mut s, &[kept]);
    edit(&mut s, hidden, |n| n.visible = false);

    select(&mut s, &[a, b, kept]);
    assert!(s.doc().unwrap().selection.objects.contains(&kept));
    assert_area(area_of(&mut s, "unite"), 15_000.0);
    assert_eq!(s.doc().unwrap().doc.parent_of(kept), Some(hidden));
}

/// The paint of a new compound shape is not that of a hidden member in front.
#[test]
fn a_hidden_member_gives_a_compound_shape_no_paint() {
    let mut s = session();
    let back = bar(&mut s, 0.0, 50.0, red());
    let g = group_with_a_hidden_member(&mut s, false);
    select(&mut s, &[back, g]);
    let made = s.execute("object.compoundShape.make", &json!({"mode": "add"})).unwrap();
    assert_eq!(node(&s, NodeId(made["id"].as_u64().unwrap())).appearance.fill_paint(), blue());

    // Nor is it the paint of a compound shape in front whose only member is hidden.
    let mut s = session();
    let (back, hidden) = (bar(&mut s, 0.0, 50.0, red()), bar(&mut s, 0.0, 100.0, yellow()));
    let empty = plain_group(&mut s, &[hidden]);
    edit(&mut s, empty, |n| {
        n.extras_mut().compound_shape = true;
        n.appearance = Appearance::basic(yellow(), Paint::None, 1.0).into();
    });
    edit(&mut s, hidden, |n| n.visible = false);
    select(&mut s, &[back, empty]);
    let made = s.execute("object.compoundShape.make", &json!({"mode": "add"})).unwrap();
    assert_eq!(node(&s, NodeId(made["id"].as_u64().unwrap())).appearance.fill_paint(), red());
}

/// Mark group `g` as a clip group with its back member as the clipping path.
fn clip_by_back_member(s: &mut Session, g: NodeId) {
    edit(s, g, |n| {
        let NodeKind::Group { children, clip } = &mut n.kind else { panic!("a group") };
        *clip = true;
        std::sync::Arc::make_mut(&mut children[0]).set_clipping_path(true);
    });
}

/// Type in perspective takes part where the canvas draws it, as a clip or as a regular member.
#[test]
fn type_in_perspective_takes_part_in_a_reshaped_group_where_it_shows() {
    let left_edge = |shift: f64, clips: bool| {
        let mut s = session();
        let wide_bar = |s: &mut Session| bar(s, 0.0, 400.0, blue());
        let back = (!clips).then(|| wide_bar(&mut s));
        let made = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "H", "size": 40})).unwrap();
        let text = NodeId(made["id"].as_u64().unwrap());
        edit(&mut s, text, |n| {
            let projection = Some([1.0, 0.0, shift, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);
            n.extras_mut().perspective =
                Some(Box::new(vectorcraft_doc::PerspectiveAttachment { projection, ..vectorcraft_doc::PerspectiveAttachment::new("left", 0.0) }));
        });
        let g = if let Some(back) = back {
            plain_group(&mut s, &[back, text])
        } else {
            let art = wide_bar(&mut s);
            let g = plain_group(&mut s, &[text, art]);
            clip_by_back_member(&mut s, g);
            g
        };
        add_effect_with(&mut s, g, "distort.transform", json!({"moveH": 10.0}));
        select(&mut s, &[g]);
        let op = if clips { "unite" } else { "intersect" };
        run(&mut s, op).unwrap().geometric_bounds().unwrap().x0
    };
    for clips in [true, false] {
        let moved = left_edge(100.0, clips) - left_edge(0.0, clips);
        assert!((moved - 100.0).abs() < 0.5, "clipping: {clips}, the letter moved {moved}");
    }
}

/// Add a visible live `effect` with `params` to object `id`.
fn add_effect_with(s: &mut Session, id: NodeId, effect: &str, params: serde_json::Value) {
    let effect = Effect { id: effect.into(), params, visible: true };
    edit(s, id, |n| n.appearance.effects.push(effect));
}

/// A Transform effect that makes the art twice as wide from its left edge.
fn widen(s: &mut Session, id: NodeId) {
    add_effect_with(s, id, "distort.transform", json!({"scaleH": 200.0, "reference": 0}));
}

/// A group and a compound shape take part as their own Transform effect draws them, alone, nested
/// and among other objects, with a Pathfinder effect of the group applied first.
#[test]
fn a_transform_on_a_group_or_compound_shape_reshapes_what_takes_part() {
    let bars = |s: &mut Session| [bar(s, 0.0, 100.0, red()), bar(s, 50.0, 150.0, blue())];
    for nested in [false, true] {
        for (op, want) in [("unite", 30_000.0), ("minusFront", 10_000.0), ("intersect", 10_000.0)] {
            let mut s = session();
            let members = bars(&mut s);
            let mut g = plain_group(&mut s, &members);
            widen(&mut s, g);
            assert_eq!(shape_count(&node(&s, g)), 2);
            if nested {
                g = plain_group(&mut s, &[g]);
            }
            select(&mut s, &[g]);
            assert_area(area_of(&mut s, op), want);
        }
    }

    // The far bar from 200 to 300 is only under the widened group.
    let mut s = session();
    let members = bars(&mut s);
    let g = plain_group(&mut s, &members);
    widen(&mut s, g);
    let far = bar(&mut s, 200.0, 300.0, yellow());
    select(&mut s, &[g, far]);
    assert_area(area_of(&mut s, "intersect"), 10_000.0);

    let mut s = session();
    let g = cut_group(&mut s);
    let back = node(&s, g).children().unwrap()[0].id;
    edit(&mut s, back, |n| n.name = Some("back".into()));
    widen(&mut s, g);
    select(&mut s, &[g]);
    let n = run(&mut s, "unite").unwrap();
    assert_area(Ok(area(&n)), 10_000.0);
    assert_eq!((n.appearance.fill_paint(), n.name.as_deref()), (red(), Some("back")));

    let mut s = session();
    let members = bars(&mut s);
    select(&mut s, &members);
    let made = s.execute("object.compoundShape.make", &json!({"mode": "subtract"})).unwrap();
    let shape = NodeId(made["id"].as_u64().unwrap());
    widen(&mut s, shape);
    select(&mut s, &[shape]);
    assert_area(area_of(&mut s, "unite"), 10_000.0);
}

/// Minus Front keeps the opacity and blend mode of a transformed compound shape at the back.
#[test]
fn a_transformed_compound_shape_keeps_its_opacity_and_blend_mode() {
    let mut s = session();
    let members = [bar(&mut s, 0.0, 100.0, red()), bar(&mut s, 50.0, 150.0, blue())];
    select(&mut s, &members);
    let made = s.execute("object.compoundShape.make", &json!({"mode": "add"})).unwrap();
    let shape = NodeId(made["id"].as_u64().unwrap());
    edit(&mut s, shape, |n| (n.opacity, n.blend) = (0.5, vectorcraft_color::BlendMode::Multiply));
    widen(&mut s, shape);
    let front = bar(&mut s, 200.0, 250.0, yellow());
    select(&mut s, &[shape, front]);
    let n = run(&mut s, "minusFront").unwrap();
    assert_eq!((n.opacity, n.blend), (0.5, vectorcraft_color::BlendMode::Multiply));
}

/// The copies that a Transform effect makes of a group take part, each once. A path with a
/// fill and a stroke and its copy are two shapes.
#[test]
fn the_copies_of_a_groups_transform_take_part() {
    let mut s = session();
    let members = [bar(&mut s, 0.0, 20.0, red()), bar(&mut s, 10.0, 30.0, blue())];
    let g = plain_group(&mut s, &members);
    add_effect_with(&mut s, g, "distort.transform", json!({"moveH": 100.0, "copies": 3}));
    select(&mut s, &[g]);
    assert_area(area_of(&mut s, "unite"), 12_000.0);

    let mut s = session();
    let one = bar(&mut s, 0.0, 100.0, red());
    // With a fill and a stroke each copy is an object of its own, below the one before.
    edit(&mut s, one, |n| n.appearance = Appearance::basic(red(), blue(), 2.0).into());
    let g = plain_group(&mut s, &[one]);
    add_effect_with(&mut s, g, "distort.transform", json!({"moveH": 50.0, "copies": 1}));
    select(&mut s, &[g]);
    assert_area(area_of(&mut s, "minusFront"), 5_000.0);
}

/// Operations on a group with a warp give what they give on the group's expanded art.
#[test]
fn a_warped_group_takes_part_as_its_expanded_art() {
    for op in ["unite", "minusFront"] {
        let [live, expanded] = [false, true].map(|expand| {
            let mut s = session();
            let members = [bar(&mut s, 0.0, 100.0, red()), bar(&mut s, 50.0, 150.0, blue())];
            let g = plain_group(&mut s, &members);
            add_effect_with(&mut s, g, "warp.arc", json!({"bend": 50.0}));
            select(&mut s, &[g]);
            if expand {
                s.execute("effect.expandAppearance", &json!({})).unwrap();
            }
            run(&mut s, op).unwrap()
        });
        assert_area(Ok(area(&live)), area(&expanded));
        let (live, expanded) = (live.geometric_bounds().unwrap(), expanded.geometric_bounds().unwrap());
        assert!((live.y0 - expanded.y0).abs() < 0.1 && (live.x1 - expanded.x1).abs() < 0.1, "{op}: {live:?}, expanded {expanded:?}");
        assert!((expanded.height() - 100.0).abs() > 5.0, "the arc gives the flat bars another height: {expanded:?}");
    }
}

/// A group that its own Offset Path leaves nothing of is an operand without area, and a member that
/// it leaves nothing of gives no paint.
#[test]
fn a_group_its_offset_path_leaves_nothing_of_is_an_operand_without_area() {
    let mut s = session();
    let members = [bar(&mut s, 0.0, 100.0, red()), bar(&mut s, 50.0, 150.0, blue())];
    let g = plain_group(&mut s, &members);
    add_effect_with(&mut s, g, "path.offsetPath", json!({"offset": -80.0}));
    let over = bar(&mut s, 0.0, 200.0, yellow());
    let before = s.doc().unwrap().doc.clone();
    select(&mut s, &[g]);
    for op in ["unite", "minusFront", "divide"] {
        let e = area_of(&mut s, op).unwrap_err();
        assert!(e.contains("effects of the selected art leave nothing"), "{op}: {e}");
    }
    select(&mut s, &[g, over]);
    let e = area_of(&mut s, "intersect").unwrap_err();
    assert!(e.contains("empty result"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);

    let mut s = session();
    let far = bar(&mut s, 200.0, 300.0, yellow());
    let (outer, inner) = frame(&mut s);
    edit(&mut s, inner, |n| n.appearance = Appearance::basic(red(), Paint::None, 0.0).into());
    let g = plain_group(&mut s, &[outer, inner]);
    add_effect_with(&mut s, g, "path.offsetPath", json!({"offset": -30.0}));
    select(&mut s, &[far, g]);
    let made = s.execute("object.compoundShape.make", &json!({"mode": "add"})).unwrap();
    assert_eq!(node(&s, NodeId(made["id"].as_u64().unwrap())).appearance.fill_paint(), blue());
}

/// Stencil Bridges replaces the art, so it cuts a group where the group's own geometry effects show it,
/// and a group that they leave nothing of is an error.
#[test]
fn stencil_bridges_cut_a_group_as_its_own_effects_show_it() {
    let mut s = session();
    let (outer, hole) = frame(&mut s);
    let ring = group(&mut s, &[outer, hole], "pathfinder.subtract");
    add_effect_with(&mut s, ring, "distort.transform", json!({"moveH": 200.0}));
    select(&mut s, &[ring]);
    let r = s.execute("addon.cutting.bridges", &json!({"width": 4})).unwrap();
    assert_eq!((r["islands"].clone(), r["bridges"].clone()), (json!(1), json!(1)), "{r}");
    // The ring from 200 to 300 without a bridge 4 pt wide across its 25 pt bar.
    let made = node(&s, NodeId(r["id"].as_u64().unwrap()));
    assert_area(Ok(area(&made)), 7_400.0);
    let bounds = made.geometric_bounds().unwrap();
    assert!((bounds.x0 - 200.0).abs() < 0.01 && (bounds.x1 - 300.0).abs() < 0.01, "{bounds:?}");

    let mut s = session();
    let members = [bar(&mut s, 0.0, 100.0, red()), bar(&mut s, 50.0, 150.0, blue())];
    let g = plain_group(&mut s, &members);
    add_effect_with(&mut s, g, "path.offsetPath", json!({"offset": -80.0}));
    select(&mut s, &[g]);
    let before = s.doc().unwrap().doc.clone();
    let e = s.execute("addon.cutting.bridges", &json!({})).unwrap_err().to_string();
    assert!(e.contains("effects of the selected art leave nothing"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
}

/// The error of Trap names the effects of a group when they leave nothing of its members, and not when the
/// group's clipping path hides what they leave.
#[test]
fn trap_names_the_effects_only_when_they_leave_nothing() {
    for (offset, want) in [(-80.0, "effects of the selected art leave nothing"), (-5.0, "select two or more objects")] {
        let mut s = session();
        let mask = bar(&mut s, 200.0, 300.0, yellow());
        let members = [mask, bar(&mut s, 0.0, 100.0, red()), bar(&mut s, 50.0, 150.0, blue())];
        let g = plain_group(&mut s, &members);
        clip_by_back_member(&mut s, g);
        add_effect_with(&mut s, g, "path.offsetPath", json!({"offset": offset}));
        select(&mut s, &[g]);
        let e = s.execute("object.pathfinder.trap", &json!({})).unwrap_err().to_string();
        assert!(e.contains(want), "{offset}: {e}");
    }
}

/// A member that its own Pathfinder effect leaves nothing of stays an operand without area under a Convert to
/// Shape effect of the group around it, which makes one shape for each path in the group.
#[test]
fn convert_to_shape_keeps_an_emptied_member_without_area() {
    for effect in ["convertToShape.rectangle", "convertToShape.ellipse"] {
        let mut s = session();
        let apart = [bar(&mut s, 0.0, 40.0, red()), bar(&mut s, 60.0, 100.0, blue())];
        let gone = group(&mut s, &apart, "pathfinder.intersect");
        let over = bar(&mut s, 0.0, 100.0, yellow());
        let g = plain_group(&mut s, &[gone, over]);
        add_effect_with(&mut s, g, effect, json!({"relative": true, "extraW": 0.0, "extraH": 0.0}));
        select(&mut s, &[g]);
        let before = s.doc().unwrap().doc.clone();
        for op in ["intersect", "minusFront"] {
            let e = area_of(&mut s, op).unwrap_err();
            assert!(e.contains("empty result"), "{effect}, {op}: {e}");
        }
        assert_eq!(s.doc().unwrap().doc, before, "{effect}");
        let made = run(&mut s, "divide").unwrap();
        let paints: Vec<Paint> =
            made.children().map_or_else(|| vec![made.appearance.fill_paint()], |c| c.iter().map(|c| c.appearance.fill_paint()).collect());
        assert_eq!(paints, [yellow()], "{effect}: only the shown member gives a piece");
    }
}

/// In a group with a Transform effect, a member stays one shape when one of its strokes has a geometry
/// effect, which its shape keeps, a path that has no points takes no part, and a member that its own
/// Pathfinder effect leaves nothing of is an operand without area.
#[test]
fn the_members_of_a_reshaped_group_take_part_as_one_shape_each() {
    let offset = || Effect { id: "path.offsetPath".into(), params: json!({"offset": 5.0}), visible: true };
    let mut s = session();
    let members = [bar(&mut s, 0.0, 100.0, red()), bar(&mut s, 50.0, 150.0, blue())];
    edit(&mut s, members[0], |n| {
        let mut own = Appearance::basic(red(), yellow(), 2.0);
        own.items.iter_mut().filter(|i| !i.is_fill()).for_each(|i| i.effects_mut().push(offset()));
        n.appearance = own.into();
    });
    let g = plain_group(&mut s, &members);
    widen(&mut s, g);
    select(&mut s, &[g]);
    let n = run(&mut s, "minusFront").unwrap();
    assert_area(Ok(area(&n)), 10_000.0);
    let kept: Vec<&Effect> = n.appearance.items.iter().flat_map(|i| i.effects()).collect();
    assert_eq!(kept, [&offset()]);

    let mut s = session();
    let members = [bar(&mut s, 0.0, 100.0, red()), bar(&mut s, 50.0, 150.0, blue())];
    let g = plain_group(&mut s, &members);
    s.edit("test", |d, _| {
        let empty = Node::path(d.alloc_id(), Default::default(), Appearance::default());
        d.node_mut(g).unwrap().children_mut().unwrap().insert(0, std::sync::Arc::new(empty));
        Ok(())
    })
    .unwrap();
    widen(&mut s, g);
    select(&mut s, &[g]);
    assert_area(area_of(&mut s, "intersect"), 10_000.0);

    let mut s = session();
    let members = [bar(&mut s, 0.0, 100.0, red()), bar(&mut s, 50.0, 150.0, red())];
    let gone = compound(&mut s, &members, "add", red(), "pathfinder.crop");
    let over = bar(&mut s, 0.0, 100.0, yellow());
    let g = plain_group(&mut s, &[gone, over]);
    widen(&mut s, g);
    select(&mut s, &[g]);
    let e = area_of(&mut s, "intersect").unwrap_err();
    assert!(e.contains("empty result"), "{e}");
}

/// A group's Transform with Scale Strokes & Effects scales the effect that a member's stroke keeps.
#[test]
fn a_transform_scales_the_stroke_effects_of_the_members() {
    let mut s = session();
    let members = [bar(&mut s, 0.0, 100.0, red()), bar(&mut s, 50.0, 150.0, blue())];
    edit(&mut s, members[0], |n| {
        let mut own = Appearance::basic(red(), yellow(), 2.0);
        let offset = Effect { id: "path.offsetPath".into(), params: json!({"offset": 5.0}), visible: true };
        own.items.iter_mut().filter(|i| !i.is_fill()).for_each(|i| i.effects_mut().push(offset.clone()));
        n.appearance = own.into();
    });
    let g = plain_group(&mut s, &members);
    add_effect_with(&mut s, g, "distort.transform", json!({"scaleH": 200.0, "scaleV": 200.0, "strokes": true}));
    select(&mut s, &[g]);
    let n = run(&mut s, "minusFront").unwrap();
    let kept: Vec<(bool, Option<f64>)> =
        n.appearance.items.iter().flat_map(|i| i.effects()).map(|e| (e.visible, e.params["offset"].as_f64())).collect();
    assert_eq!(kept, [(true, Some(10.0))]);
}

/// In a group with a Transform effect, a member with a Transform and a Drop Shadow of its own keeps the
/// shadow, and a warped compound shape whose members are all hidden takes no part.
#[test]
fn the_effects_of_members_of_a_reshaped_group_stay_on_what_shows() {
    let mut s = session();
    let members = [bar(&mut s, 0.0, 100.0, red()), bar(&mut s, 150.0, 250.0, blue())];
    widen(&mut s, members[0]);
    add_effect_with(&mut s, members[0], "stylize.dropShadow", json!({}));
    let g = plain_group(&mut s, &members);
    widen(&mut s, g);
    select(&mut s, &[g]);
    // From 0 to 400, less what the bar from 300 covers.
    let n = run(&mut s, "minusFront").unwrap();
    assert_area(Ok(area(&n)), 30_000.0);
    let kept: Vec<&str> = n.appearance.effects.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(kept, ["stylize.dropShadow"]);

    let mut s = session();
    let shown = [bar(&mut s, 0.0, 100.0, red()), bar(&mut s, 50.0, 150.0, blue())];
    let hidden = [bar(&mut s, 0.0, 60.0, yellow()), bar(&mut s, 20.0, 80.0, yellow())];
    select(&mut s, &hidden);
    let made = s.execute("object.compoundShape.make", &json!({"mode": "add"})).unwrap();
    let shape = NodeId(made["id"].as_u64().unwrap());
    widen(&mut s, shape);
    let g = plain_group(&mut s, &[shown[0], shown[1], shape]);
    for id in hidden {
        edit(&mut s, id, |n| n.visible = false);
    }
    select(&mut s, &[g]);
    assert_area(area_of(&mut s, "intersect"), 5_000.0);
}

/// Type of two styles in a group with a Transform effect is one shape, as in a group without one:
/// Intersect keeps all its letters.
#[test]
fn type_in_a_reshaped_group_takes_part_as_one_shape() {
    let mut s = session();
    let back = bar(&mut s, 0.0, 400.0, blue());
    let made = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "H", "size": 40})).unwrap();
    let text = NodeId(made["id"].as_u64().unwrap());
    edit(&mut s, text, |n| {
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        let mut style = t.runs[0].style.clone();
        style.size = 30.0;
        t.runs.push(vectorcraft_doc::TextRun::new("I", style));
        crate::cmd::typecmd::refresh_bounds(t);
    });
    let letters = area(&node(&s, text));
    let g = plain_group(&mut s, &[back, text]);
    widen(&mut s, g);
    assert_eq!(shape_count(&node(&s, g)), 2);
    select(&mut s, &[g]);
    assert_area(area_of(&mut s, "intersect"), 2.0 * letters);
}
