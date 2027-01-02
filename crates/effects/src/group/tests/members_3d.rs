//! The geometry effects of a group or layer reshape the art that its members' 3D effects draw.

use super::super::three_d::{BUILT, keeping_three_d_members, with_dropped_room, with_flat_room, with_three_d_room};
use super::*;
use crate::solids::Build;

fn doc() -> Document {
    Document::new(800.0, 800.0)
}

/// Extrude & Bevel, 60 pt deep and seen from above: the art is wider than the square it is made from.
fn extrude() -> Effect {
    effect(crate::solids::EXTRUDE, serde_json::json!({"depth": 60, "rotationX": 45, "rotationY": -35.264, "rotationZ": 30}))
}

/// [`square_at_100`] with id `id` and `effects`.
fn square_with(id: u64, effects: Vec<Effect>) -> Node {
    let mut n = square_at_100();
    n.id = NodeId(id);
    n.appearance.effects = effects;
    n
}

/// The box of the art `n` draws outside a group, with the effects listed after its 3D effect applied.
fn own_box(d: &Document, n: &Node) -> Rect {
    drawn_bounds(&crate::rendered::three_d_art(Some(d), n, Build::Vector).unwrap()).unwrap()
}

/// How many visible 3D effects are left on `n`, the objects in it and their fills and strokes.
fn three_d_left(n: &Node) -> usize {
    let count = |fx: &[Effect]| fx.iter().filter(|e| e.visible && crate::is_three_d(&e.id)).count();
    let mut left = 0;
    n.walk(&mut |c| left += count(&c.appearance.effects) + c.appearance.items.iter().map(|i| count(i.effects())).sum::<usize>());
    left
}

/// How many members `f` built 3D art for, with what it returns.
fn built<T>(f: impl FnOnce() -> T) -> (usize, T) {
    let before = BUILT.get();
    let out = f();
    (BUILT.get() - before, out)
}

/// Asserts that a group with a 50% Transform draws `member` at `scale` times the size of `source`, the
/// art of an object with a 3D effect, around the same center.
fn assert_scaled(d: &Document, member: Node, source: Rect, scale: f64, what: &str) {
    let art = drawn_group(d, vec![member], scaled(50.0));
    assert_eq!(three_d_left(&art), 0, "{what}: the 3D effect is drawn before the group's effect");
    let drawn = drawn_bounds(&art).unwrap();
    assert!((drawn.width() - scale * source.width()).abs() < 1e-6, "{what}: {drawn:?} from {source:?}");
    assert!((drawn.height() - scale * source.height()).abs() < 1e-6, "{what}: {drawn:?} from {source:?}");
    assert!(drawn.center().distance(source.center()) < 1e-6, "{what}: {drawn:?} from {source:?}");
}

/// The search for 3D faces that the effects around an object show looks at a mask that objects share once, also
/// when each mask is shared by two objects in the art of the next, in the document or in the art of a symbol.
#[test]
fn the_search_for_shown_faces_looks_at_a_shared_mask_once() {
    thread_local! {
        static LOOKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    fn counted(_: &Node) -> bool {
        LOOKS.set(LOOKS.get() + 1);
        false
    }
    let mut art = square_with(1, vec![extrude()]);
    // A search that looks at each mask once for every object with it does not end.
    for level in 0..40 {
        let mask = vectorcraft_doc::OpacityMask::new(art, true);
        let masked = |id| Arc::new(Node::group(NodeId(id), vec![]).with_mask(Some(Box::new(mask.clone()))));
        art = Node::group(NodeId(10 * level + 10), vec![masked(10 * level + 11), masked(10 * level + 12)]);
    }
    assert!(!crate::group::places_faces(&doc(), &art, counted, true));
    assert_eq!(LOOKS.get(), 1, "the innermost object");
    let mut placing = doc();
    placing.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "s".into(), art: Arc::new(art) });
    assert!(!crate::group::places_faces(&placing, &instance_of(6, "s"), counted, true));
    assert_eq!(LOOKS.get(), 2, "the innermost object again");
}

/// The group's Transform scales the 3D art of a member, its depth included, for each kind of 3D effect,
/// on the object and on its fill or stroke.
#[test]
fn a_groups_transform_scales_the_3d_art_of_its_members() {
    let d = doc();
    let on_item = |appearance: Appearance, item: usize| {
        let mut n = square_with(1, vec![]);
        n.appearance = appearance.into();
        n.appearance.items[item].effects_mut().push(extrude());
        n
    };
    // The boxes of the square and of its 10 pt stroke: art without a 3D effect has one of them.
    let flat = [Rect::new(100.0, 100.0, 200.0, 200.0), Rect::new(95.0, 95.0, 205.0, 205.0)];
    let differs = |a: Rect, b: Rect| [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().any(|d| d.abs() > 1e-3);
    for (what, member) in [
        ("Extrude & Bevel", square_with(1, vec![extrude()])),
        ("Revolve", square_with(1, vec![effect(crate::REVOLVE, serde_json::json!({}))])),
        ("Inflate", square_with(1, vec![effect(crate::solids::INFLATE, serde_json::json!({"depth": 30, "rotationY": 40}))])),
        ("on the fill", on_item(black(), 0)),
        ("on the stroke", on_item(Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0), 1)),
    ] {
        let source = own_box(&d, &member);
        for flat in flat {
            assert!(differs(source, flat), "{what}: the source is 3D art, not flat: {source:?}");
        }
        assert_scaled(&d, member, source, 0.5, what);
    }
}

/// The member's effects before and after its 3D effect run in their listed order, and then the group's: a
/// 10 pt Offset Path, Extrude & Bevel and a 50% Transform, in a group with a 50% Transform, draw a quarter
/// of the extruded 120 pt square.
#[test]
fn a_members_effects_around_its_3d_effect_run_in_order_before_its_groups() {
    let d = doc();
    let extruded = own_box(&d, &square_with(1, vec![offset_10(), extrude()]));
    let member = square_with(1, vec![offset_10(), extrude(), scaled(50.0)]);
    assert_scaled(&d, member, extruded, 0.25, "offset, extruded and scaled");
}

/// The Offset Path of a group reshapes the 3D art in the symbol of an instance without effects, and in a
/// symbol nested in that, as it reshapes that art placed directly.
#[test]
fn a_groups_offset_reshapes_the_3d_art_in_the_symbols_of_plain_instances() {
    let solid = square_with(1, vec![extrude()]);
    let d = doc_with_symbols(vec![("s", solid.clone()), ("holder", Node::group(NodeId(21), vec![Arc::new(instance_of(7, "s"))]))]);
    let direct = drawn_bounds(&drawn_group(&d, vec![solid.clone()], offset_10())).unwrap();
    let source = own_box(&d, &solid);
    assert!(direct.width() > source.width(), "the offset reaches the faces: {direct:?} from {source:?}");
    for symbol in ["s", "holder"] {
        let art = drawn_group(&d, vec![instance_of(6, symbol)], offset_10());
        assert_eq!(three_d_left(&art), 0, "{symbol}: the 3D effect is drawn before the offset");
        let drawn = drawn_bounds(&art).unwrap();
        let apart = [drawn.x0 - direct.x0, drawn.y0 - direct.y0, drawn.x1 - direct.x1, drawn.y1 - direct.y1];
        assert!(apart.iter().fold(0.0_f64, |most, d| most.max(d.abs())) < 1e-6, "{symbol}: {drawn:?}, directly {direct:?}");
    }
}

/// A nested group's 3D effect, and those of the members of plain groups and of groups with effects of
/// their own, are drawn before the effects around them.
#[test]
fn the_3d_effects_of_nested_groups_are_drawn_before_the_groups_effects() {
    let d = doc();
    let group = |members: Vec<Node>, effects: Vec<Effect>| {
        let mut g = Node::group(NodeId(5), members.into_iter().map(Arc::new).collect());
        g.appearance.effects = effects;
        g
    };
    let solid = group(vec![square_with(1, vec![offset_10()])], vec![extrude()]);
    let source = own_box(&d, &solid);
    assert_scaled(&d, solid, source, 0.5, "a group with a 3D effect");
    let member = square_with(1, vec![extrude()]);
    let source = own_box(&d, &member);
    assert_scaled(&d, group(vec![member.clone()], vec![]), source, 0.5, "in a plain group");
    assert_scaled(&d, group(vec![member.clone()], vec![scaled(50.0)]), source, 0.25, "in a group with an effect");
    let (count, _) = built(|| drawn_group(&d, vec![group(vec![member], vec![scaled(50.0)])], scaled(50.0)));
    assert_eq!(count, 1, "the 3D art is built once for both groups");
}

/// The effects that type lists after its 3D effect run after it in a group with effects too.
#[test]
fn the_3d_art_of_type_takes_its_groups_effects() {
    if skip_without_craft_fonts() {
        return;
    }
    let d = doc();
    let style = CharStyle { size: 60.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let mut text = Node::new(NodeId(3), NodeKind::Text(Box::new(TextObject::point(Point::new(100.0, 200.0), "H", style))));
    text.appearance.effects = vec![extrude()];
    let source = own_box(&d, &text);
    text.appearance.effects.push(scaled(50.0));
    assert_scaled(&d, text, source, 0.25, "type");
}

/// The clipping path of a clip group and the art it clips take the group's effect together.
#[test]
fn a_clip_groups_effect_reshapes_the_3d_art_it_clips() {
    let d = doc();
    let member = square_with(1, vec![extrude()]);
    let source = own_box(&d, &member);
    let clip = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 400.0, 400.0)), Appearance::default());
    let mut g = with_effect(Node::group(NodeId(10), vec![Arc::new(clip), Arc::new(member)]), scaled(50.0));
    g.set_clips(true);
    let art = evaluate_container(Some(&d), &g).unwrap();
    assert_eq!(three_d_left(&art), 0);
    let clipped = art.children().unwrap().iter().skip(1).filter_map(|c| drawn_bounds(c)).reduce(|a, b| a.union(b)).unwrap();
    assert!((clipped.width() - source.width() / 2.0).abs() < 1e-6, "{clipped:?} from {source:?}");
}

/// The 3D art in a linked opacity mask takes the effect of the group around the masked member. An unlinked
/// mask keeps its effects and its place.
#[test]
fn the_3d_art_in_a_members_linked_mask_takes_its_groups_effects() {
    let d = doc();
    let mask = square_with(4, vec![extrude()]);
    let source = own_box(&d, &mask);
    let masked = |linked: bool| {
        let art = drawn_group(&d, vec![masked_by(square_with(1, vec![]), mask.clone(), linked)], scaled(50.0));
        let mut masks = vec![];
        art.walk(&mut |c| masks.extend(c.extras().mask.as_deref().map(|m| m.art.clone())));
        let [mask] = masks.as_slice() else { panic!("one mask: {masks:?}") };
        (**mask).clone()
    };
    let linked = masked(true);
    assert_eq!(three_d_left(&linked), 0);
    let drawn = drawn_bounds(&linked).unwrap();
    assert!((drawn.width() - source.width() / 2.0).abs() < 1e-6, "{drawn:?} from {source:?}");
    let unlinked = masked(false);
    assert_eq!((three_d_left(&unlinked), unlinked.geometric_bounds()), (1, mask.geometric_bounds()));
}

/// An enabled mask draws its root also when that is hidden, so the group's effect reshapes the 3D art of a
/// hidden root, which stays hidden. In a disabled mask a hidden root keeps its 3D effect.
#[test]
fn the_3d_art_of_a_masks_hidden_root_takes_its_groups_effects() {
    let d = doc();
    let mask = square_with(4, vec![extrude()]);
    let source = own_box(&d, &mask);
    for disabled in [false, true] {
        let mut member = masked_by(square_with(1, vec![]), Node { visible: false, ..mask.clone() }, true);
        member.extras_mut().mask.as_mut().unwrap().disabled = disabled;
        let art = drawn_group(&d, vec![member], scaled(50.0));
        let mut roots = vec![];
        art.walk(&mut |c| roots.extend(c.extras().mask.as_deref().map(|m| (*m.art).clone())));
        assert_eq!(roots.len(), 1, "one mask: {roots:?}");
        let root = roots.remove(0);
        assert_eq!((root.visible, three_d_left(&root)), (false, usize::from(disabled)), "disabled: {disabled}");
        if !disabled {
            let drawn = drawn_bounds(&Node { visible: true, ..root }).unwrap();
            assert!((drawn.width() - source.width() / 2.0).abs() < 1e-6, "{drawn:?} from {source:?}");
        }
    }
}

/// The 3D art of a hidden member is not built, and that of one at 0% opacity keeps the opacity.
#[test]
fn hidden_members_build_no_3d_art_and_transparent_ones_keep_their_opacity() {
    let d = doc();
    let mut hidden = square_with(1, vec![extrude()]);
    hidden.visible = false;
    let (count, _) = built(|| drawn_group(&d, vec![hidden, square_with(2, vec![])], scaled(50.0)));
    assert_eq!(count, 0);
    let mut clear = square_with(1, vec![extrude()]);
    clear.opacity = 0.0;
    let (count, art) = built(|| drawn_group(&d, vec![clear], scaled(50.0)));
    assert_eq!((count, three_d_left(&art)), (1, 0));
    assert_eq!(art.children().unwrap().iter().map(|c| c.opacity).collect::<Vec<_>>(), [0.0]);
}

/// The 3D art of an object is one element of a knockout group. That of a nested group keeps the group's own
/// knockout setting.
#[test]
fn the_3d_art_of_an_object_is_one_element_of_a_knockout_group() {
    use vectorcraft_doc::Knockout;
    let d = doc();
    let mut nested = with_effect(Node::group(NodeId(5), vec![Arc::new(square_with(2, vec![]))]), extrude());
    nested.knockout = Knockout::On;
    let art = drawn_group(&d, vec![square_with(1, vec![extrude()]), nested], scaled(50.0));
    assert_eq!(three_d_left(&art), 0);
    assert_eq!(art.children().unwrap().iter().map(|c| c.knockout).collect::<Vec<_>>(), [Knockout::Off, Knockout::On]);
}

/// Clicks and marquees test the objects of a nested group by their own ids, with its 3D effect left on it.
#[test]
fn the_art_for_clicks_keeps_the_objects_of_a_nested_3d_group() {
    let d = doc();
    let nested = with_effect(Node::group(NodeId(5), vec![Arc::new(square_with(1, vec![])), Arc::new(square_with(2, vec![]))]), extrude());
    let group = with_effect(Node::group(NodeId(10), vec![Arc::new(nested)]), scaled(50.0));
    let symbols = d.symbol_boxes();
    for art in [crate::preview::drawn_art(&symbols, &group), crate::preview::drawn_own_art(&symbols, &group)] {
        let art = art.unwrap();
        let mut ids = vec![];
        art.walk(&mut |c| ids.push(c.id.0));
        assert!(ids.contains(&1) && ids.contains(&2), "{ids:?}");
        assert_eq!(three_d_left(&art), 1);
    }
}

/// The art for clicks places each object where the canvas draws it: the group's effect takes the box of the
/// 3D art, after the member's own effects, and the 3D art itself is not in the result.
#[test]
fn the_art_for_clicks_lies_where_the_group_draws_its_members() {
    let d = doc();
    let moved = effect("distort.transform", serde_json::json!({"moveH": 200}));
    let members = || vec![square_with(1, vec![]), square_with(2, vec![extrude(), moved.clone()])];
    let box_of = |art: &Node, id: u64| {
        let mut found = None;
        art.walk(&mut |c| {
            if found.is_none() && c.id.0 == id {
                found = c.geometric_bounds();
            }
        });
        found.unwrap()
    };
    let canvas = box_of(&drawn_group(&d, members(), scaled(50.0)), 1);
    let group = with_effect(Node::group(NodeId(10), members().into_iter().map(Arc::new).collect()), scaled(50.0));
    let symbols = d.symbol_boxes();
    for (what, art) in [
        ("drawn_art", crate::preview::drawn_art(&symbols, &group)),
        ("drawn_own_art", crate::preview::drawn_own_art(&symbols, &group)),
        ("evaluate_container_unprojected", crate::evaluate_container_unprojected(Some(&d), &group)),
    ] {
        let art = art.unwrap();
        let (flat, solid) = (box_of(&art, 1), box_of(&art, 2));
        assert!(flat.center().distance(canvas.center()) < 1e-6, "{what}: {flat:?}, drawn at {canvas:?}");
        assert!((solid.width() - flat.width()).abs() < 1e-6, "{what}: {solid:?} beside {flat:?}");
        assert!((solid.x0 - flat.x0 - 100.0).abs() < 1e-6, "{what}: the group's Transform halves the move: {solid:?} beside {flat:?}");
        assert_eq!(art.children().unwrap().len(), 2, "{what}");
        let mut marks = 0;
        art.walk(&mut |c| marks += usize::from(c.extras().measured_by_last));
        assert_eq!(marks, 0, "{what}");
    }
}

/// The effects of a member with a 3D effect run before the group's in the art for clicks too: those of a
/// symbol instance and of an object in a nested group with the 3D effect. The member keeps its opacity.
#[test]
fn the_art_for_clicks_applies_a_3d_members_other_effects_before_the_groups() {
    let d = doc_with_symbols(vec![("s", Node::group(NodeId(21), vec![Arc::new(square_with(1, vec![]))]))]);
    let moved = || effect("distort.transform", serde_json::json!({"moveH": 200}));
    let mut instance = with_effect(instance_of(30, "s"), extrude());
    instance.appearance.effects.push(moved());
    let nested = with_effect(Node::group(NodeId(5), vec![Arc::new(square_with(1, vec![moved()]))]), extrude());
    let mut path = square_with(1, vec![extrude(), moved()]);
    path.opacity = 0.0;
    let symbols = d.symbol_boxes();
    for (what, member, opacity) in [("an instance", instance, 1.0), ("a nested group", nested, 1.0), ("a path", path, 0.0)] {
        let beside = Node { id: NodeId(40), ..square_with(1, vec![]) };
        let group = with_effect(Node::group(NodeId(10), vec![Arc::new(beside), Arc::new(member)]), scaled(50.0));
        let art = crate::preview::drawn_art(&symbols, &group).unwrap();
        let [beside, member] = art.children().unwrap().as_slice() else { panic!("{what}: two members") };
        let (a, b) = (beside.geometric_bounds().unwrap(), member.geometric_bounds().unwrap());
        assert!((b.x0 - a.x0 - 100.0).abs() < 1e-6, "{what}: {b:?} beside {a:?}");
        assert_eq!(member.opacity, opacity, "{what}");
    }
}

/// The copies that a Transform effect after a raster effect makes of a group lie where the canvas draws
/// them in the art for clicks.
#[test]
fn the_art_for_clicks_copies_a_group_about_the_box_of_its_3d_art() {
    let d = doc();
    let moved = effect("distort.transform", serde_json::json!({"moveH": 200}));
    let mut group = Node::group(NodeId(10), vec![Arc::new(square_with(1, vec![])), Arc::new(square_with(2, vec![extrude(), moved]))]);
    let copied = effect("distort.transform", serde_json::json!({"scaleH": 50, "scaleV": 50, "copies": 1}));
    group.appearance.effects = vec![effect("stylize.dropShadow", serde_json::json!({})), copied];
    let squares = |art: &Node| {
        let mut out = vec![];
        art.walk(&mut |c| {
            if c.id == NodeId(1) && matches!(c.kind, NodeKind::Path { .. }) {
                out.extend(c.geometric_bounds());
            }
        });
        out
    };
    let canvas = squares(&evaluate_container(Some(&d), &group).unwrap());
    let clicks = squares(&crate::preview::drawn_art(&d.symbol_boxes(), &group).unwrap());
    assert_eq!((canvas.len(), clicks.len()), (2, 2), "{canvas:?} {clicks:?}");
    for (a, b) in canvas.iter().zip(&clicks) {
        assert!(a.center().distance(b.center()) < 1e-6, "{a:?} is clicked at {b:?}");
    }
}

/// The flat outlines in the art for clicks keep to one total of objects. Once it is reached, or a member's
/// outlines pass it, that member and those after it keep their own effects past the group's.
#[test]
fn the_flat_outlines_in_the_art_for_clicks_keep_to_one_total() {
    let d = doc();
    let group = |copies: u32| {
        let moved = effect("distort.transform", serde_json::json!({"moveH": 200, "copies": copies}));
        let members = [2, 3].map(|id| Arc::new(square_with(id, vec![extrude(), moved.clone()])));
        with_effect(Node::group(NodeId(10), members.to_vec()), scaled(50.0))
    };
    let symbols = d.symbol_boxes();
    // The ids of the paths that still have their own Transform effect.
    let keep_theirs = |room: u64, copies: u32| {
        let art = with_flat_room(room, || crate::preview::drawn_own_art(&symbols, &group(copies))).unwrap();
        let mut ids = vec![];
        art.walk(&mut |c| ids.extend(c.appearance.effects.iter().filter(|e| e.visible && e.id == "distort.transform").map(|_| c.id.0)));
        ids
    };
    assert_eq!(keep_theirs(crate::SYMBOL_ART_MAX_NODES, 0), Vec::<u64>::new());
    // A member's outline is two objects: a group and the path in it.
    assert_eq!(keep_theirs(2, 0), vec![3_u64], "the first outline takes the room");
    assert_eq!(keep_theirs(1, 0), vec![2_u64, 3], "the first outline passes the room");
    assert_eq!(keep_theirs(crate::SYMBOL_ART_MAX_NODES, 2), Vec::<u64>::new());
    assert_eq!(keep_theirs(2, 2), vec![2_u64, 3], "the first member's outline and its copies pass the room");
}

/// A 3D effect on a symbol instance builds from the outlines of the objects in the symbol, not from the
/// faces that a 3D effect in it draws.
#[test]
fn a_3d_effect_on_an_instance_builds_no_3d_art_of_its_members() {
    let solid = with_effect(Node::group(NodeId(20), vec![Arc::new(square_with(1, vec![extrude()]))]), scaled(50.0));
    let d = doc_with_symbols(vec![("s", Node::group(NodeId(21), vec![Arc::new(solid)]))]);
    let mut instance = with_effect(instance_of(30, "s"), offset_10());
    instance.appearance.effects.push(extrude());
    let (count, art) = built(|| crate::rendered::three_d_art(Some(&d), &instance, Build::Vector));
    assert!(art.is_some());
    assert_eq!(count, 0);
}

/// A group with a fill of its own that paints, one with a Pathfinder effect, a compound shape, a group with
/// crop marks and any group without a document keep the 3D effects of their members after their own effects.
#[test]
fn groups_that_take_their_members_geometry_keep_the_3d_effects_after_their_own() {
    let d = doc();
    let g = || with_effect(Node::group(NodeId(10), vec![Arc::new(square_with(1, vec![extrude()]))]), scaled(50.0));
    let mut filled = g();
    filled.appearance.items = black().items;
    let united = with_effect(g(), effect("pathfinder.add", serde_json::json!({})));
    let marked = with_effect(g(), effect(crate::CROP_MARKS, serde_json::json!({})));
    let mut compound = compound_shape(ShapeMode::Add);
    compound.appearance.effects = vec![scaled(50.0)];
    for c in compound.children_mut().unwrap() {
        Arc::make_mut(c).appearance.effects.push(extrude());
    }
    for (what, doc, g) in [
        ("an own fill", Some(&d), &filled),
        ("a Pathfinder effect", Some(&d), &united),
        ("crop marks", Some(&d), &marked),
        ("a compound shape", Some(&d), &compound),
        ("no document", None, &g()),
    ] {
        let (count, art) = built(|| evaluate_container(doc, g));
        assert_eq!(count, 0, "{what}: {art:?}");
    }
    let member = evaluate_container(Some(&d), &filled).unwrap();
    assert_eq!(three_d_left(&member), 1, "the member of the filled group keeps its 3D effect: {member:?}");
}

/// Crop marks that a group's copies carry leave the 3D art of its members to be drawn before the copies are
/// made: the copies are those of a group with a shadow in place of the marks, and each has marks around its
/// art, also in a group with an effect. Clicks find the copies without the marks.
#[test]
fn copies_that_carry_crop_marks_copy_the_3d_art_of_their_members() {
    let d = doc();
    let copied = effect("distort.transform", serde_json::json!({"scaleH": 50, "scaleV": 50, "copies": 1}));
    let group = |first: Effect| {
        let mut g = Node::group(NodeId(10), vec![Arc::new(square_with(1, vec![extrude()]))]);
        g.appearance.effects = vec![first, copied.clone()];
        g
    };
    let marked = || group(effect(crate::CROP_MARKS, serde_json::json!({})));
    let shadowed = || group(effect("stylize.dropShadow", serde_json::json!({})));
    let nested = |member: Node| with_effect(Node::group(NodeId(20), vec![Arc::new(member)]), scaled(50.0));
    for (what, g, like) in [("alone", marked(), shadowed()), ("in a group", nested(marked()), nested(shadowed()))] {
        let (count, art) = built(|| evaluate_container(Some(&d), &g).unwrap());
        assert_eq!((count, three_d_left(&art)), (1, 0), "{what}: the 3D art is drawn once, before the copies");
        let mut carried = 0;
        art.walk(&mut |c| {
            if crate::is_marked_copy(c) {
                carried += 1;
                let [piece, marks] = c.children().unwrap().as_slice() else { panic!("{what}: a copy and its marks") };
                let (a, b) = (piece.geometric_bounds().unwrap(), marks.geometric_bounds().unwrap());
                assert!(b.x0 < a.x0 && b.y0 < a.y0 && b.x1 > a.x1 && b.y1 > a.y1, "{what}: marks {b:?} around {a:?}");
            }
        });
        assert_eq!(carried, 2, "{what}");
        let copies = drawn_bounds(&crate::without_carried_marks(&art)).unwrap();
        let want = drawn_bounds(&evaluate_container(Some(&d), &like).unwrap()).unwrap();
        let differs = [copies.x0 - want.x0, copies.y0 - want.y0, copies.x1 - want.x1, copies.y1 - want.y1].iter().any(|d| d.abs() > 1e-6);
        assert!(!differs, "{what}: {copies:?}, not {want:?}");
        let click = |g: &Node| crate::preview::drawn_art(&d.symbol_boxes(), g).unwrap();
        assert_eq!(drawn_bounds(&click(&g)), drawn_bounds(&click(&like)), "{what}: clicks");
        click(&g).walk(&mut |c| assert!(!crate::is_marked_copy(c), "{what}: no marks for clicks"));
    }
}

/// In Render Settings › Rendered a member draws its image, which the group's Transform moves and scales, and
/// the measured image has the same box and no pixels. An effect that reshapes paths alone takes the shaded faces,
/// and the object then has the warning for them.
#[test]
fn a_rendered_member_draws_its_image_under_a_transform_and_faces_under_a_path_effect() {
    let params =
        serde_json::json!({"depth": 60, "rotationX": 45, "rotationY": -35.264, "rotationZ": 30, "render": {"mode": "rendered", "quality": "low"}});
    // The layer of a new document has the id 1.
    let member = square_with(3, vec![effect(crate::solids::EXTRUDE, params)]);
    let mut d = doc();
    let images = |n: &Node| {
        let mut out = vec![];
        n.walk(&mut |c| {
            if let NodeKind::Image(i) = &c.kind {
                out.push((c.geometric_bounds().unwrap(), i.pixels.is_some()));
            }
        });
        out
    };
    let outside = images(&crate::rendered::three_d_art(Some(&d), &member, Build::Draw).unwrap());
    let [(outside, true)] = outside.as_slice() else { panic!("one image with pixels: {outside:?}") };
    let drawn = images(&crate::drawing_three_d_members(false, || drawn_group(&d, vec![member.clone()], scaled(50.0))));
    let [(drawn, true)] = drawn.as_slice() else { panic!("one image with pixels: {drawn:?}") };
    assert!((drawn.width() - outside.width() / 2.0).abs() < 1e-6, "{drawn:?} from {outside:?}");
    let measured = images(&crate::measuring_three_d_members(|| drawn_group(&d, vec![member.clone()], scaled(50.0))));
    let [(measured, false)] = measured.as_slice() else { panic!("one image without pixels: {measured:?}") };
    assert!((measured.width() - drawn.width()).abs() < 1e-6 && measured.center().distance(drawn.center()) < 1e-6, "{measured:?} {drawn:?}");

    let faces = crate::drawing_three_d_members(false, || drawn_group(&d, vec![member.clone()], offset_10()));
    assert_eq!((images(&faces).len(), three_d_left(&faces)), (0, 0), "{faces:?}");

    for (e, warning) in [(scaled(50.0), None), (offset_10(), Some(crate::rendered::PATHS_ONLY))] {
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, with_effect(Node::group(NodeId(10), vec![Arc::new(member.clone())]), e)).unwrap();
        assert_eq!(crate::rendered_warning(&d, d.node(NodeId(3)).unwrap()).as_deref(), warning);
        assert_eq!(crate::members_rendered_warning(&d, d.node(NodeId(10)).unwrap()).as_deref(), warning);
        d.remove(NodeId(10)).unwrap();
    }
}

/// When a limit on the work refuses the copies of the 3D art, the group draws as it does with its members' 3D
/// effects after its own, in the room that the dropped copies give back. Once the dropped evaluations have
/// made too many objects, the next group builds no 3D art.
#[test]
fn dropped_3d_art_leaves_a_limit_on_the_work_its_room_and_has_a_limit_of_its_own() {
    use vectorcraft_doc::live::with_inner_placement_work;
    let d = doc();
    let copies = || effect("distort.transform", serde_json::json!({"moveH": 200, "copies": 3}));
    let draw = || drawn_group(&d, vec![square_with(1, vec![extrude()])], copies());
    let within = |room: usize, f: &dyn Fn() -> Node| {
        let mut left = room;
        let art = with_inner_placement_work(&mut left, || (f(), 0)).map(|(art, _)| art);
        (art, room - left)
    };
    let (flat, flat_work) = within(100_000, &|| keeping_three_d_members(draw));
    let (solid, solid_work) = within(100_000, &draw);
    assert_eq!((three_d_left(&solid.unwrap()), solid_work > flat_work), (0, true), "{solid_work} and {flat_work} objects");

    let flat = format!("{:?}", flat.unwrap());
    with_dropped_room(1, || {
        for tried in [1, 0] {
            let (count, (art, work)) = built(|| within(solid_work - 1, &draw));
            assert_eq!((count, work), (tried, flat_work));
            assert_eq!(format!("{:?}", art.unwrap()), flat);
        }
    });
}

/// The objects in 3D art that is dropped for its number of objects count toward that limit too, so groups
/// with a count of their own each stop building it. Groups whose 3D art is used leave the limit as it is.
#[test]
fn groups_stop_building_3d_art_that_is_dropped_for_its_number_of_objects() {
    let d = doc();
    let member = square_with(1, vec![extrude()]);
    let each = crate::rendered::three_d_art(Some(&d), &member, Build::Vector).unwrap().count_with_masks() as u64;
    let draw = || drawn_group(&d, vec![member.clone()], scaled(50.0));
    let flat = format!("{:?}", keeping_three_d_members(draw));
    // Each group that fails has room for all but one object.
    with_dropped_room(2 * (each - 1), || {
        for _ in 0..4 {
            let (count, art) = built(|| with_three_d_room(each, draw));
            assert_eq!((count, three_d_left(&art)), (1, 0), "it fits");
        }
        for tried in [1, 1, 0] {
            let (count, art) = built(|| with_three_d_room(each - 1, draw));
            assert_eq!(count, tried);
            assert_eq!(format!("{art:?}"), flat);
        }
    });
}

/// The 3D art of a group in a symbol whose evaluation is dropped, and then that of the group around the
/// instance, counts once.
#[test]
fn dropped_3d_art_in_a_dropped_evaluation_counts_once() {
    let solid = with_effect(Node::group(NodeId(20), vec![Arc::new(square_with(1, vec![extrude()]))]), scaled(50.0));
    let d = doc_with_symbols(vec![("s", Node::group(NodeId(21), vec![Arc::new(solid)]))]);
    let member = square_with(2, vec![extrude()]);
    let each = crate::rendered::three_d_art(Some(&d), &member, Build::Vector).unwrap().count_with_masks() as u64;
    let draw = || drawn_group(&d, vec![member.clone(), with_effect(instance_of(30, "s"), scaled(90.0))], scaled(50.0));
    // Each try makes the member's art, and has room for all but one object of the art in the symbol.
    with_dropped_room(2 * each, || {
        for tried in [2, 2, 0] {
            assert_eq!(built(|| with_three_d_room(2 * each - 1, draw)).0, tried);
        }
    });
}

/// A rendered member that is hidden, or is in a hidden group, shows no faces, so neither it nor the group
/// around it has a warning for them.
#[test]
fn hidden_rendered_members_give_no_warning() {
    let params =
        serde_json::json!({"depth": 60, "rotationX": 45, "rotationY": -35.264, "rotationZ": 30, "render": {"mode": "rendered", "quality": "low"}});
    for (what, outer_shown, shown, member_shown, warning) in [
        ("shown", true, true, true, Some(crate::rendered::PATHS_ONLY)),
        ("a hidden group with the effect", false, true, true, None),
        ("a hidden group", true, false, true, None),
        ("a hidden member", true, true, false, None),
    ] {
        let mut member = square_with(3, vec![effect(crate::solids::EXTRUDE, params.clone())]);
        member.visible = member_shown;
        let mut nested = Node::group(NodeId(5), vec![Arc::new(member)]);
        nested.visible = shown;
        let mut d = doc();
        let layer = d.layers[0].id;
        let mut outer = with_effect(Node::group(NodeId(10), vec![Arc::new(nested)]), offset_10());
        outer.visible = outer_shown;
        d.insert(Some(layer), 0, outer).unwrap();
        assert_eq!(crate::members_rendered_warning(&d, d.node(NodeId(10)).unwrap()).as_deref(), warning, "{what}");
        assert_eq!(crate::rendered_warning(&d, d.node(NodeId(3)).unwrap()).as_deref(), warning, "{what}: the member");
    }
}

/// A rendered member at 0% opacity, or in a group at 0%, draws nothing, so the group around it has no warning for
/// its faces.
#[test]
fn rendered_members_at_0_opacity_give_their_group_no_warning() {
    let params =
        serde_json::json!({"depth": 60, "rotationX": 45, "rotationY": -35.264, "rotationZ": 30, "render": {"mode": "rendered", "quality": "low"}});
    for (what, nested_opacity, member_opacity, warning) in
        [("shown", 1.0, 1.0, Some(crate::rendered::PATHS_ONLY)), ("a group at 0%", 0.0, 1.0, None), ("a member at 0%", 1.0, 0.0, None)]
    {
        let member = Node { opacity: member_opacity, ..square_with(3, vec![effect(crate::solids::EXTRUDE, params.clone())]) };
        let nested = Node { opacity: nested_opacity, ..Node::group(NodeId(5), vec![Arc::new(member)]) };
        let mut d = doc();
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, with_effect(Node::group(NodeId(10), vec![Arc::new(nested)]), offset_10())).unwrap();
        assert_eq!(crate::members_rendered_warning(&d, d.node(NodeId(10)).unwrap()).as_deref(), warning, "{what}");
    }
}

/// An object that is edited itself draws no faces at 0% opacity, or in a group or layer at 0%, so it has no warning
/// for the group around it: a rendered object, a group of one, an instance of a symbol with one and an object with one
/// in its linked opacity mask.
#[test]
fn an_object_at_0_opacity_has_no_warning_for_the_faces_that_a_group_around_it_makes() {
    let params =
        serde_json::json!({"depth": 60, "rotationX": 45, "rotationY": -35.264, "rotationZ": 30, "render": {"mode": "rendered", "quality": "low"}});
    let rendered = |id: u64| square_with(id, vec![effect(crate::solids::EXTRUDE, params.clone())]);
    let objects = [
        ("a rendered object", rendered(3)),
        ("a group", Node::group(NodeId(3), vec![Arc::new(rendered(4))])),
        ("an instance", instance_of(3, "solid")),
        ("a mask", masked_by(square_with(3, vec![]), rendered(4), true)),
    ];
    for (what, object) in objects {
        for (at_0, [own, nested, outer, layer], warning) in [
            ("nothing", [1.0; 4], Some(crate::rendered::PATHS_ONLY)),
            ("the object", [0.0, 1.0, 1.0, 1.0], None),
            ("the group that holds it", [1.0, 0.0, 1.0, 1.0], None),
            ("the group with the effect", [1.0, 1.0, 0.0, 1.0], None),
            ("the layer", [1.0, 1.0, 1.0, 0.0], None),
        ] {
            let object = Node { opacity: own, ..object.clone() };
            let inner = Node { opacity: nested, ..Node::group(NodeId(5), vec![Arc::new(object)]) };
            let group = Node { opacity: outer, ..with_effect(Node::group(NodeId(10), vec![Arc::new(inner)]), offset_10()) };
            let mut d = doc_with_symbols(vec![("solid", rendered(1))]);
            let id = d.layers[0].id;
            d.insert(Some(id), 0, group).unwrap();
            Arc::make_mut(&mut d.layers[0]).opacity = layer;
            let n = d.node(NodeId(3)).unwrap();
            let told = crate::rendered_warning(&d, n).or_else(|| crate::members_rendered_warning(&d, n));
            assert_eq!(told.as_deref(), warning, "{what}, at 0%: {at_0}");
        }
    }
}

/// The rendered 3D effect of an object in a member's linked opacity mask shows its faces under every geometry
/// effect of the group, a Transform included, so the group has the warning for them. A mask that is not
/// linked keeps its image, and a disabled one, or that of a hidden member, shows nothing.
#[test]
fn a_rendered_object_in_a_members_linked_mask_gives_its_group_the_warning() {
    let params =
        serde_json::json!({"depth": 60, "rotationX": 45, "rotationY": -35.264, "rotationZ": 30, "render": {"mode": "rendered", "quality": "low"}});
    for (what, linked, disabled, shown, effects, warning) in [
        ("a Transform", true, false, true, vec![scaled(50.0)], Some(crate::rendered::PATHS_ONLY)),
        ("an Offset Path", true, false, true, vec![offset_10()], Some(crate::rendered::PATHS_ONLY)),
        ("no effect", true, false, true, vec![], None),
        ("a mask that is not linked", false, false, true, vec![offset_10()], None),
        ("a disabled mask", true, true, true, vec![offset_10()], None),
        ("a hidden member", true, false, false, vec![offset_10()], None),
    ] {
        let rendered = square_with(4, vec![effect(crate::solids::EXTRUDE, params.clone())]);
        let mut member = masked_by(square_with(3, vec![]), rendered, linked);
        member.extras_mut().mask.as_mut().unwrap().disabled = disabled;
        member.visible = shown;
        let mut group = Node::group(NodeId(10), vec![Arc::new(member)]);
        group.appearance.effects = effects;
        let mut d = doc();
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, group).unwrap();
        assert_eq!(crate::members_rendered_warning(&d, d.node(NodeId(10)).unwrap()).as_deref(), warning, "{what}");
    }
}

/// An object that is edited itself, a group or a path, has the warning for its own linked opacity mask when a
/// group around it has a geometry effect. Its own effects leave that mask as it is.
#[test]
fn a_rendered_object_in_an_objects_own_mask_gives_it_the_warning_of_the_group_around() {
    let params =
        serde_json::json!({"depth": 60, "rotationX": 45, "rotationY": -35.264, "rotationZ": 30, "render": {"mode": "rendered", "quality": "low"}});
    let rendered = square_with(4, vec![effect(crate::solids::EXTRUDE, params)]);
    let path = || square_with(3, vec![]);
    let group = || Node::group(NodeId(3), vec![Arc::new(square_with(5, vec![]))]);
    for (what, object, linked, around, warning) in [
        ("a group", group(), true, true, Some(crate::rendered::PATHS_ONLY)),
        ("a path", path(), true, true, Some(crate::rendered::PATHS_ONLY)),
        ("a group with an effect of its own only", with_effect(group(), offset_10()), true, false, None),
        ("a group with a mask that is not linked", group(), false, true, None),
        ("a hidden group", Node { visible: false, ..group() }, true, true, None),
    ] {
        let mut outer = Node::group(NodeId(10), vec![Arc::new(masked_by(object, rendered.clone(), linked))]);
        outer.appearance.effects.extend(around.then(|| scaled(50.0)));
        let mut d = doc();
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, outer).unwrap();
        assert_eq!(crate::members_rendered_warning(&d, d.node(NodeId(3)).unwrap()).as_deref(), warning, "{what}");
    }
}

/// A member with Crop Marks keeps its 3D effect past the group's effect, so it is baked as the image that the
/// canvas draws, also in a group taken out of one whose effect reshapes paths alone. A member without them is
/// baked as shaded faces there.
#[test]
fn a_rendered_member_with_crop_marks_keeps_its_image() {
    let params =
        serde_json::json!({"depth": 60, "rotationX": 45, "rotationY": -35.264, "rotationZ": 30, "render": {"mode": "rendered", "quality": "low"}});
    for marked in [false, true] {
        let mut member = square_with(3, vec![effect(crate::solids::EXTRUDE, params.clone())]);
        member.appearance.effects.extend(marked.then(|| effect(crate::CROP_MARKS, serde_json::json!({}))));
        let kept = usize::from(marked);
        assert_eq!(three_d_left(&drawn_group(&doc(), vec![member.clone()], offset_10())), kept, "crop marks: {marked}");

        let mut d = doc();
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, Node::group(NodeId(10), vec![Arc::new(member)])).unwrap();
        let baked = crate::bake_isolated_document(&d, &[true]).unwrap();
        let mut images = 0;
        baked.layers[0].walk(&mut |c| images += usize::from(matches!(c.kind, NodeKind::Image(_))));
        assert_eq!(images, kept, "crop marks: {marked}");
    }
}

/// The warning for an object in a linked opacity mask follows what is drawn: the mask of a symbol instance
/// that draws the art of a 3D effect of its own shows the faces, a disabled mask inside a mask shows
/// nothing, and the group's effects do not reach the mask of its clipping path or of a member whose 3D
/// effect makes no art. The hidden root of an enabled mask shows its faces, and the root or a member of a mask at
/// 0% opacity shows nothing. A rendered 3D effect in a mask that makes no art shows none, and the mask of its
/// object stays as it is.
#[test]
fn the_warning_for_masks_follows_what_the_group_draws() {
    let params =
        serde_json::json!({"depth": 60, "rotationX": 45, "rotationY": -35.264, "rotationZ": 30, "render": {"mode": "rendered", "quality": "low"}});
    let rendered = || square_with(4, vec![effect(crate::solids::EXTRUDE, params.clone())]);
    let instance = |effects: Vec<Effect>| {
        let mut n = masked_by(instance_of(3, "s"), rendered(), true);
        n.appearance.effects = effects;
        Node::group(NodeId(10), vec![Arc::new(n)])
    };
    let mut inner = masked_by(square_with(5, vec![]), rendered(), true);
    inner.extras_mut().mask.as_mut().unwrap().disabled = true;
    let nested = Node::group(NodeId(10), vec![Arc::new(masked_by(square_with(3, vec![]), inner, true))]);
    let clip = Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 0.0, 400.0, 400.0)), Appearance::default());
    let mut clipped = Node::group(NodeId(10), vec![Arc::new(masked_by(clip, rendered(), true)), Arc::new(square_with(6, vec![]))]);
    clipped.set_clips(true);
    let refused = with_effect(Node::group(NodeId(3), vec![Arc::new(image_node(7))]), extrude());
    let refused = Node::group(NodeId(10), vec![Arc::new(masked_by(refused, rendered(), true))]);
    let masked = |mask: Node| Node::group(NodeId(10), vec![Arc::new(masked_by(square_with(3, vec![]), mask, true))]);
    let no_art = with_effect(Node::group(NodeId(5), vec![Arc::new(image_node(7))]), effect(crate::solids::EXTRUDE, params.clone()));
    let member_of_mask = |opacity: f32| masked(Node::group(NodeId(5), vec![Arc::new(Node { opacity, ..rendered() })]));
    for (what, group, warning) in [
        ("a member of a mask", member_of_mask(1.0), Some(crate::rendered::PATHS_ONLY)),
        ("a member of a mask at 0%", member_of_mask(0.0), None),
        ("the root of a mask at 0%", masked(Node { opacity: 0.0, ..rendered() }), None),
        ("the hidden root of a mask", masked(Node { visible: false, ..rendered() }), Some(crate::rendered::PATHS_ONLY)),
        ("a rendered group of an image in a mask", masked(no_art.clone()), None),
        ("a mask on a rendered group of an image in a mask", masked(masked_by(no_art, rendered(), true)), None),
        ("a mask in a mask", masked(masked_by(square_with(5, vec![]), rendered(), true)), Some(crate::rendered::PATHS_ONLY)),
        ("a group of an image with a 3D effect", refused, None),
        ("an instance with a 3D effect", instance(vec![extrude()]), Some(crate::rendered::PATHS_ONLY)),
        ("an instance without one", instance(vec![]), None),
        ("a disabled mask in a mask", nested, None),
        ("the clipping path", clipped, None),
    ] {
        let mut d = doc_with_symbols(vec![("s", Node::group(NodeId(21), vec![Arc::new(square_with(1, vec![]))]))]);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, with_effect(group, offset_10())).unwrap();
        assert_eq!(crate::members_rendered_warning(&d, d.node(NodeId(10)).unwrap()).as_deref(), warning, "{what}");
    }
}

/// The warning of a group counts the rendered 3D object in the symbol of an instance, also in a symbol nested in
/// that one, and in a linked opacity mask there, which a file without masks leaves out. An instance with a
/// geometry effect of its own keeps the image, and a Transform moves an instance as one object. Each symbol is
/// looked through once: here 40 symbols show the next one twice each.
#[test]
fn a_rendered_object_in_the_symbol_of_an_instance_gives_its_group_the_warning() {
    let params =
        serde_json::json!({"depth": 60, "rotationX": 45, "rotationY": -35.264, "rotationZ": 30, "render": {"mode": "rendered", "quality": "low"}});
    let rendered = |id: u64| square_with(id, vec![effect(crate::solids::EXTRUDE, params.clone())]);
    let holding = |members: Vec<Node>| Node::group(NodeId(21), members.into_iter().map(Arc::new).collect());
    let chain: Vec<String> = (0..=40).map(|i| format!("twice {i}")).collect();
    let mut symbols = vec![
        ("solid", rendered(1)),
        ("nested", holding(vec![instance_of(7, "solid")])),
        ("masked", masked_by(square_with(1, vec![]), rendered(4), true)),
        ("hidden", holding(vec![Node { visible: false, ..rendered(1) }])),
        (chain[40].as_str(), square_with(1, vec![])),
    ];
    symbols.extend(chain.iter().zip(&chain[1..]).map(|(name, next)| (name.as_str(), holding(vec![instance_of(7, next), instance_of(8, next)]))));
    let d = doc_with_symbols(symbols);
    for (symbol, own, with_masks, without) in [
        ("solid", vec![], true, true),
        ("nested", vec![], true, true),
        ("masked", vec![], true, false),
        ("hidden", vec![], false, false),
        ("solid", vec![offset_10()], false, false),
        ("twice 0", vec![], false, false),
    ] {
        for (around, reaches) in [(offset_10(), true), (scaled(50.0), false)] {
            let mut d = d.clone();
            let layer = d.layers[0].id;
            let mut instance = instance_of(6, symbol);
            instance.appearance.effects = own.clone();
            d.insert(Some(layer), 0, with_effect(Node::group(NodeId(10), vec![Arc::new(instance)]), around.clone())).unwrap();
            let group = d.node(NodeId(10)).unwrap();
            for (masks, shows) in [(true, with_masks), (false, without)] {
                let want = (shows && reaches).then_some(crate::rendered::PATHS_ONLY);
                let warning = crate::rendered::members_rendered_warning_in(&d, group, masks);
                assert_eq!(warning.as_deref(), want, "{symbol}, {} of its own, {} around, masks: {masks}", own.len(), around.id);
            }
        }
    }
}

/// A change of the opacity of one object in the art of an instance hides and shows that object alone. A rendered object
/// beside it gives the group the warning when it is opaque in the art that the instance draws, and each instance counts
/// for itself, in any order.
#[test]
fn a_rendered_object_gives_the_warning_with_the_opacity_that_an_instance_gives_it() {
    let params =
        serde_json::json!({"depth": 60, "rotationX": 45, "rotationY": -35.264, "rotationZ": 30, "render": {"mode": "rendered", "quality": "low"}});
    let rendered = |opacity: f32| Node { opacity, ..square_with(1, vec![effect(crate::solids::EXTRUDE, params.clone())]) };
    for (what, stored, changes, warns) in [
        ("a change of the other object", 0.0, vec![vec![(1, 0.5)]], false),
        ("a change that shows the object", 0.0, vec![vec![(0, 0.5)]], true),
        ("changes that show the object and hide the other", 0.0, vec![vec![(0, 0.5), (1, 0.0)]], true),
        ("a second change that hides the object again", 0.0, vec![vec![(0, 0.5), (0, 0.0)]], false),
        ("a change that hides the object", 1.0, vec![vec![(0, 0.0)]], false),
        ("a change of an object that is opaque", 1.0, vec![vec![(0, 0.5)]], true),
        ("an instance that shows it below one that does not", 0.0, vec![vec![(0, 1.0)], vec![(1, 0.0)]], true),
        ("an instance that shows it above one that does not", 0.0, vec![vec![(1, 0.0)], vec![(0, 1.0)]], true),
    ] {
        let art = vec![Arc::new(rendered(stored)), Arc::new(square_with(2, vec![]))];
        let instances = changes.into_iter().zip(5..).map(|(changes, id)| {
            let mut n = instance_of(id, "two");
            let change = |(at, to)| vectorcraft_doc::SymbolOverride { path: vec![at], opacity: Some(to), ..Default::default() };
            n.extras_mut().symbol_overrides.extend(changes.into_iter().map(change));
            Arc::new(n)
        });
        let instances: Vec<_> = instances.collect();
        // The instances in the group, and in the art of a symbol that the group places.
        let holder = Node::group(NodeId(22), instances.clone());
        let d = doc_with_symbols(vec![("two", Node::group(NodeId(21), art)), ("holder", holder)]);
        for (place, members) in [("in the group", instances), ("in a symbol", vec![Arc::new(instance_of(9, "holder"))])] {
            let mut d = d.clone();
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, with_effect(Node::group(NodeId(10), members), offset_10())).unwrap();
            let warning = crate::members_rendered_warning(&d, d.node(NodeId(10)).unwrap());
            assert_eq!(warning.as_deref(), warns.then_some(crate::rendered::PATHS_ONLY), "{what}, {place}");
        }
    }
}

/// An instance can take the paint of a rendered object in its art, which then has no faces, or give it one. Each instance
/// in the art of another symbol counts for itself, in any order, also when all of them change the opacity of the object
/// alike, and when none changes an opacity.
#[test]
fn a_rendered_object_gives_the_warning_with_the_paint_that_an_instance_gives_it() {
    let params =
        serde_json::json!({"depth": 60, "rotationX": 45, "rotationY": -35.264, "rotationZ": 30, "render": {"mode": "rendered", "quality": "low"}});
    let black = || Paint::solid(Color::BLACK);
    for (what, stored, fills, warns) in [
        ("the paint of the symbol", black(), vec![None], true),
        ("another color", black(), vec![Some(Paint::solid(Color::WHITE))], true),
        ("no paint", black(), vec![Some(Paint::None)], false),
        ("a paint for an object without one", Paint::None, vec![Some(black())], true),
        ("an object without a paint", Paint::None, vec![None], false),
        ("one without a paint below one with it", black(), vec![Some(Paint::None), None], true),
        ("one without a paint above one with it", black(), vec![None, Some(Paint::None)], true),
    ] {
        for (id, opacity) in [crate::solids::EXTRUDE, crate::REVOLVE].into_iter().flat_map(|id| [(id, Some(0.5)), (id, None)]) {
            let mut solid = square_with(1, vec![]);
            solid.appearance = vectorcraft_doc::Appearance::basic(stored.clone(), Paint::None, 0.0).into();
            solid.appearance.effects = vec![effect(id, params.clone())];
            let instances = fills.iter().cloned().zip(5..).map(|(fill, id)| {
                let mut n = instance_of(id, "solid");
                n.extras_mut().symbol_overrides.push(vectorcraft_doc::SymbolOverride { opacity, fill, ..Default::default() });
                Arc::new(n)
            });
            let holder = Node::group(NodeId(21), instances.collect());
            let mut d = doc_with_symbols(vec![("solid", solid), ("holder", holder)]);
            let group = Node::group(NodeId(10), vec![Arc::new(instance_of(9, "holder"))]);
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, with_effect(group, offset_10())).unwrap();
            let warning = crate::members_rendered_warning(&d, d.node(NodeId(10)).unwrap());
            assert_eq!(warning.as_deref(), warns.then_some(crate::rendered::PATHS_ONLY), "{what}, {id}, opacity {opacity:?}");
        }
    }
}

/// Each face of a revolved object holds a copy of its paint, and an object whose copies take more than their limit has no
/// faces. An instance can give the object in its art such a paint or take it away. Each instance in the art of another
/// symbol counts for itself, in any order, also when all of them give the object a paint that draws.
#[test]
fn a_rendered_object_gives_the_warning_with_the_size_of_the_paint_that_an_instance_gives_it() {
    use vectorcraft_doc::SymbolOverride;

    let black = || Paint::solid(Color::BLACK);
    // More than 64 copies of this name pass the limit.
    let large = || Paint::Solid { color: Color::BLACK, swatch: Some("s".repeat(crate::revolve::MAX_PAINT_COPIES / 64)), tint: 1.0 };
    let given = |fill: Paint| SymbolOverride { fill: Some(fill), ..Default::default() };
    let tinted = || SymbolOverride { tint: Some(1.0), ..given(black()) };
    for (what, stored, changes, warns) in [
        ("the large paint", black(), vec![given(large())], false),
        ("the large paint below a small one", black(), vec![given(large()), given(black())], true),
        ("the large paint above a small one", black(), vec![given(black()), given(large())], true),
        ("the large paint of the symbol", large(), vec![SymbolOverride::default()], false),
        ("the large paint of the symbol below a tint that replaces it", large(), vec![SymbolOverride::default(), tinted()], true),
        ("the large paint of the symbol above a tint that replaces it", large(), vec![tinted(), SymbolOverride::default()], true),
    ] {
        let mut solid = square_with(1, vec![]);
        solid.appearance = Appearance::basic(stored, Paint::None, 0.0).into();
        solid.appearance.effects = vec![effect(crate::REVOLVE, serde_json::json!({"render": {"mode": "rendered", "quality": "low"}}))];
        let instances = changes.into_iter().zip(5..).map(|(change, id)| {
            let mut n = instance_of(id, "solid");
            n.extras_mut().symbol_overrides.push(change);
            Arc::new(n)
        });
        let holder = Node::group(NodeId(21), instances.collect());
        let mut d = doc_with_symbols(vec![("solid", solid), ("holder", holder)]);
        let group = Node::group(NodeId(10), vec![Arc::new(instance_of(9, "holder"))]);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, with_effect(group, offset_10())).unwrap();
        let warning = crate::members_rendered_warning(&d, d.node(NodeId(10)).unwrap());
        assert_eq!(warning.as_deref(), warns.then_some(crate::rendered::PATHS_ONLY), "{what}");
    }
}

/// A group with a fill takes the geometry of its members and does not show their faces, also when the fill is a gradient
/// that is clear from end to end. An instance can give the group in its art such a fill or none at all. Each instance in
/// the art of another symbol counts for itself, in any order.
#[test]
fn a_rendered_member_gives_the_warning_with_the_paint_that_an_instance_gives_its_group() {
    let params =
        serde_json::json!({"depth": 60, "rotationX": 45, "rotationY": -35.264, "rotationZ": 30, "render": {"mode": "rendered", "quality": "low"}});
    let clear = || {
        let stop = |offset: f32| GradientStop { opacity: 0.0, ..GradientStop::new(offset, Color::BLACK) };
        let gradient = Gradient::new(GradientKind::Linear, vec![stop(0.0), stop(1.0)]);
        Some(Paint::Gradient(Box::new(GradientPaint::new(gradient))))
    };
    for (what, fills, warns) in [
        ("no change", vec![None], true),
        ("no paint", vec![Some(Paint::None)], true),
        ("a clear gradient", vec![clear()], false),
        ("a clear gradient below no paint", vec![clear(), Some(Paint::None)], true),
        ("a clear gradient above no paint", vec![Some(Paint::None), clear()], true),
    ] {
        let solid = square_with(1, vec![effect(crate::solids::EXTRUDE, params.clone())]);
        let art = Node::group(NodeId(2), vec![Arc::new(solid)]);
        let instances = fills.into_iter().zip(5..).map(|(fill, id)| {
            let mut n = instance_of(id, "grouped");
            n.extras_mut().symbol_overrides.push(vectorcraft_doc::SymbolOverride { opacity: Some(0.5), fill, ..Default::default() });
            Arc::new(n)
        });
        let holder = Node::group(NodeId(21), instances.collect());
        let mut d = doc_with_symbols(vec![("grouped", art), ("holder", holder)]);
        let group = Node::group(NodeId(10), vec![Arc::new(instance_of(9, "holder"))]);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, with_effect(group, offset_10())).unwrap();
        let warning = crate::members_rendered_warning(&d, d.node(NodeId(10)).unwrap());
        assert_eq!(warning.as_deref(), warns.then_some(crate::rendered::PATHS_ONLY), "{what}");
    }
}

/// A rendered object at 0% opacity in a symbol, and the art of a symbol at 0%, give a group the warning when an
/// instance of that symbol in it changes an opacity, which can show them. An instance without changes gives none,
/// also inside an instance of another symbol that has a change. Here the group places them in a second symbol.
#[test]
fn a_rendered_object_at_0_opacity_in_a_symbol_gives_the_warning_where_an_instance_changes_an_opacity() {
    let params =
        serde_json::json!({"depth": 60, "rotationX": 45, "rotationY": -35.264, "rotationZ": 30, "render": {"mode": "rendered", "quality": "low"}});
    let rendered = || square_with(1, vec![effect(crate::solids::EXTRUDE, params.clone())]);
    let holding = |members: Vec<Node>| Node::group(NodeId(21), members.into_iter().map(Arc::new).collect());
    for (symbol, path) in [("member", vec![0]), ("root", vec![])] {
        let instance = |id: u64, symbol: &str, changed: bool| {
            let mut n = instance_of(id, symbol);
            let change = || vectorcraft_doc::SymbolOverride { path: path.clone(), opacity: Some(1.0), ..Default::default() };
            n.extras_mut().symbol_overrides.extend(changed.then(change));
            n
        };
        for (what, holder_changed, changed, warning) in [
            ("an instance without changes", false, vec![false], None),
            ("an instance with a change", false, vec![true], Some(crate::rendered::PATHS_ONLY)),
            ("the one with a change below the other", false, vec![true, false], Some(crate::rendered::PATHS_ONLY)),
            ("the one with a change above the other", false, vec![false, true], Some(crate::rendered::PATHS_ONLY)),
            ("an instance without changes in one with a change", true, vec![false], None),
        ] {
            let instances = changed.into_iter().zip(6..).map(|(changed, id)| instance(id, symbol, changed)).collect();
            let mut d = doc_with_symbols(vec![
                ("member", holding(vec![Node { opacity: 0.0, ..rendered() }])),
                ("root", Node { opacity: 0.0, ..holding(vec![rendered()]) }),
                ("holder", holding(instances)),
            ]);
            let layer = d.layers[0].id;
            let group = Node::group(NodeId(10), vec![Arc::new(instance(9, "holder", holder_changed))]);
            d.insert(Some(layer), 0, with_effect(group, offset_10())).unwrap();
            assert_eq!(crate::members_rendered_warning(&d, d.node(NodeId(10)).unwrap()).as_deref(), warning, "{symbol}, {what}");
        }
    }
}

/// A rendered 3D effect on a hidden fill draws nothing, so neither the member nor the group around it has a
/// warning for it.
#[test]
fn a_rendered_effect_on_a_hidden_fill_gives_no_warning() {
    let params =
        serde_json::json!({"depth": 60, "rotationX": 45, "rotationY": -35.264, "rotationZ": 30, "render": {"mode": "rendered", "quality": "low"}});
    let doc_with = |shown: bool| {
        let mut member = square_with(3, vec![]);
        let vectorcraft_doc::AppearanceItem::Fill(fill) = &mut member.appearance.items[0] else { panic!("the fill") };
        fill.effects.push(effect(crate::solids::EXTRUDE, params.clone()));
        fill.visible = shown;
        let mut d = doc();
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, with_effect(Node::group(NodeId(10), vec![Arc::new(member)]), offset_10())).unwrap();
        d
    };
    let of_group = |d: &Document| crate::members_rendered_warning(d, d.node(NodeId(10)).unwrap());
    assert_eq!(of_group(&doc_with(true)).as_deref(), Some(crate::rendered::PATHS_ONLY));
    let hidden = doc_with(false);
    assert_eq!(of_group(&hidden), None);
    assert_eq!(crate::rendered_warning(&hidden, hidden.node(NodeId(3)).unwrap()), None);
}

/// The 3D art of the members keeps to one total of objects. When a member has no room, no more 3D art is built
/// and the group draws as it does with its members' 3D effects after its own.
#[test]
fn members_whose_3d_art_has_no_room_keep_their_effects_after_the_groups() {
    let d = doc();
    let member = |id: u64| square_with(id, vec![extrude()]);
    let each = crate::rendered::three_d_art(Some(&d), &member(1), Build::Vector).unwrap().count_with_masks() as u64;
    let members = || vec![member(1), member(2), member(3)];
    let draw = || drawn_group(&d, members(), scaled(50.0));
    let (count, art) = built(|| with_three_d_room(3 * each, draw));
    assert_eq!((count, three_d_left(&art)), (3, 0), "room for all three");
    let (count, art) = built(|| with_three_d_room(2 * each - 1, draw));
    assert_eq!((count, three_d_left(&art)), (2, 3), "the second has no room, and the third is not built");
    assert_eq!(format!("{art:?}"), format!("{:?}", keeping_three_d_members(draw)));
    // The groups inside do not try again.
    let nested = || {
        let mut n = member(1);
        for id in 20..26 {
            n = with_effect(Node::group(NodeId(id), vec![Arc::new(n)]), scaled(90.0));
        }
        drawn_group(&d, vec![n], scaled(50.0))
    };
    let (count, art) = built(|| with_three_d_room(each - 1, nested));
    assert_eq!((count, three_d_left(&art)), (1, 1));
}

/// The groups with effects in the art of symbol instances share that total, so placing a symbol again does
/// not add room.
#[test]
fn the_3d_art_in_the_symbols_a_group_places_keeps_to_one_total() {
    let solid = with_effect(Node::group(NodeId(20), vec![Arc::new(square_with(1, vec![extrude()]))]), scaled(50.0));
    let d = doc_with_symbols(vec![("s", Node::group(NodeId(21), vec![Arc::new(solid)]))]);
    let each = crate::rendered::three_d_art(Some(&d), &square_with(1, vec![extrude()]), Build::Vector).unwrap().count_with_masks() as u64;
    let instances = || (30..34).map(|id| with_effect(instance_of(id, "s"), scaled(90.0))).collect::<Vec<_>>();
    let draw = || drawn_group(&d, instances(), scaled(50.0));
    let (count, art) = built(|| with_three_d_room(4 * each, draw));
    assert_eq!((count, three_d_left(&art)), (4, 0));
    let (count, art) = built(|| with_three_d_room(2 * each, draw));
    assert_eq!((count, three_d_left(&art)), (3, 2), "the third has no room, and the fourth is not built");
}

/// A Warp of the group cannot reshape an image in a member's linked mask, so the group draws as it does with
/// its members' 3D effects after its own.
#[test]
fn an_effect_that_cannot_be_applied_in_full_leaves_the_3d_effects_after_the_groups() {
    let d = doc();
    let member = || masked_by(square_with(1, vec![extrude()]), image_node(4), true);
    let draw = || drawn_group(&d, vec![member(), square_with(2, vec![extrude()])], effect("warp.arc", serde_json::json!({"bend": 40})));
    let (count, art) = built(draw);
    assert_eq!((count, three_d_left(&art)), (2, 2));
    assert_eq!(format!("{art:?}"), format!("{:?}", keeping_three_d_members(draw)));
}

/// Copies that a writer has no room for are no failure of the group's effect: the members' 3D art is drawn
/// once, before it, and the group has no copies.
#[test]
fn copies_without_room_leave_the_3d_art_of_members_before_the_groups_effects() {
    let d = doc();
    let copied = effect("distort.transform", serde_json::json!({"moveH": 200, "copies": 2}));
    let draw = || built(|| drawn_group(&d, vec![square_with(1, vec![extrude()])], copied.clone()));
    let source = own_box(&d, &square_with(1, vec![extrude()]));
    let (count, art) = vectorcraft_doc::live::without_copies(draw);
    assert_eq!((count, three_d_left(&art)), (1, 0), "the attempt that draws the members first is kept");
    let drawn = drawn_bounds(&art).unwrap();
    assert!((drawn.width() - source.width()).abs() < 1e-6, "{drawn:?} from {source:?}");
    let (count, whole) = draw();
    assert_eq!((count, three_d_left(&whole)), (1, 0));
    assert!((drawn_bounds(&whole).unwrap().width() - source.width() - 400.0).abs() < 1e-6, "two copies, 200 pt apart");
}

/// Export applies the effects as the canvas does, with an id of its own for each piece of the 3D art of each
/// Transform copy, and type that the group's Transform only moves stays type.
#[test]
fn export_reshapes_the_3d_art_of_members() {
    // The layer of a new document has the id 1.
    let member = square_with(2, vec![extrude()]);
    let source = own_box(&doc(), &member);
    let export = |g: Node| {
        let mut d = doc();
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, g).unwrap();
        d.fix_next_id();
        crate::bake_document(&d).unwrap()
    };
    let ids_differ = |d: &Document| {
        let mut ids = std::collections::HashSet::new();
        d.walk(|n| assert!(ids.insert(n.id), "duplicate id {}", n.id));
        ids.len()
    };
    let copied = effect("distort.transform", serde_json::json!({"scaleH": 50, "scaleV": 50, "copies": 1}));
    let baked = export(with_effect(Node::group(NodeId(10), vec![Arc::new(member.clone())]), copied));
    assert!(ids_differ(&baked) > 2);
    assert_eq!(three_d_left(&baked.layers[0]), 0);
    let g = baked.node(NodeId(10)).unwrap().geometric_bounds().unwrap();
    assert!((g.width() - source.width()).abs() < 1e-6, "the copy lies inside the original: {g:?} from {source:?}");

    if skip_without_craft_fonts() {
        return;
    }
    let style = CharStyle { size: 24.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let text = Node::new(NodeId(3), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 60.0), "Type", style))));
    let moved = effect("distort.transform", serde_json::json!({"moveH": 200}));
    let baked = export(with_effect(Node::group(NodeId(10), vec![Arc::new(text), Arc::new(member)]), moved));
    let mut text = 0;
    baked.walk(|n| text += usize::from(matches!(n.kind, NodeKind::Text(_))));
    assert_eq!((text, three_d_left(&baked.layers[0])), (1, 0));
    let pieces = baked.node(NodeId(10)).unwrap().children().unwrap().clone();
    let solids = pieces.iter().filter(|c| !matches!(c.kind, NodeKind::Text(_)));
    let solid = solids.filter_map(|c| c.geometric_bounds()).reduce(|a, b| a.union(b)).unwrap();
    assert!((solid.x0 - source.x0 - 200.0).abs() < 1e-6, "{solid:?} from {source:?}");
}

/// Export builds the 3D art of a group's members once, also when the group holds type and none of it can
/// stay type: type with a 3D effect, type in a group with one, and underlined type or a blend of paths
/// beside a solid.
#[test]
fn export_builds_3d_art_once_when_no_type_stays_type() {
    if skip_without_craft_fonts() {
        return;
    }
    let type_with = |id: u64, underline: bool, effects: Vec<Effect>| {
        let style = CharStyle { size: 24.0, fill: Paint::solid(Color::BLACK), underline, ..Default::default() };
        let mut n = Node::new(NodeId(id), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 60.0), "Type", style))));
        n.appearance.effects = effects;
        n
    };
    let solid = || square_with(2, vec![extrude()]);
    let solid_group = with_effect(Node::group(NodeId(4), vec![Arc::new(type_with(3, false, vec![]))]), extrude());
    let keys = [(5, 40.0), (6, 60.0)].map(|(id, y)| {
        let mut key = square_with(id, vec![]);
        key.transform(craft_geom::Affine::translate((0.0, y)), false);
        Arc::new(key)
    });
    let blend = Node::new(NodeId(7), NodeKind::Blend { children: keys.to_vec(), spec: Default::default() });
    for (what, members, kept) in [
        ("type with a 3D effect", vec![type_with(3, false, vec![extrude()])], 0),
        ("type in a group with a 3D effect", vec![solid_group], 0),
        ("underlined type", vec![type_with(3, true, vec![]), solid()], 0),
        ("a live object without type", vec![blend, solid()], 0),
        ("type that stays type", vec![type_with(3, false, vec![]), solid()], 1),
    ] {
        let mut d = doc();
        let layer = d.layers[0].id;
        let group = Node::group(NodeId(10), members.into_iter().map(Arc::new).collect());
        d.insert(Some(layer), 0, with_effect(group, effect("distort.transform", serde_json::json!({"moveH": 200})))).unwrap();
        d.fix_next_id();
        let (count, baked) = built(|| crate::bake_document(&d).unwrap());
        let mut text = 0;
        baked.walk(|n| text += usize::from(matches!(n.kind, NodeKind::Text(_))));
        assert_eq!((count, text, three_d_left(&baked.layers[0])), (1, kept, 0), "{what}");
    }
}
