//! Pathfinder panel operations on groups and compound shapes with a live Pathfinder effect: they
//! take part as the shapes that effect leaves, as the canvas draws them.

use craft_geom::{Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Effect, Knockout, Node, NodeKind};

use crate::cmd::pathops::{node_path, operated_leaves, shape_count, shown_pf_leaves};
use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn red() -> Paint {
    Paint::solid(Color::rgb(1.0, 0.0, 0.0))
}

fn blue() -> Paint {
    Paint::solid(Color::rgb(0.0, 0.0, 1.0))
}

fn yellow() -> Paint {
    Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0))
}

fn edit(s: &mut Session, id: NodeId, change: impl FnOnce(&mut Node)) {
    s.edit("test", |d, _| {
        change(d.node_mut(id).unwrap());
        Ok(())
    })
    .unwrap();
}

/// A rectangle 100 pt high from `x0` to `x1`, filled with `fill` and without a stroke.
fn bar(s: &mut Session, x0: f64, x1: f64, fill: Paint) -> NodeId {
    let r = s.execute("shape.rectangle", &json!({"x": x0, "y": 0, "width": x1 - x0, "height": 100})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    edit(s, id, |n| n.appearance = Appearance::basic(fill, Paint::None, 0.0).into());
    id
}

fn select(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).cloned().unwrap()
}

fn add_effect(s: &mut Session, id: NodeId, effect: &str, visible: bool) {
    let effect = Effect { id: effect.into(), params: json!({}), visible };
    edit(s, id, |n| n.appearance.effects.push(effect));
}

/// `ids` as one group with a visible live `effect`.
fn group(s: &mut Session, ids: &[NodeId], effect: &str) -> NodeId {
    select(s, ids);
    s.execute("object.group", &json!({})).unwrap();
    let g = s.doc().unwrap().selection.objects[0];
    add_effect(s, g, effect, true);
    g
}

/// `ids` as one compound shape in `mode`, filled with `fill`, with a visible live `effect`.
fn compound(s: &mut Session, ids: &[NodeId], mode: &str, fill: Paint, effect: &str) -> NodeId {
    select(s, ids);
    let r = s.execute("object.compoundShape.make", &json!({"mode": mode})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    edit(s, id, |n| n.appearance = Appearance::basic(fill, Paint::None, 0.0).into());
    add_effect(s, id, effect, true);
    id
}

fn area(n: &Node) -> f64 {
    let (path, rule) = node_path(n).unwrap();
    craft_pathops::area(&path, rule).abs()
}

fn run(s: &mut Session, op: &str) -> Result<Node> {
    let r = s.execute(&format!("object.pathfinder.{op}"), &json!({}))?;
    Ok(node(s, NodeId(r["ids"][0].as_u64().unwrap())))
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

/// A blue 100 pt square and a 50 pt one in front of its middle, which cuts a ring out of it.
fn frame(s: &mut Session) -> (NodeId, NodeId) {
    let (outer, hole) = (bar(s, 0.0, 100.0, blue()), bar(s, 25.0, 75.0, blue()));
    edit(s, hole, |n| n.kind = Node::path(n.id, shapes::rectangle(Rect::new(25.0, 25.0, 75.0, 75.0)), Appearance::default()).kind);
    (outer, hole)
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

/// Make Compound Shape takes its paint from the member behind a compound shape with Crop, which adds no
/// area, also when that has an Offset Path effect too.
#[test]
fn a_compound_shape_its_effect_leaves_nothing_of_gives_no_paint() {
    for offset in [false, true] {
        let mut s = session();
        let back = bar(&mut s, 0.0, 100.0, yellow());
        let (a, b) = (bar(&mut s, 50.0, 150.0, red()), bar(&mut s, 100.0, 200.0, red()));
        let gone = compound(&mut s, &[a, b], "add", red(), "pathfinder.crop");
        if offset {
            add_effect(&mut s, gone, "path.offsetPath", true);
        }
        select(&mut s, &[back, gone]);
        let made = s.execute("object.compoundShape.make", &json!({"mode": "add"})).unwrap();
        assert_eq!(node(&s, NodeId(made["id"].as_u64().unwrap())).appearance.fill_paint(), yellow(), "offset: {offset}");
    }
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
    let (outline, fill, stroke) = ((red(), Some(1.0)), (red(), None), (blue(), Some(4.0)));
    assert_eq!(order(&s), [outline.clone(), fill.clone(), stroke.clone()]);
    edit(&mut s, shape, |n| n.appearance.set_contents_at(1));
    assert_eq!(order(&s), [fill, outline, stroke]);
}

/// The result takes the name of the member whose shape an unnamed group's effect leaves, or the
/// backmost name of the members that Add joins, and no name from a member that the effect removes.
#[test]
fn a_result_takes_the_name_of_the_member_the_effect_leaves() {
    let cases = [
        ("pathfinder.subtract", 0, Some("plate")),
        ("pathfinder.subtract", 1, None),
        ("pathfinder.add", 0, Some("plate")),
        ("pathfinder.add", 1, Some("plate")),
    ];
    for (effect, named, want) in cases {
        let mut s = session();
        let members = [bar(&mut s, 0.0, 100.0, red()), bar(&mut s, 50.0, 150.0, blue())];
        edit(&mut s, members[named], |n| n.name = Some("plate".into()));
        let g = group(&mut s, &members, effect);
        let far = bar(&mut s, 200.0, 300.0, yellow());
        select(&mut s, &[g, far]);
        assert_eq!(run(&mut s, "minusFront").unwrap().name.as_deref(), want, "{effect}, member {named}");
    }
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

/// A Shaper group with `original` as the original shape it keeps, drawing `face`.
fn shaper_group(s: &mut Session, original: NodeId, face: NodeId) -> NodeId {
    select(s, &[original, face]);
    s.execute("object.group", &json!({})).unwrap();
    let g = s.doc().unwrap().selection.objects[0];
    edit(s, g, |n| n.extras_mut().shaper = Some(Box::default()));
    assert_eq!(node(s, g).children().unwrap()[0].id, original);
    g
}

/// A Shaper group inside a group with an effect names the result after what it draws, not after the
/// original shapes it keeps.
#[test]
fn a_nested_shaper_groups_original_shapes_name_no_result() {
    for effect in ["pathfinder.add", "pathfinder.subtract"] {
        for face_name in [Some("face"), None] {
            let mut s = session();
            let (original, face) = (bar(&mut s, 0.0, 100.0, red()), bar(&mut s, 0.0, 100.0, blue()));
            edit(&mut s, original, |n| n.name = Some("original".into()));
            edit(&mut s, face, |n| n.name = face_name.map(str::to_string));
            let shaper = shaper_group(&mut s, original, face);
            let g = group(&mut s, &[shaper], effect);
            let far = bar(&mut s, 200.0, 300.0, yellow());
            select(&mut s, &[g, far]);
            assert_eq!(run(&mut s, "minusFront").unwrap().name.as_deref(), face_name, "{effect}");
        }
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

/// A clipping layer in a group takes part as its effect leaves it: the canvas combines the clipping
/// path with the other members and does not clip the result.
#[test]
fn a_clipping_layers_effect_combines_its_clipping_path_with_the_members() {
    let mut s = session();
    let mask = bar(&mut s, 0.0, 60.0, Paint::None);
    let (back, front) = (bar(&mut s, 0.0, 100.0, red()), bar(&mut s, 50.0, 150.0, blue()));
    select(&mut s, &[mask, back, front]);
    s.execute("object.group", &json!({})).unwrap();
    let g = s.doc().unwrap().selection.objects[0];
    s.edit("test", |d, _| {
        let mut layer = Node::layer(d.alloc_id(), "Clipped", vectorcraft_doc::LayerColor::Preset(0));
        layer.appearance.effects.push(Effect { id: "pathfinder.add".into(), params: json!({}), visible: true });
        let members = d.node_mut(g).unwrap().children_mut().unwrap();
        let NodeKind::Layer { children, clip, .. } = &mut layer.kind else { panic!("a layer") };
        (*children, *clip) = (std::mem::take(members), true);
        let NodeKind::Path { clipping, .. } = &mut std::sync::Arc::make_mut(&mut children[0]).kind else { panic!("a path") };
        *clipping = true;
        members.push(std::sync::Arc::new(layer));
        Ok(())
    })
    .unwrap();
    // Trap finds the edge at 150, which lies outside the clipping path.
    let beside = bar(&mut s, 150.0, 200.0, yellow());
    select(&mut s, &[g, beside]);
    s.execute("object.pathfinder.trap", &json!({"thickness": 2})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();

    select(&mut s, &[g]);
    let n = run(&mut s, "unite").unwrap();
    assert_area(Ok(area(&n)), 15_000.0);
    assert_eq!(n.appearance.fill_paint(), blue());
}

/// Trap works on what the canvas draws: a member that a Subtract effect removes traps nothing, and a
/// compound shape traps as its area in its own fill.
#[test]
fn trap_takes_the_shapes_and_paint_the_canvas_draws() {
    let run_trap = |s: &mut Session| s.execute("object.pathfinder.trap", &json!({"thickness": 2, "tintReduction": 100}));
    let mut s = session();
    let (back, front) = (bar(&mut s, 0.0, 40.0, yellow()), bar(&mut s, 30.0, 60.0, yellow()));
    let g = group(&mut s, &[back, front], "pathfinder.subtract");
    let beside = bar(&mut s, 50.0, 100.0, blue());
    select(&mut s, &[g, beside]);
    let e = run_trap(&mut s).unwrap_err().to_string();
    assert!(e.contains("no edges"), "the yellow left ends at 30: {e}");

    let mut s = session();
    let (a, b) = (bar(&mut s, 0.0, 30.0, red()), bar(&mut s, 20.0, 50.0, red()));
    select(&mut s, &[a, b]);
    let r = s.execute("object.compoundShape.make", &json!({})).unwrap();
    let shape = NodeId(r["id"].as_u64().unwrap());
    edit(&mut s, shape, |n| n.appearance = Appearance::basic(yellow(), Paint::None, 0.0).into());
    let beside = bar(&mut s, 50.0, 100.0, blue());
    select(&mut s, &[shape, beside]);
    let r: Value = run_trap(&mut s).unwrap();
    let traps = node(&s, NodeId(r["ids"][0].as_u64().unwrap()));
    let fills: Vec<Paint> = traps.children().unwrap().iter().map(|t| t.appearance.fill_paint()).collect();
    assert_eq!(fills, [yellow()]);
}

/// Stencil Bridges finds the island of a ring that a Subtract effect cuts.
#[test]
fn stencil_bridges_take_the_ring_an_effect_cuts() {
    let mut s = session();
    let (outer, hole) = frame(&mut s);
    let g = group(&mut s, &[outer, hole], "pathfinder.subtract");
    select(&mut s, &[g]);
    let r = s.execute("addon.cutting.bridges", &json!({})).unwrap();
    assert_eq!((&r["islands"], &r["bridges"]), (&json!(1), &json!(1)));
}

/// Trap and Stencil Bridges evaluate live effects, which the stroke trimming setting changes, so each
/// journals the value it used: the one given, or else the preference.
#[test]
fn trap_and_stencil_bridges_journal_the_stroke_trimming_they_used() {
    let journaled = |s: &Session| {
        let (command, params) = s.journal.last().unwrap();
        (command.clone(), params["trimInnerStrokeLobes"].clone())
    };
    for given in [None, Some(true), Some(false)] {
        let params = given.map_or(json!({}), |trim| json!({"trimInnerStrokeLobes": trim}));
        let used = json!(given.unwrap_or(false));

        let mut s = session();
        let (outer, hole) = frame(&mut s);
        let g = group(&mut s, &[outer, hole], "pathfinder.subtract");
        select(&mut s, &[g]);
        s.execute("addon.cutting.bridges", &params).unwrap();
        assert_eq!(journaled(&s), ("addon.cutting.bridges".to_string(), used.clone()));

        let mut s = session();
        let (left, right) = (bar(&mut s, 0.0, 50.0, yellow()), bar(&mut s, 50.0, 100.0, blue()));
        select(&mut s, &[left, right]);
        s.execute("object.pathfinder.trap", &params).unwrap();
        assert_eq!(journaled(&s), ("object.pathfinder.trap".to_string(), used));
    }
}

/// An overlapping red and a blue bar made one object by a command.
type Made = fn(&mut Session) -> NodeId;

/// `command` run on two overlapping bars, red from 0 to 100 and blue from 50 to 150: the object it
/// makes.
fn made(s: &mut Session, command: &str, params: Value) -> NodeId {
    let bars = [bar(s, 0.0, 100.0, red()), bar(s, 50.0, 150.0, blue())];
    select(s, &bars);
    let r = s.execute(command, &params).unwrap();
    NodeId(r["id"].as_u64().unwrap())
}

fn envelope(s: &mut Session) -> NodeId {
    made(s, "object.envelope.makeWithMesh", json!({"rows": 1, "cols": 1}))
}

fn blend(s: &mut Session) -> NodeId {
    made(s, "object.blend.make", json!({"steps": 1}))
}

fn repeat(s: &mut Session) -> NodeId {
    made(s, "object.repeat.grid", json!({"rows": 1, "cols": 2, "hSpacing": 20, "vSpacing": 20}))
}

/// The commands that give an object's art back or make it plain, with what makes such an object and
/// whether the art still draws as the object did.
const TAKEN_APART: [(&str, Made, bool); 6] = [
    ("object.envelope.release", envelope, false),
    ("object.envelope.expand", envelope, true),
    ("object.blend.release", blend, false),
    ("object.blend.expand", blend, true),
    ("object.repeat.release", repeat, false),
    ("object.repeat.expand", repeat, true),
];

/// The colors at the red bar's left end and the blue bar's right end.
fn ends(s: &Session) -> [[u8; 4]; 2] {
    let img = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, Rect::new(0.0, 0.0, 150.0, 100.0), 1.0, true);
    [img.pixel(5, 50), img.pixel(145, 50)]
}

/// How many groups and layers of the document combine their members by a Pathfinder effect.
fn combining(s: &Session) -> usize {
    let mut count = 0;
    s.doc().unwrap().doc.walk(|n| count += usize::from(vectorcraft_render::effects::has_pathfinder(n)));
    count
}

/// A visible Pathfinder effect on an envelope, a blend or a repeat does nothing, and the command that
/// takes the object apart leaves the art it leaves without the effect.
#[test]
fn taking_an_object_apart_does_not_combine_its_art_by_the_objects_effect() {
    for (command, make, draws_the_same) in TAKEN_APART {
        let [plain, with_effect] = [false, true].map(|effect| {
            let mut s = session();
            let id = make(&mut s);
            if effect {
                add_effect(&mut s, id, "pathfinder.add", true);
            }
            let before = ends(&s);
            assert_ne!(before[0], before[1], "{command}: the object draws both bars");
            select(&mut s, &[id]);
            s.execute(command, &json!({})).unwrap();
            if draws_the_same {
                assert_eq!(ends(&s), before, "{command}, effect: {effect}");
            }
            assert_eq!(combining(&s), 0, "{command}, effect: {effect}");
            s.doc().unwrap().doc.layers.clone()
        });
        assert!(with_effect == plain, "{command} gives the art it gives without the effect");
    }
}

/// The faces that a 3D effect builds from an envelope, a blend or a repeat are combined by its
/// Pathfinder effect, and the group that takes the object's place carries both effects.
#[test]
fn taking_an_object_with_a_3d_effect_apart_combines_its_faces() {
    for (command, make, _) in TAKEN_APART {
        let mut s = session();
        let id = make(&mut s);
        add_effect(&mut s, id, "threeD.extrude", true);
        add_effect(&mut s, id, "pathfinder.add", true);
        select(&mut s, &[id]);
        s.execute(command, &json!({})).unwrap();
        assert_eq!(listed(&s), ["threeD.extrude", "pathfinder.add"], "{command}");
        assert_eq!(combining(&s), 1, "{command}");
    }
}

/// The ids of the effects listed in the document, outermost object first.
fn listed(s: &Session) -> Vec<String> {
    let mut ids = vec![];
    s.doc().unwrap().doc.walk(|n| ids.extend(n.appearance.effects.iter().map(|e| e.id.clone())));
    ids
}

/// The object that `command` makes of two bars, red from 0 to 100 and blue from 50 to 150, with an
/// Extrude and an Add effect. With `image`, the red bar is in a group with an image, which Extrude
/// builds nothing from.
fn extruded(s: &mut Session, (command, params): (&str, Value), image: bool) -> NodeId {
    let mut red_key = bar(s, 0.0, 100.0, red());
    if image {
        let data = vectorcraft_format::base64_encode(&crate::tests_links::png(30, 30, [0, 255, 0]));
        s.execute("file.place", &json!({"name": "green.png", "dataBase64": data, "at": [50, 50], "link": false})).unwrap();
        let picture = s.doc().unwrap().selection.objects[0];
        assert!(matches!(node(s, picture).kind, NodeKind::Image(_)));
        select(s, &[red_key, picture]);
        s.execute("object.group", &json!({})).unwrap();
        red_key = s.doc().unwrap().selection.objects[0];
    }
    let blue_key = bar(s, 50.0, 150.0, blue());
    select(s, &[red_key, blue_key]);
    let r = s.execute(command, &params).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    add_effect(s, id, "threeD.extrude", true);
    add_effect(s, id, "pathfinder.add", true);
    id
}

fn extruded_blend(s: &mut Session, image: bool) -> NodeId {
    extruded(s, ("object.blend.make", json!({"steps": 1})), image)
}

/// What makes an envelope and a repeat, with the commands that release and expand each.
fn envelope_and_repeat() -> [((&'static str, Value), &'static str, &'static str); 2] {
    [
        (("object.envelope.makeWithMesh", json!({"rows": 1, "cols": 1})), "object.envelope.release", "object.envelope.expand"),
        (("object.repeat.grid", json!({"rows": 1, "cols": 2, "hSpacing": 20, "vSpacing": 20})), "object.repeat.release", "object.repeat.expand"),
    ]
}

/// The clip group of object `id` as the clipping path and a bar over it.
fn clip_by(s: &mut Session, id: NodeId) {
    let shown = bar(s, 0.0, 150.0, yellow());
    select(s, &[id, shown]);
    s.execute("object.group", &json!({})).unwrap();
    let g = s.doc().unwrap().selection.objects[0];
    edit(s, g, |n| {
        let NodeKind::Group { clip, .. } = &mut n.kind else { panic!("a group") };
        *clip = true;
    });
    assert_eq!(node(s, g).children().unwrap()[0].id, id, "the object clips");
}

/// The drawing of the area around the bars and their copies.
fn drawing(s: &Session) -> Vec<u8> {
    let area = Rect::new(-100.0, -100.0, 450.0, 200.0);
    vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, area, 1.0, true).pixels
}

/// The largest difference between two drawings in one channel of one pixel.
fn apart(a: &[u8], b: &[u8]) -> u8 {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap()
}

/// An envelope or a repeat whose 3D effect builds nothing, as it holds an image, draws its flat art
/// apart. The group that Release and Expand leave does not carry the object's Pathfinder effect,
/// which would unite that art, and Expand leaves the drawing as it was.
#[test]
fn an_envelope_or_a_repeat_without_3d_faces_stays_apart_when_it_is_taken_apart() {
    for (make, release, expand) in envelope_and_repeat() {
        for command in [release, expand] {
            let mut s = session();
            let id = extruded(&mut s, make.clone(), true);
            let shown = ends(&s);
            assert_ne!(shown[0], shown[1], "{command}: both bars are drawn flat");
            let before = drawing(&s);
            run_in_one_step(&mut s, id, command);
            assert_eq!(listed(&s), ["threeD.extrude"], "{command}");
            assert_eq!(combining(&s), 0, "{command}");
            if command == expand {
                let off = apart(&before, &drawing(&s));
                assert!(off <= 1, "{command} changes the drawing by {off}");
            }
        }
    }
}

/// Expanding an envelope or a repeat whose Pathfinder effect combines the faces of its solids draws
/// what the object did.
#[test]
fn an_expanded_envelope_or_repeat_with_3d_faces_draws_as_the_object() {
    for (make, _, expand) in envelope_and_repeat() {
        let mut s = session();
        let id = extruded(&mut s, make, false);
        let combined = drawing(&s);
        edit(&mut s, id, |n| n.appearance.effects.retain(|e| e.id != "pathfinder.add"));
        assert!(apart(&combined, &drawing(&s)) > 20, "{expand}: the effect combines the faces");
        add_effect(&mut s, id, "pathfinder.add", true);
        run_in_one_step(&mut s, id, expand);
        assert_eq!(listed(&s), ["threeD.extrude", "pathfinder.add"], "{expand}");
        let off = apart(&combined, &drawing(&s));
        assert!(off <= 1, "{expand} changes the drawing by {off}");
    }
}

/// An envelope or a repeat that is the clipping path of a group clips by its flat art, so the group
/// that takes its place carries no Pathfinder effect.
#[test]
fn an_envelope_or_a_repeat_taken_apart_in_a_clipping_path_carries_no_pathfinder_effect() {
    for (make, release, expand) in envelope_and_repeat() {
        for command in [release, expand] {
            let mut s = session();
            let id = extruded(&mut s, make.clone(), false);
            clip_by(&mut s, id);
            run_in_one_step(&mut s, id, command);
            assert_eq!(listed(&s), ["threeD.extrude"], "{command}");
        }
    }
}

/// A Repeater of the two bars in a group, in a boundary of 400 by 250 pt, with an Extrude and an Add
/// effect. With `image`, the group holds an image too.
fn extruded_repeater(s: &mut Session, image: bool) -> NodeId {
    let shape = extruded(s, ("object.group", json!({})), image);
    edit(s, shape, |n| n.appearance.effects.clear());
    let r = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 400, "height": 250})).unwrap();
    let boundary = NodeId(r["id"].as_u64().unwrap());
    select(s, &[shape, boundary]);
    let r = s.execute("object.repeater.make", &json!({"clipped": false})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    add_effect(s, id, "threeD.extrude", true);
    add_effect(s, id, "pathfinder.add", true);
    id
}

/// The art that a Repeater releases holds its boundary, which the Repeater does not draw, so its
/// Pathfinder effect, which would unite the shapes with the boundary, is left off. Expand makes a
/// group of the copies alone and keeps it.
#[test]
fn a_released_repeater_is_not_combined_with_its_boundary() {
    for (command, kept) in
        [("object.repeat.release", &["threeD.extrude"] as &[&str]), ("object.repeat.expand", &["threeD.extrude", "pathfinder.add"])]
    {
        let mut s = session();
        let id = extruded_repeater(&mut s, false);
        run_in_one_step(&mut s, id, command);
        assert_eq!(listed(&s), kept, "{command}");
    }
}

/// The symbol set that a Repeater becomes carries the Repeater's Pathfinder effect only when its 3D
/// effect builds faces from the instances: not when the symbol holds an image.
#[test]
fn a_symbol_set_carries_the_repeaters_pathfinder_effect_only_for_3d_faces() {
    for image in [false, true] {
        let mut s = session();
        let id = extruded_repeater(&mut s, image);
        select(&mut s, &[id]);
        s.execute("object.repeater.toSymbolSet", &json!({})).unwrap();
        let kept: &[&str] = if image { &["threeD.extrude"] } else { &["threeD.extrude", "pathfinder.add"] };
        assert_eq!(listed(&s), kept, "image: {image}");
    }
}

/// Runs `command` on `id` and checks that it is one undo step, which gives back the document before.
/// The document is left as `command` makes it.
fn run_in_one_step(s: &mut Session, id: NodeId, command: &str) {
    select(s, &[id]);
    let before = s.doc().unwrap().doc.layers.clone();
    let steps = s.doc().unwrap().history.undo.len();
    s.execute(command, &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{command}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.layers == before, "{command}: undone");
    s.execute("edit.redo", &json!({})).unwrap();
}

/// A blend whose 3D effect builds nothing, as it holds an image, draws its flat keys apart. The group
/// that Release, the blend's Expand and Object › Expand leave draws them apart too: it does not carry
/// the blend's Pathfinder effect, which would unite them.
#[test]
fn a_blend_without_3d_faces_stays_apart_when_it_is_taken_apart() {
    for (command, kept) in
        [("object.blend.release", Some("threeD.extrude")), ("object.blend.expand", Some("threeD.extrude")), ("object.expand", None)]
    {
        let mut s = session();
        let id = extruded_blend(&mut s, true);
        let before = ends(&s);
        assert_ne!(before[0], before[1], "{command}: both keys are drawn flat");
        run_in_one_step(&mut s, id, command);
        assert_eq!(ends(&s), before, "{command}");
        assert_eq!(combining(&s), 0, "{command}");
        let ids = listed(&s);
        assert!(!ids.iter().any(|id| id == "pathfinder.add"), "{command}: {ids:?}");
        if let Some(kept) = kept {
            assert_eq!(ids, [kept], "{command}");
        }
    }
}

/// Expanding a blend draws what the blend did, with a 3D effect that builds solids from it and with
/// one that builds nothing. Expand leaves a knockout group. Where no solids are built, its flat
/// steps are drawn in erase and add passes, which round a partly covered pixel at most one level
/// away from the blend, whose opaque steps are drawn over each other. With the knockout off, the
/// group draws exactly what the blend did.
#[test]
fn an_expanded_blend_with_a_3d_effect_draws_as_the_blend() {
    let pixels = |s: &Session| {
        let area = Rect::new(-100.0, -100.0, 250.0, 200.0);
        vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, area, 1.0, true).pixels
    };
    for image in [false, true] {
        let mut s = session();
        let id = extruded_blend(&mut s, image);
        let before = pixels(&s);
        run_in_one_step(&mut s, id, "object.blend.expand");
        assert!(apart(&pixels(&s), &before) <= u8::from(image), "image: {image}");
        assert_eq!(combining(&s), usize::from(!image), "image: {image}: the faces of the solids are combined");
        if image {
            edit(&mut s, id, |n| n.knockout = Knockout::Off);
            assert!(pixels(&s) == before, "the steps are the blend's");
        }
    }
}

/// A blend that is the clipping path of a group clips by its flat keys, so the group that takes its
/// place carries no Pathfinder effect, whether or not its 3D effect could build solids.
#[test]
fn a_blend_taken_apart_in_a_clipping_path_carries_no_pathfinder_effect() {
    for command in ["object.blend.release", "object.blend.expand"] {
        let mut s = session();
        let id = extruded_blend(&mut s, false);
        clip_by(&mut s, id);
        run_in_one_step(&mut s, id, command);
        assert_eq!(listed(&s), ["threeD.extrude"], "{command}");
    }
}

/// How many pixels of `area` are drawn red, and how many blue.
fn red_and_blue(s: &Session, area: Rect) -> [usize; 2] {
    let img = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, area, 2.0, true);
    let count = |on: usize, off: usize| img.pixels.as_chunks::<4>().0.iter().filter(|p| p[on] > 200 && p[off] < 100 && p[1] < 100).count();
    [count(0, 2), count(2, 0)]
}

/// A Revolve effect of 128 steps and an Add effect. Shaded, Revolve builds nothing from an outline of
/// more than 640 lines at that many steps.
fn revolved_and_united() -> [Effect; 2] {
    let effect = |id: &str, params: Value| Effect { id: id.into(), params, visible: true };
    [effect("threeD.revolve", json!({"segments": 128})), effect("pathfinder.add", json!({}))]
}

/// Create Outlines leaves type whose 3D effect builds nothing, for its many characters, in the colors
/// of its runs: the group carries no Pathfinder effect to unite them. It carries that effect where
/// the 3D effect builds solids.
#[test]
fn create_outlines_keeps_the_colors_of_type_without_3d_faces() {
    for (count, faces) in [(80, false), (1, true)] {
        let mut s = session();
        let letters = "H".repeat(count);
        let r = s.execute("text.create", &json!({"text": letters, "x": 10, "y": 40})).unwrap();
        let id = NodeId(r["id"].as_u64().unwrap());
        edit(&mut s, id, |n| {
            let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
            t.runs[0].style.size = 20.0;
            t.runs[0].style.fill = red();
            let mut style = t.runs[0].style.clone();
            style.fill = blue();
            t.runs.push(vectorcraft_doc::TextRun::new(&letters, style));
            n.appearance.effects.extend(revolved_and_united());
        });
        let area = Rect::new(0.0, 0.0, 3000.0, 60.0);
        let before = red_and_blue(&s, area);
        run_in_one_step(&mut s, id, "type.createOutlines");
        if faces {
            assert_eq!(listed(&s), ["threeD.revolve", "pathfinder.add"]);
        } else {
            assert!(before[0] > 0 && before[1] > 0, "both runs are drawn flat: {before:?}");
            let after = red_and_blue(&s, area);
            assert!(after[0] > 0 && after[1] > 0, "{after:?}, before {before:?}");
            assert_eq!(listed(&s), ["threeD.revolve"]);
        }
        assert_eq!(combining(&s), usize::from(faces), "{count} letters a run");
    }
}

/// Outline Stroke leaves the fill and the outlined stroke of a path whose 3D effect builds nothing in
/// their own colors, and combines the faces of one whose 3D effect builds solids.
#[test]
fn outline_stroke_keeps_the_colors_of_a_path_without_3d_faces() {
    for (corners, faces) in [(1400, false), (4, true)] {
        let mut s = session();
        let id = bar(&mut s, 0.0, 100.0, red());
        edit(&mut s, id, |n| {
            let mut circle = craft_geom::BezPath::new();
            for i in 0..corners {
                let (sin, cos) = (std::f64::consts::TAU * f64::from(i) / f64::from(corners)).sin_cos();
                let at = (50.0 + 40.0 * cos, 50.0 + 40.0 * sin);
                if i == 0 { circle.move_to(at) } else { circle.line_to(at) }
            }
            circle.close_path();
            let mut appearance = Appearance::basic(red(), blue(), 10.0);
            appearance.effects.extend(revolved_and_united());
            *n = Node::path(n.id, craft_geom::PathData::from_bezpath(&circle), appearance);
        });
        let colors = |s: &Session| {
            let img = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, Rect::new(0.0, 0.0, 100.0, 100.0), 1.0, true);
            [img.pixel(50, 50), img.pixel(10, 50)]
        };
        let before = colors(&s);
        run_in_one_step(&mut s, id, "object.path.outlineStroke");
        if faces {
            assert_eq!(listed(&s), ["threeD.revolve", "pathfinder.add"]);
        } else {
            assert_ne!(before[0], before[1], "the fill and the stroke are drawn flat");
            assert_eq!(colors(&s), before);
            assert_eq!(listed(&s), ["threeD.revolve"]);
        }
        assert_eq!(combining(&s), usize::from(faces), "{corners} corners");
    }
}

/// A hidden Pathfinder effect stays listed on the group that carries the object's effects.
#[test]
fn taking_an_object_apart_keeps_its_hidden_pathfinder_effect_listed() {
    for (command, make, _) in TAKEN_APART {
        let mut s = session();
        let id = make(&mut s);
        add_effect(&mut s, id, "pathfinder.add", false);
        select(&mut s, &[id]);
        s.execute(command, &json!({})).unwrap();
        let mut listed = vec![];
        s.doc().unwrap().doc.walk(|n| listed.extend(n.appearance.effects.iter().map(|e| (e.id.clone(), e.visible))));
        assert_eq!(listed, [("pathfinder.add".to_string(), false)], "{command}");
    }
}

/// A group in an envelope keeps its Pathfinder effect and still combines its members after Release.
#[test]
fn release_envelope_keeps_the_effect_of_a_group_in_it() {
    let mut s = session();
    let bars = [bar(&mut s, 0.0, 100.0, red()), bar(&mut s, 50.0, 150.0, blue())];
    let g = group(&mut s, &bars, "pathfinder.add");
    select(&mut s, &[g]);
    let r = s.execute("object.envelope.makeWithMesh", &json!({"rows": 1, "cols": 1})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    add_effect(&mut s, id, "pathfinder.add", true);
    select(&mut s, &[id]);
    s.execute("object.envelope.release", &json!({})).unwrap();
    let mut united = vec![];
    s.doc().unwrap().doc.walk(|n| {
        if vectorcraft_render::effects::has_pathfinder(n) {
            united.push(n.children().map(Vec::len));
        }
    });
    assert_eq!(united, [Some(2)], "only the group of the two bars");
}

/// An envelope of type that is the clipping path of a group clips by flat characters. Expanded, its
/// art lists no Pathfinder effect, which would combine them; elsewhere it combines the 3D faces.
#[test]
fn expand_envelope_leaves_the_effect_of_type_off_a_clipping_path() {
    for clips in [true, false] {
        let mut s = session();
        let r = s.execute("text.create", &json!({"text": "Hi", "x": 20, "y": 60})).unwrap();
        let text = NodeId(r["id"].as_u64().unwrap());
        let extrude = Effect { id: "threeD.extrude".into(), params: json!({"depth": 20, "position": "isometricTop"}), visible: true };
        edit(&mut s, text, |n| n.appearance.effects.push(extrude));
        add_effect(&mut s, text, "pathfinder.intersect", true);
        select(&mut s, &[text]);
        let r = s.execute("object.envelope.makeWithMesh", &json!({"rows": 1, "cols": 1})).unwrap();
        let holder = NodeId(r["id"].as_u64().unwrap());
        // The envelope goes in a group with a rectangle over it.
        let mut id = holder;
        s.edit("test", |d, _| {
            let mut envelope = d.node(holder).cloned().unwrap();
            id = d.alloc_id();
            envelope.id = id;
            let NodeKind::Envelope { options, .. } = &mut envelope.kind else { panic!("an envelope") };
            options.distort_appearance = false;
            let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)), Appearance::basic(red(), Paint::None, 0.0));
            d.node_mut(holder).unwrap().kind = NodeKind::Group { children: vec![envelope.into(), square.into()], clip: clips };
            Ok(())
        })
        .unwrap();
        select(&mut s, &[id]);
        s.execute("object.envelope.expand", &json!({})).unwrap();
        let mut listed = vec![];
        node(&s, id).walk(&mut |n| listed.extend(n.appearance.effects.iter().map(|e| e.id.clone())));
        let kept: &[&str] = if clips { &["threeD.extrude"] } else { &["threeD.extrude", "pathfinder.intersect"] };
        assert_eq!(listed, kept, "clips: {clips}");
    }
}

/// Expand Appearance of an envelope in a group with a 3D effect makes the type it bends one shape in a
/// group, and no two of the objects it leaves have the same id.
#[test]
fn expand_appearance_in_a_3d_group_gives_the_shape_of_bent_type_its_own_id() {
    let mut s = session();
    let r = s.execute("text.create", &json!({"text": "Hi", "x": 20, "y": 60})).unwrap();
    let text = NodeId(r["id"].as_u64().unwrap());
    edit(&mut s, text, |n| {
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        let mut run = t.runs[0].clone();
        run.style.fill = red();
        t.runs.push(run);
    });
    select(&mut s, &[text]);
    let r = s.execute("object.envelope.makeWithMesh", &json!({"rows": 1, "cols": 1})).unwrap();
    let envelope = NodeId(r["id"].as_u64().unwrap());
    let solid = group(&mut s, &[envelope], "threeD.extrude");
    let moved = Effect { id: "distort.transform".into(), params: json!({"moveH": 10}), visible: true };
    edit(&mut s, envelope, |n| n.appearance.effects.push(moved));
    select(&mut s, &[envelope]);
    s.execute("effect.expandAppearance", &json!({})).unwrap();

    let (mut paths, mut ids) = (0, std::collections::HashSet::new());
    node(&s, solid).walk(&mut |n| {
        paths += usize::from(n.path_data().is_some());
        assert!(ids.insert(n.id), "{:?} is the id of two objects", n.id);
    });
    assert_eq!(paths, 1, "the two runs are one shape");
}

/// Outline Stroke puts the fill and the outlined stroke of a path in a group, without the path's
/// visible Pathfinder effect. One part alone is no group and keeps the effect listed.
#[test]
fn outline_stroke_does_not_combine_a_fill_and_its_stroke_by_the_paths_effect() {
    let outlined = |fill: Paint, visible: bool| {
        let mut s = session();
        let id = bar(&mut s, 0.0, 100.0, red());
        edit(&mut s, id, |n| n.appearance = Appearance::basic(fill, blue(), 10.0).into());
        add_effect(&mut s, id, "pathfinder.add", visible);
        select(&mut s, &[id]);
        let r = s.execute("object.path.outlineStroke", &json!({})).unwrap();
        let n = node(&s, NodeId(r["ids"][0].as_u64().unwrap()));
        assert_eq!(combining(&s), 0);
        n
    };
    let both = outlined(red(), true);
    assert_eq!(both.children().map(Vec::len), Some(2), "the fill and the outlined stroke");
    assert!(both.appearance.effects.is_empty());
    let hidden = outlined(red(), false);
    assert_eq!(hidden.children().map(Vec::len), Some(2));
    assert_eq!(hidden.appearance.effects.len(), 1, "a hidden effect stays listed");
    let stroke = outlined(Paint::None, true);
    assert!(!matches!(stroke.kind, NodeKind::Group { .. }));
    assert_eq!(stroke.appearance.effects.len(), 1);
}

/// Stencil Bridges names the effect when it leaves nothing of the art.
#[test]
fn stencil_bridges_name_an_effect_that_leaves_nothing() {
    let mut s = session();
    let (a, b) = (bar(&mut s, 0.0, 100.0, red()), bar(&mut s, 50.0, 150.0, red()));
    let gone = compound(&mut s, &[a, b], "add", red(), "pathfinder.crop");
    select(&mut s, &[gone]);
    let e = s.execute("addon.cutting.bridges", &json!({})).unwrap_err().to_string();
    assert!(e.contains("effects of the selected art leave nothing"), "{e}");
}
