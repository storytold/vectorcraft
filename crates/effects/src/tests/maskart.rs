//! The object budget of the art that opacity masks show ([`draw_mask_art`]).

use std::sync::Arc;

use craft_geom::{Affine, Rect, shapes};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec, Document, Effect, Knockout, Node, NodeId, NodeKind, OpacityMask, RepeatSpec, Symbol};

use super::fx;
use crate::draw_mask_art;

/// A filled and stroked rectangle with a Transform effect that makes three copies.
fn copied(id: u64) -> Node {
    let black = Paint::solid(Color::BLACK);
    let mut n = Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(black.clone(), black, 1.0));
    for item in &mut n.appearance.items {
        item.effects_mut().push(fx("distort.transform", json!({"moveH": 20, "copies": 3})));
    }
    n
}

/// A rectangle whose opacity mask shows `art`.
fn masked(id: u64, art: Node) -> Node {
    let shape = shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 10.0));
    let mut n = Node::path(NodeId(id), shape, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    n.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
    n
}

/// [`draw_mask_art`] for `n` outside knockout groups, with every mask shown.
fn draw_masks(d: &Document, n: &mut Node, left: &mut u64) -> bool {
    draw_mask_art(d, n, left, false, &|_| true)
}

fn mask_count(n: &Node) -> u64 {
    n.extras().mask.as_ref().unwrap().art.count_with_masks() as u64
}

/// A repeat of an instance in a mask keeps the pieces of its art apart under a Pathfinder effect of
/// its own, which does nothing on a repeat.
#[test]
fn a_repeat_in_a_mask_is_not_combined_by_its_pathfinder_effect() {
    let mut d = Document::new(100.0, 100.0);
    let square = |id, x: f64| {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), look))
    };
    let art = Arc::new(Node::group(NodeId(2), vec![square(3, 0.0), square(4, 5.0)]));
    d.symbols.push(Symbol { name: "Pair".into(), art, dynamic: false });
    let shown = |combine: bool| {
        let instance = Node::new(NodeId(5), NodeKind::SymbolInstance { symbol: "Pair".into(), xf: Affine::IDENTITY });
        let mut repeat = Node::new(NodeId(6), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(instance)], 2.0, 2.0)));
        if combine {
            repeat.appearance.effects.push(fx("pathfinder.add", json!({})));
        }
        let mut n = masked(1, repeat);
        assert!(draw_masks(&d, &mut n, &mut 1000));
        let (mut paths, mut combining) = (0, 0);
        n.extras().mask.as_ref().unwrap().art.walk(&mut |n| {
            assert!(!matches!(n.kind, NodeKind::Repeat(_)), "the repeat becomes its copies");
            paths += usize::from(matches!(n.kind, NodeKind::Path { .. }));
            combining += usize::from(crate::has_pathfinder(n));
        });
        (paths, combining)
    };
    let plain = shown(false);
    assert!(plain.0 > 1 && plain.1 == 0, "{plain:?}");
    assert_eq!(shown(true), plain);
}

/// The objects that geometry effects make in mask art come out of the budget, in the mask itself and
/// in the art of a symbol it shows. A mask that needs more than is left stays as it is, and so do
/// the masks after it.
#[test]
fn objects_that_geometry_effects_make_in_masks_come_from_the_budget() {
    let mut d = Document::new(100.0, 100.0);
    d.symbols.push(Symbol { name: "Copied".into(), art: Arc::new(copied(3)), dynamic: false });

    let source = masked(1, copied(2));
    let mut n = source.clone();
    let mut left = 1000;
    draw_masks(&d, &mut n, &mut left);
    let shows = mask_count(&n);
    assert_eq!(shows, 3, "a group of the fill and the stroke, each an object of its own");
    // Each becomes a compound path of the original and its three copies. The object of the mask was there before.
    let made = shows - 1 + 2 * 4;
    assert_eq!(left, 1000 - made, "the objects the effects make in the mask, and the members of each compound path");

    let mut shown = masked(1, Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Copied".into(), xf: Affine::IDENTITY }));
    let mut left = 1000;
    draw_masks(&d, &mut shown, &mut left);
    // The art of the symbol, a rectangle in a group for the instance, is charged before its effects.
    assert_eq!(left, 1000 - 2 - made, "the objects of the symbol's art and those its effects make");

    let mut pair = Node::group(NodeId(9), vec![Arc::new(source.clone()), Arc::new(masked(5, copied(6)))]);
    let mut left = 2 * made - 1;
    assert!(!draw_masks(&d, &mut pair, &mut left), "the second mask does not fit");
    let counts: Vec<_> = pair.children().unwrap().iter().map(|c| mask_count(c)).collect();
    assert_eq!(counts, [shows, mask_count(&source)], "only the first mask fits");
    assert_eq!(left, 0, "a refused mask ends the budget");

    // Masks of one and of two instances, with room for the art of one.
    let instance = |id| Arc::new(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "Copied".into(), xf: Affine::IDENTITY }));
    for (instances, room, fits) in
        [(vec![instance(4)], 2 + made, true), (vec![instance(4), instance(8)], 2 + made, false), (vec![instance(4), instance(8)], 3 + made, false)]
    {
        let count = instances.len();
        let source = masked(1, Node::group(NodeId(7), instances));
        let mut n = source.clone();
        let mut left = room;
        draw_masks(&d, &mut n, &mut left);
        assert_eq!(n != source, fits, "{count} instances with room for {room} objects: a mask that fits in part stays as it is");
        assert_eq!(left, 0, "{count} instances with room for {room} objects");
    }
}

/// The copies that geometry effects ask for in a mask are refused before they are made: those of a
/// path, of its fill alone, of a path whose copies are objects of their own, of a group and of a
/// symbol instance.
#[test]
fn copies_that_do_not_fit_the_budget_are_not_made() {
    let black = Paint::solid(Color::BLACK);
    let mut d = Document::new(100.0, 100.0);
    let square = |id: u64, stroke: Paint| {
        Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(black.clone(), stroke, 1.0))
    };
    d.symbols.push(Symbol { name: "Square".into(), art: Arc::new(square(3, Paint::None)), dynamic: false });
    let instance = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
    let group = Node::group(NodeId(5), vec![Arc::new(square(6, Paint::None)), Arc::new(square(7, Paint::None))]);
    let copies = || fx("distort.transform", json!({"moveH": 20, "copies": 1000}));
    let whole = |mut art: Node| {
        art.appearance.effects.push(copies());
        art
    };
    let mut fill = square(2, Paint::None);
    fill.appearance.items[0].effects_mut().push(copies());
    let cases = [
        ("path", whole(square(2, Paint::None))),
        ("fill of a path", fill),
        ("filled and stroked path", whole(square(2, black.clone()))),
        ("group", whole(group)),
        ("symbol instance", whole(instance)),
    ];
    for (name, art) in cases {
        let source = masked(1, art);
        let draw = |left: &mut u64| {
            let mut n = source.clone();
            crate::distort::COPIES_MADE.with(|made| made.set(0));
            draw_masks(&d, &mut n, left);
            (n, crate::distort::COPIES_MADE.with(std::cell::Cell::get))
        };
        let (n, made) = draw(&mut 100_000);
        assert!(made >= 1000 && n != source, "{name}: {made} copies fit");

        let mut left = 50;
        let (n, made) = draw(&mut left);
        assert!(made <= 50, "{name}: {made} copies made with room for 50 objects");
        assert_eq!(n, source, "{name}: the mask stays as it is");
        assert_eq!(left, 0, "{name}: a refused mask ends the budget");
    }
}

/// The symbol art limit applies to the copies in the mask of each object on its own, and the objects
/// that all the masks can take are shared: copies past them are refused before they are made.
#[test]
fn copies_in_masks_count_for_each_mask_and_for_all_of_them() {
    let d = Document::new(100.0, 100.0);
    let mut art =
        Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    // 300 squares, 300 times.
    for params in [json!({"moveH": 1, "copies": 299}), json!({"moveV": 1, "copies": 299})] {
        art.appearance.effects.push(fx("distort.transform", params));
    }
    let source = Node::group(NodeId(1), (10..13).map(|id| Arc::new(masked(id, art.clone()))).collect());
    let draw = |left: &mut u64| {
        let mut n = source.clone();
        crate::distort::COPIES_MADE.with(|made| made.set(0));
        let fits = draw_masks(&d, &mut n, left);
        let drawn: Vec<_> = n.children().unwrap().iter().map(|c| mask_count(c) > 1).collect();
        (fits, drawn, crate::distort::COPIES_MADE.with(std::cell::Cell::get))
    };

    let mut left = vectorcraft_doc::MAX_SYMBOL_NODES;
    let (fits, drawn, all) = draw(&mut left);
    assert!(fits, "each mask fits the symbol art limit");
    assert_eq!(drawn, [true; 3]);
    let used = vectorcraft_doc::MAX_SYMBOL_NODES - left;
    assert!(used > crate::SYMBOL_ART_MAX_NODES, "{used} objects in all the masks are past the limit for one");

    let mut left = used / 3 * 2 + 1000;
    let (fits, drawn, made) = draw(&mut left);
    assert!(!fits, "the third mask does not fit");
    assert_eq!(drawn, [true, true, false], "it stays as it is");
    assert!(made < all, "{made} of {all} copies made");
    assert_eq!(left, 0, "a refused mask ends the budget");
}

/// The copies in a fill count once when a later Transform effect of the fill, which also scales
/// strokes, makes an object of them.
#[test]
fn copies_that_a_later_transform_scales_count_once() {
    let d = Document::new(100.0, 100.0);
    let mut art =
        Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    for params in [json!({"moveH": 1, "copies": 100}), json!({"scaleH": 50, "scaleV": 50, "strokes": true})] {
        art.appearance.items[0].effects_mut().push(fx("distort.transform", params));
    }
    let mut n = masked(1, art);
    let mut left = 1000;
    assert!(draw_masks(&d, &mut n, &mut left));
    assert!(mask_count(&n) > 100, "the mask holds the copies");
    let used = 1000 - left;
    assert!((100..150).contains(&used), "{used} objects");
}

/// Objects that a Pathfinder effect takes away do not pay for those that another effect makes in the
/// same mask.
#[test]
fn objects_a_pathfinder_group_loses_do_not_hide_those_an_effect_makes() {
    let d = Document::new(100.0, 100.0);
    let square = |id: u64| {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look))
    };
    // More objects than the effects make, also where each copy becomes an object of its own.
    let mut united = Node::group(NodeId(10), (11..31).map(square).collect());
    united.appearance.effects.push(fx("pathfinder.add", json!({})));
    // An effect on the whole object puts the path in a group.
    let mut rounded = square(31);
    Arc::make_mut(&mut rounded).appearance.effects.push(fx("stylize.roundCorners", json!({"radius": 2})));
    let members = Node::group(NodeId(9), vec![Arc::new(united), Arc::new(copied(2)), rounded]);
    // The same members in a group whose own effect moves what they draw. It makes a compound path of
    // each fill and stroke with copies, with a member for each copy.
    let mut moved = members.clone();
    moved.appearance.effects.push(fx("distort.transform", json!({"moveH": 5})));
    for (name, art) in [("a plain group", members), ("a group with an effect", moved)] {
        let mut n = masked(1, art);
        let before = mask_count(&n);
        let mut left = 1000;
        draw_masks(&d, &mut n, &mut left);
        assert!(mask_count(&n) < before, "{name}: the Pathfinder effect takes away more objects than the other effects add");
        // The group of the fill and the stroke, the three copies in each, and the group of the rounded path.
        let made = 3 + 2 * 3 + 1;
        assert!(left <= 1000 - made, "{name}: {left} of 1000 left after the other effects made {made} objects");
    }
}

/// The art of a mask that shows a repeat keeps its 3D effect on a group whose members do not knock
/// each other out, whatever the Knockout Group of the repeat, with the effect visible or hidden.
#[test]
fn the_copies_of_a_repeat_in_a_mask_never_knock_each_other_out() {
    let d = Document::new(100.0, 100.0);
    for visible in [true, false] {
        let mut repeat = Node::new(NodeId(3), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(copied(2))], 5.0, 5.0)));
        repeat.appearance.effects.push(Effect { visible, ..fx(crate::EXTRUDE, json!({})) });
        repeat.knockout = Knockout::On;
        let mut n = masked(1, repeat);
        let mut left = 10_000;
        assert!(draw_masks(&d, &mut n, &mut left));
        let art = &n.extras().mask.as_ref().unwrap().art;
        assert!(matches!(art.kind, NodeKind::Group { .. }), "{:?}", art.kind);
        assert_eq!(art.appearance.effects[0].id, crate::EXTRUDE);
        assert_eq!(art.knockout, Knockout::Off, "3D effect visible: {visible}");
    }
}

/// The art of a mask that shows a blend with a 3D effect and Knockout Group On keeps the setting where
/// the effect builds nothing, as a key holds an image: the canvas draws the flat steps with it. The
/// solids that the effect builds never knock each other out.
#[test]
fn a_blend_in_a_mask_keeps_its_knockout_group_where_its_3d_effect_builds_nothing() {
    let d = Document::new(100.0, 100.0);
    for (with_picture, want) in [(true, Knockout::On), (false, Knockout::Off)] {
        let mut members = vec![Arc::new(copied(4))];
        if with_picture {
            let picture = vectorcraft_doc::ImageObject {
                key: "k".into(),
                width: 10,
                height: 10,
                xf: Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            members.push(Arc::new(Node::new(NodeId(5), NodeKind::Image(Box::new(picture)))));
        }
        let keys = [Node::group(NodeId(2), vec![Arc::new(copied(6))]), Node::group(NodeId(3), members)];
        let children = keys.into_iter().map(|key| Arc::new(Node { opacity: 0.5, ..key })).collect();
        let spec = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
        let mut blend = Node::new(NodeId(7), NodeKind::Blend { children, spec: Box::new(spec) });
        blend.appearance.effects.push(fx(crate::EXTRUDE, json!({})));
        blend.knockout = Knockout::On;
        let mut n = masked(1, blend);
        let mut left = 10_000;
        assert!(draw_masks(&d, &mut n, &mut left));
        let art = &n.extras().mask.as_ref().unwrap().art;
        assert!(matches!(art.kind, NodeKind::Group { .. }), "{:?}", art.kind);
        assert_eq!(art.appearance.effects[0].id, crate::EXTRUDE);
        assert_eq!(art.knockout, want, "with an image: {with_picture}");
    }
}

/// A Transform effect whose copies run out of the coordinates a document takes long before their
/// number is charged for the copies it makes and not for those it asks for.
#[test]
fn copies_past_the_reach_of_a_document_are_not_charged() {
    let d = Document::new(100.0, 100.0);
    let mut art =
        Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    art.appearance.effects.push(fx("distort.transform", json!({"scaleH": 1000, "scaleV": 1000, "copies": 1000})));
    let source = masked(1, art);
    let mut n = source.clone();
    let mut left = 50;
    draw_masks(&d, &mut n, &mut left);
    assert!(n != source && left > 0, "{left} of 50 objects left");
}

/// The same holds for a symbol instance, whose copies each hold the art of its symbol.
#[test]
fn copies_of_an_instance_past_the_reach_of_a_document_are_not_charged() {
    let mut d = Document::new(100.0, 100.0);
    let square = |id: u64| {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look))
    };
    d.symbols.push(Symbol { name: "Two".into(), art: Arc::new(Node::group(NodeId(3), vec![square(4), square(5)])), dynamic: false });
    let mut instance = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "Two".into(), xf: Affine::IDENTITY });
    instance.appearance.effects.push(fx("distort.transform", json!({"scaleH": 1000, "scaleV": 1000, "copies": 1000})));
    let source = masked(1, instance);
    let mut n = source.clone();
    let mut left = 1000;
    assert!(draw_masks(&d, &mut n, &mut left), "the copies made fit");
    assert!(n != source && left > 500, "{left} of 1000 objects left");
}

/// An object at 0% opacity in a mask keeps its geometry effects and takes nothing from the budget,
/// except where it still gives shape: in a knockout group, in a compound shape and in a group with a
/// fill of its own. So do an object at 0% opacity in the mask of a member, and a disabled mask.
#[test]
fn members_that_draw_nothing_keep_their_effects_and_take_nothing() {
    let d = Document::new(100.0, 100.0);
    let mut clear = copied(3);
    clear.opacity = 0.0;
    clear.appearance.effects.push(fx("distort.transform", json!({"moveH": 20, "copies": 1000})));
    let clear = Arc::new(clear);
    let group = |id: u64, clear: Vec<Arc<Node>>| Node::group(NodeId(id), clear);
    let mut shape = group(5, vec![clear.clone()]);
    shape.extras_mut().compound_shape = true;
    let mut filled = group(5, vec![clear.clone()]);
    filled.appearance = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0).into();
    let mut disabled = masked(6, Node { opacity: 1.0, ..(*clear).clone() });
    disabled.extras_mut().mask.as_mut().unwrap().disabled = true;
    let cases = [
        ("a member of a member's mask", Arc::new(masked(6, group(7, vec![clear.clone()]))), Knockout::Neutral, true),
        ("a member's disabled mask", Arc::new(disabled), Knockout::Neutral, true),
        ("a member", clear.clone(), Knockout::Neutral, true),
        ("a member of a group", Arc::new(group(5, vec![clear.clone()])), Knockout::Neutral, true),
        ("a member of a knockout group", clear.clone(), Knockout::On, false),
        ("a member of a compound shape", Arc::new(shape), Knockout::Neutral, false),
        ("a member of a group with a fill", Arc::new(filled), Knockout::Neutral, false),
    ];

    let mut alone = masked(1, group(4, vec![Arc::new(copied(2))]));
    let mut expected = 50;
    assert!(draw_masks(&d, &mut alone, &mut expected));
    for (name, member, knockout, fits) in cases {
        let source = masked(1, Node { knockout, ..group(4, vec![Arc::new(copied(2)), member.clone()]) });
        let mut n = source.clone();
        let mut left = 50;
        assert_eq!(draw_masks(&d, &mut n, &mut left), fits, "{name}");
        if fits {
            assert_eq!(left, expected, "{name}: only the object that draws takes from the budget");
            let art = &n.extras().mask.as_ref().unwrap().art;
            assert_eq!(art.children().unwrap()[1], member, "{name}: it stays as it is");
        } else {
            assert_eq!((left, &n), (0, &source), "{name}: the mask does not fit");
        }
    }
}

/// The same goes for the art of a mask on an object in the mask: an object at 0% opacity there, all
/// the art of a disabled mask, and all the art of the mask of an object at 0% opacity in a knockout
/// group, take nothing from the budget.
#[test]
fn art_that_draws_nothing_in_the_mask_of_an_object_in_a_mask_takes_nothing() {
    let d = Document::new(100.0, 100.0);
    let mut shown = copied(3);
    shown.appearance.effects.push(fx("distort.transform", json!({"moveH": 20, "copies": 1000})));
    let clear = Node { opacity: 0.0, ..shown.clone() };
    let mut disabled = masked(5, shown.clone());
    disabled.extras_mut().mask.as_mut().unwrap().disabled = true;
    let clear_object = Node { opacity: 0.0, ..masked(5, shown.clone()) };
    // The effects apply and count in art whose root is hidden, which an enabled mask draws.
    let hidden = masked(5, Node { visible: false, ..shown.clone() });
    // A blend of 1000 steps with an effect, for which its objects are made.
    let key = |id: u64, x: f64| {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 5.0, 5.0)), look))
    };
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1000), ..Default::default() });
    let mut blend = Node::new(NodeId(7), NodeKind::Blend { children: vec![key(8, 0.0), key(9, 60.0)], spec });
    blend.appearance.effects.push(fx("distort.transform", json!({"moveH": 5})));
    let clear_live = Node { opacity: 0.0, ..masked(5, blend.clone()) };
    let mut disabled_live = masked(5, blend.clone());
    disabled_live.extras_mut().mask.as_mut().unwrap().disabled = true;
    let cases = [
        ("a blend in a disabled mask", disabled_live, Knockout::Neutral, true),
        ("a blend in the mask of a clear object in a knockout group", clear_live, Knockout::On, true),
        ("a blend that draws", masked(5, blend), Knockout::Neutral, false),
        ("art with a hidden root", hidden, Knockout::Neutral, false),
        ("clear art", masked(5, clear.clone()), Knockout::Neutral, true),
        ("a clear member of the art", masked(5, Node::group(NodeId(6), vec![Arc::new(clear)])), Knockout::Neutral, true),
        ("a disabled mask", disabled, Knockout::Neutral, true),
        ("a clear object in a knockout group", clear_object, Knockout::On, true),
        ("art that draws", masked(5, shown.clone()), Knockout::Neutral, false),
        ("art that draws in a knockout group", masked(5, shown), Knockout::On, false),
    ];
    for (name, member, knockout, fits) in cases {
        let source = masked(1, Node { knockout, ..Node::group(NodeId(4), vec![Arc::new(copied(2)), Arc::new(member.clone())]) });
        let mut n = source.clone();
        let mut left = 50;
        assert_eq!(draw_masks(&d, &mut n, &mut left), fits, "{name}");
        if fits {
            let art = &n.extras().mask.as_ref().unwrap().art;
            assert_eq!(mask_count(&art.children().unwrap()[1]), mask_count(&member), "{name}: it stays as it is");
        } else {
            assert_eq!((left, &n), (0, &source), "{name}: the mask does not fit");
        }
    }
}
