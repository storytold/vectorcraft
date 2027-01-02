//! Pathfinder panel › Trap on groups that change how their members are drawn: the traps between
//! members go inside the group, so its clipping path and opacity apply to them.

use craft_geom::Rect;
use serde_json::json;
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::appearance::{AppearanceItem, StrokeLayer};
use vectorcraft_doc::{Effect, Knockout, Node};

use super::clip::{id_of, render, select, session};
use super::history;
use crate::*;

include!("../../../engine/src/tests/support/trap_groups.rs");

const RED: Color = Color::Cmyk { c: 0.0, m: 1.0, y: 0.2, k: 0.0 };

/// The ids of the objects directly in the first layer, bottom first.
fn top(s: &Session) -> Vec<NodeId> {
    members(s, s.doc().unwrap().doc.layers[0].id)
}

/// The traps of `group`, a group the command made.
fn traps(s: &Session, group: NodeId) -> Vec<Node> {
    node(s, group).children().unwrap().iter().map(|c| (**c).clone()).collect()
}

/// The clipping path the tests use, across the edge of [`pair`].
const MASK: Rect = Rect::new(40.0, 40.0, 60.0, 60.0);

/// `art` clipped by a [`MASK`] on top of it, in a group at 50% opacity: the clipping path and the
/// group.
fn clipped(s: &mut Session, art: &[NodeId]) -> [NodeId; 2] {
    let mask = rect(s, MASK, RED);
    let ids: Vec<_> = art.iter().copied().chain([mask]).collect();
    let group = made(s, "object.clippingMask.make", &ids);
    change(s, group, |g| g.opacity = 0.5);
    [mask, group]
}

/// The traps of a clip group show only inside its clipping path, as see-through as its members. One
/// undo takes them away.
#[test]
fn the_traps_of_a_clip_group_are_clipped_and_as_see_through_as_the_group() {
    let mut s = session();
    let [yellow, blue] = pair(&mut s);
    let [mask, group] = clipped(&mut s, &[yellow, blue]);
    let (before, undo) = (render(&s), history(&s).0);

    let new = trap(&mut s, &[group]);
    assert_eq!(top(&s), [group], "nothing is added outside the clip group");
    assert_eq!(members(&s, group), [yellow, blue, new[0], mask], "above the topmost member, under the clipping path");
    let strip = traps(&s, new[0]);
    assert_eq!(strip.len(), 1);
    assert_eq!(strip[0].opacity, 1.0, "the group's opacity applies once");
    assert!(strip[0].geometric_bounds().unwrap().height() > MASK.height(), "whole, so it follows an edit of the clipping path");
    assert_eq!(history(&s).0, undo + 1);
    let after = render(&s);
    assert_eq!(after.pixel(52, 30)[3], 0, "the trap reaches past the clipping path, where it is hidden");
    assert_eq!(after.pixel(52, 50), before.pixel(45, 50), "the trap looks as the yellow does in the group");
    assert_ne!(after.pixel(52, 50), before.pixel(52, 50));

    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(members(&s, group), [yellow, blue, mask]);
}

/// Members selected on their own get their traps in the clip group too, and above the see-through
/// group that one of them is in. The trap takes the opacity of that group, whose color it spreads.
#[test]
fn traps_of_selected_members_go_in_the_clip_group_around_them() {
    let mut s = session();
    let blue = rect(&mut s, Rect::new(50.0, 20.0, 80.0, 80.0), BLUE);
    let yellow = rect(&mut s, Rect::new(20.0, 20.0, 50.0, 80.0), YELLOW);
    let faint = made(&mut s, "object.group", &[yellow]);
    change(&mut s, faint, |g| g.opacity = 0.25);
    let [mask, group] = clipped(&mut s, &[blue, faint]);

    let new = trap(&mut s, &[yellow, blue]);
    assert_eq!(top(&s), [group]);
    assert_eq!(members(&s, group), [blue, faint, new[0], mask]);
    assert_eq!(members(&s, faint), [yellow]);
    assert_eq!(traps(&s, new[0])[0].opacity, 0.25);
}

/// Traps between a clip group's members go inside it, and those between a member and the art below
/// the group go above both: they follow the clipping path's edge and take the group's opacity.
#[test]
fn traps_across_the_edge_of_a_clip_group_follow_its_clipping_path() {
    let mut s = session();
    let ground = rect(&mut s, Rect::new(10.0, 10.0, 90.0, 90.0), BLUE);
    let yellow = rect(&mut s, Rect::new(20.0, 20.0, 50.0, 80.0), YELLOW);
    let red = rect(&mut s, Rect::new(50.0, 20.0, 80.0, 80.0), RED);
    let [mask, group] = clipped(&mut s, &[yellow, red]);
    let undo = history(&s).0;

    let new = trap(&mut s, &[ground, group]);
    assert_eq!(new.len(), 2, "one group of traps inside the clip group and one above it");
    assert_eq!(members(&s, group), [yellow, red, new[0], mask]);
    assert_eq!(top(&s), [ground, group, new[1]]);
    assert_eq!(history(&s).0, undo + 1);
    let inner = traps(&s, new[0]);
    assert_eq!(inner.len(), 1, "the yellow spreads into the red once");
    assert_whole(&inner[0]);
    let around = traps(&s, new[1]);
    assert_eq!(around.len(), 2, "the yellow and the red each spread into the blue");
    let reach = MASK.inflate(REACH + 0.02, REACH + 0.02);
    for t in &around {
        assert_eq!(t.opacity, 0.5);
        let b = t.geometric_bounds().unwrap();
        assert_eq!(b.union(reach), reach, "within the trap's reach of the clipping path: {b:?}");
        assert!(b.y0 < MASK.y0 && b.y1 > MASK.y1, "outside the clipping path: {b:?}");
    }
}

/// Is `t` a trap along the whole edge of a [`pair`], which a [`MASK`] hides the ends of?
fn assert_whole(t: &Node) {
    let b = t.geometric_bounds().unwrap();
    assert!((b.y0 - 20.0).abs() < 0.1 && (b.y1 - 80.0).abs() < 0.1, "whole, so it follows an edit of the clipping path: {b:?}");
}

/// A gradient fitted to a member of a clip group goes on into a trap across the edge of the group at
/// its place in the whole member, not in the part the clipping path shows.
#[test]
fn a_gradient_in_a_clip_group_keeps_its_place_in_a_trap_across_the_edge() {
    let mut s = session();
    let ground = rect(&mut s, Rect::new(10.0, 10.0, 90.0, 90.0), BLUE);
    let whole = Rect::new(20.0, 20.0, 80.0, 80.0);
    let art = rect(&mut s, whole, YELLOW);
    let stops = vec![GradientStop::new(0.0, Color::cmyk(0.0, 0.0, 0.4, 0.0)), GradientStop::new(1.0, YELLOW)];
    let ramp = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    change(&mut s, art, |n| n.appearance.set_fill(Paint::Gradient(Box::new(ramp.clone()))));
    let [_, group] = clipped(&mut s, &[art]);

    let new = trap(&mut s, &[ground, group]);
    let around = traps(&s, new[0]);
    assert_eq!(around.len(), 1);
    let want = GradientPaint { geom: Some(ramp.resolve(whole)), ..ramp };
    assert_eq!(around[0].appearance.fill_paint(), Paint::Gradient(Box::new(want)));
}

/// The traps inside a clip group are the same with selected art in front of it, which covers them.
#[test]
fn art_in_front_of_a_clip_group_leaves_the_traps_inside_it_whole() {
    let mut s = session();
    let art = pair(&mut s);
    let [mask, group] = clipped(&mut s, &art);
    let front = rect(&mut s, Rect::new(10.0, 50.0, 90.0, 90.0), RED);

    let new = trap(&mut s, &[group, front]);
    assert_eq!(members(&s, group), [art[0], art[1], new[0], mask]);
    let inner = traps(&s, new[0]);
    assert_eq!(inner.len(), 1);
    assert_whole(&inner[0]);
}

/// Edges without a trap inside a clip group do not keep the traps outside it away, nor the other way round. The
/// command fails only when there is no trap at all, and does not say then that the colors don't meet.
#[test]
fn edges_without_a_trap_on_one_side_of_a_clip_group_leave_the_traps_on_the_other() {
    let paper = Color::Cmyk { c: 0.0, m: 0.0, y: 0.0, k: 0.0 };
    for (what, below, beside, inside, outside) in
        [("paper inside", BLUE, paper, 0, 1), ("paper outside", paper, BLUE, 1, 0), ("paper on both sides", paper, paper, 0, 0)]
    {
        let mut s = session();
        let ground = rect(&mut s, Rect::new(10.0, 10.0, 90.0, 90.0), below);
        let yellow = rect(&mut s, Rect::new(20.0, 20.0, 50.0, 80.0), YELLOW);
        let right = rect(&mut s, Rect::new(50.0, 20.0, 80.0, 80.0), beside);
        let [_, group] = clipped(&mut s, &[yellow, right]);
        select(&mut s, &[ground, group]);
        let error = s.execute("object.pathfinder.trap", &json!({"thickness": REACH})).err().map(|e| e.to_string());
        assert_eq!(error.is_none(), inside + outside > 0, "{what}: {error:?}");
        assert!(error.as_ref().is_none_or(|e| e.contains("a trap is not needed")), "{what}: {error:?}");
        // The groups of traps next to the two rectangles and the clipping path, and next to the ground and the group.
        assert_eq!((members(&s, group).len() - 3, top(&s).len() - 2), (inside, outside), "{what}");
    }
}

/// A clip group in which only one fill can trap gets no traps inside it, also when its whole shapes are too complex
/// to find what shows of them. The traps with the art around the group are still made.
#[test]
fn a_clip_group_with_one_fill_that_can_trap_leaves_the_traps_around_it() {
    let mut s = session();
    let ground = rect(&mut s, Rect::new(10.0, 10.0, 90.0, 90.0), BLUE);
    // 1,100 yellow bars across and 1,100 bars down in front of them. Their edges cross 4,840,000 times, more than the
    // path operations take. Inside the clipping path, 40 bars cross 40 others.
    let [across, down] = [true, false].map(|across| {
        let bar = |i: u32| {
            let at = f64::from(i) * 0.5;
            craft_geom::shapes::rectangle(if across { Rect::new(0.0, at, 550.0, at + 0.25) } else { Rect::new(at, 0.0, at + 0.25, 550.0) }).subpaths
        };
        let path = craft_geom::PathData::new((0..1100).flat_map(bar).collect());
        let id = rect(&mut s, Rect::new(0.0, 0.0, 550.0, 550.0), YELLOW);
        change(&mut s, id, |n| {
            n.kind = NodeKind::Path { path, rule: craft_geom::FillRule::NonZero, live: None, clipping: false, guide: false };
        });
        id
    });
    let freeform = Gradient::new(GradientKind::Freeform, vec![GradientStop::new(0.0, YELLOW), GradientStop::new(1.0, RED)]);
    change(&mut s, down, |n| n.appearance.set_fill(Paint::Gradient(Box::new(GradientPaint::new(freeform)))));
    let [mask, group] = clipped(&mut s, &[across, down]);
    select(&mut s, &[ground, group]);
    s.execute("object.pathfinder.trap", &json!({"thickness": 0.1})).unwrap();
    assert_eq!(members(&s, group), [across, down, mask]);
    assert_eq!(top(&s).len(), 3, "the ground, the clip group and the traps above them");
}

/// Traps in a clip group inside another one are whole, and those between its members and other
/// members of the outer one follow the inner clipping path only.
#[test]
fn traps_in_nested_clip_groups_are_cut_by_the_clipping_paths_they_are_outside_of() {
    let mut s = session();
    let ground = rect(&mut s, Rect::new(10.0, 10.0, 90.0, 90.0), RED);
    let art = pair(&mut s);
    let [mask, inner] = clipped(&mut s, &art);
    let window = rect(&mut s, Rect::new(45.0, 45.0, 55.0, 55.0), RED);
    let outer = made(&mut s, "object.clippingMask.make", &[ground, inner, window]);

    let new = trap(&mut s, &[outer]);
    assert_eq!(new.len(), 2);
    assert_eq!(top(&s), [outer]);
    assert_eq!(members(&s, inner), [art[0], art[1], new[0], mask]);
    assert_eq!(members(&s, outer), [ground, inner, new[1], window]);
    let strip = traps(&s, new[0]);
    assert_eq!(strip.len(), 1);
    assert_whole(&strip[0]);
    let around = traps(&s, new[1]).iter().map(|t| t.geometric_bounds().unwrap()).reduce(|a, b| a.union(b)).unwrap();
    assert!(around.y0 < 45.0, "past the outer clipping path: {around:?}");
    assert!(around.y0 > MASK.y0 - REACH - 0.1, "at the edge of the inner one: {around:?}");
}

/// An empty group makes no traps, but the traps go above it when it is the topmost selected object,
/// so the art below it that isn't selected doesn't cover them.
#[test]
fn traps_go_above_a_selected_group_without_shapes() {
    let mut s = session();
    let [yellow, blue] = pair(&mut s);
    let between = rect(&mut s, Rect::new(10.0, 10.0, 90.0, 90.0), RED);
    let gone = rect(&mut s, Rect::new(0.0, 0.0, 5.0, 5.0), RED);
    let empty = made(&mut s, "object.group", &[gone]);
    change(&mut s, empty, |g| g.children_mut().unwrap().clear());

    let new = trap(&mut s, &[yellow, blue, empty]);
    assert_eq!(top(&s), [yellow, blue, between, empty, new[0]]);
}

fn effect(g: &mut Node, id: &str, params: serde_json::Value) {
    g.appearance.effects.push(Effect { id: id.into(), params, visible: true });
}

/// An instance of a symbol that holds more art than the effects of a group take, 262,144 objects.
fn vast_instance(s: &mut Session) -> NodeId {
    let square = rect(s, Rect::new(200.0, 20.0, 210.0, 30.0), RED);
    let instance = id_of(&s.execute("symbol.new", &json!({"ids": [square.0], "name": "Vast"})).unwrap());
    s.edit("Change", |d, _| {
        let path = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let squares = (0..262_144).map(|_| std::sync::Arc::new(Node::path(d.alloc_id(), path.clone(), Default::default()))).collect();
        let art = Node::group(d.alloc_id(), squares);
        d.symbols.iter_mut().find(|symbol| symbol.name == "Vast").unwrap().art = std::sync::Arc::new(art);
        Ok(())
    })
    .unwrap();
    instance
}

/// Shapes in a group with a Transform effect trap with each other where the effect shows them, whatever art
/// the symbol instances beside them hold. A compound shape takes the art of the instances in it, so there
/// the limit on that art stops Trap.
#[test]
fn symbols_past_the_limit_stop_trap_only_for_a_combined_shape() {
    for combined in [false, true] {
        let mut s = session();
        let instance = vast_instance(&mut s);
        let [yellow, blue] = pair(&mut s);
        let back = if combined {
            let more = rect(&mut s, Rect::new(5.0, 20.0, 20.0, 80.0), YELLOW);
            self::made(&mut s, "object.compoundShape.make", &[more, yellow])
        } else {
            yellow
        };
        let group = self::made(&mut s, "object.group", &[instance, back, blue]);
        change(&mut s, group, |g| {
            effect(g, "distort.transform", json!({"moveH": 5.0}));
            g.knockout = Knockout::On;
        });
        if combined {
            select(&mut s, &[back, blue]);
            let error = s.execute("object.pathfinder.trap", &json!({"thickness": REACH})).unwrap_err().to_string();
            assert!(error.ends_with("select fewer objects"), "{error}");
            continue;
        }
        let new = trap(&mut s, &[back, blue]);
        let made: Vec<Rect> = new.iter().flat_map(|g| traps(&s, *g)).filter_map(|t| t.geometric_bounds()).collect();
        assert!(made.iter().any(|b| b.x0 < 55.1 && b.x1 > 54.9), "no trap at the moved edge: {made:?}");
    }
}

/// A group whose own stroke would be drawn round the traps, whose effect would trap or reshape them
/// or whose knockout would clear the color under them keeps its members, as does a locked one. Their
/// traps go above the selected object at the group's opacity.
#[test]
fn traps_stay_out_of_a_group_that_would_draw_them_wrongly() {
    let looks: [(&str, Look); 5] = [
        ("stroke", |g| g.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(RED), 1.0)))),
        ("trap effect", |g| effect(g, "pathfinder.trap", json!({}))),
        ("reshaping effect", |g| effect(g, "path.offsetPath", json!({"offset": 5}))),
        ("knockout", |g| g.knockout = Knockout::On),
        ("locked", |g| g.locked = true),
    ];
    for (name, look) in looks {
        let mut s = session();
        let (art, group, outer) = nested(&mut s, look);
        let new = trap(&mut s, &[outer]);
        assert_eq!(members(&s, group), art, "{name}");
        assert_eq!(top(&s), [outer, new[0]], "{name}");
        assert_eq!(traps(&s, new[0])[0].opacity, 0.5, "{name}");
    }
}

/// A Transform effect moves a trap with the members, and a raster effect is drawn for them together,
/// so the traps go inside a group with either.
#[test]
fn traps_go_inside_a_group_with_a_transform_or_raster_effect() {
    let looks: [(&str, Look); 2] = [
        ("transform", |g| effect(g, "distort.transform", json!({"moveH": 5}))),
        ("raster effect", |g| effect(g, "stylize.dropShadow", json!({"x": 2, "y": 2, "blur": 1}))),
    ];
    for (name, look) in looks {
        let mut s = session();
        let (art, group, outer) = nested(&mut s, look);
        let new = trap(&mut s, &[outer]);
        assert_eq!(top(&s), [outer], "{name}");
        assert_eq!(members(&s, group), [art[0], art[1], new[0]], "{name}");
        assert_eq!(traps(&s, new[0])[0].opacity, 1.0, "{name}");
    }
}

/// The box around all the traps in `groups`.
fn reach(s: &Session, groups: &[NodeId]) -> Rect {
    groups.iter().flat_map(|g| traps(s, *g)).filter_map(|t| t.geometric_bounds()).reduce(|a, b| a.union(b)).unwrap()
}

/// Is `b` the box of a trap along a vertical edge at `x`, not much wider than its reach?
#[track_caller]
fn assert_along(b: Rect, x: f64) {
    assert!(b.x0 < x + 0.1 && b.x1 > x - 0.1 && b.width() < REACH + 0.1, "no trap along the edge at {x}: {b:?}");
}

/// Traps inside a group with a Transform effect follow its shapes without the effect, which moves the traps
/// too. Those between its shapes and art outside it follow the shapes where the effect shows them.
#[test]
fn traps_beside_a_group_with_a_transform_follow_what_it_shows() {
    let mut s = session();
    let [yellow, blue] = pair(&mut s);
    let group = made(&mut s, "object.group", &[yellow, blue]);
    change(&mut s, group, |g| effect(g, "distort.transform", json!({"moveH": 10})));
    let beside = rect(&mut s, Rect::new(90.0, 20.0, 120.0, 80.0), YELLOW);

    let new = trap(&mut s, &[group, beside]);
    assert_eq!(new.len(), 2);
    assert_eq!(members(&s, group), [yellow, blue, new[0]]);
    assert_eq!(top(&s), [group, beside, new[1]]);
    assert_along(reach(&s, &new[..1]), 50.0);
    assert_along(reach(&s, &new[1..]), 90.0);
}

/// Traps that stay out of a group with geometry effects follow its shapes as the effects show them, when
/// the group or its members are selected, at the group's opacity.
#[test]
fn traps_above_a_reshaped_group_follow_what_it_shows() {
    let looks: [(&str, Look); 2] = [
        ("knockout", |g| {
            g.knockout = Knockout::On;
            effect(g, "distort.transform", json!({"moveH": 10}));
        }),
        ("offset path", |g| {
            effect(g, "distort.transform", json!({"moveH": 10}));
            effect(g, "path.offsetPath", json!({"offset": 0.01}));
        }),
    ];
    for (name, look) in looks {
        for inside in [false, true] {
            let mut s = session();
            let (art, group, outer) = nested(&mut s, look);
            let new = if inside { trap(&mut s, &art) } else { trap(&mut s, &[outer]) };
            assert_eq!(members(&s, group), art, "{name}");
            assert_eq!(new.len(), 1, "{name}");
            assert_along(reach(&s, &new), 60.0);
            assert_eq!(traps(&s, new[0])[0].opacity, 0.5, "{name}");
        }
    }
}

/// A trap between art in a group and art beside it is as see-through as the art it spreads: it has the opacity
/// of the object and of each group around that once, also when an effect of a group moves the object.
#[test]
fn a_trap_beside_a_group_has_each_opacity_once() {
    for moved in [0.0, 10.0] {
        let mut s = session();
        let yellow = rect(&mut s, Rect::new(20.0, 20.0, 50.0, 80.0), YELLOW);
        let inner = made(&mut s, "object.group", &[yellow]);
        let outer = made(&mut s, "object.group", &[inner]);
        for id in [yellow, inner, outer] {
            change(&mut s, id, |n| n.opacity = 0.5);
        }
        if moved > 0.0 {
            change(&mut s, outer, |g| effect(g, "distort.transform", json!({"moveH": moved})));
        }
        let blue = rect(&mut s, Rect::new(50.0 + moved, 20.0, 80.0 + moved, 80.0), BLUE);
        let new = trap(&mut s, &[outer, blue]);
        assert_eq!(top(&s), [outer, blue, new[0]]);
        let strips = traps(&s, new[0]);
        assert_eq!(strips.len(), 1, "moved by {moved}");
        assert_eq!(strips[0].opacity * strips[0].appearance.fill().unwrap().opacity, 0.125, "moved by {moved}");
    }
}

/// A trap that spreads a key of a blend goes above the blend and has the opacity of the blend.
#[test]
fn a_trap_from_a_key_of_a_blend_has_the_opacity_of_the_blend() {
    let mut s = session();
    let far = rect(&mut s, Rect::new(20.0, 200.0, 50.0, 260.0), YELLOW);
    let [yellow, blue] = pair(&mut s);
    let blend = made(&mut s, "object.blend.make", &[far, yellow]);
    change(&mut s, blend, |n| n.opacity = 0.5);
    let new = trap(&mut s, &[yellow, blue]);
    assert_eq!(top(&s), [blend, blue, new[0]]);
    assert_eq!(traps(&s, new[0]).iter().map(|t| t.opacity).collect::<Vec<_>>(), [0.5]);
}

/// The copies that a Transform effect of a group makes get traps with the art below the group.
#[test]
fn traps_follow_the_copies_of_a_groups_transform() {
    let mut s = session();
    let ground = rect(&mut s, Rect::new(0.0, 10.0, 100.0, 90.0), BLUE);
    let yellow = rect(&mut s, Rect::new(10.0, 20.0, 20.0, 80.0), YELLOW);
    let group = made(&mut s, "object.group", &[yellow]);
    change(&mut s, group, |g| effect(g, "distort.transform", json!({"moveH": 40, "copies": 1})));

    let new = trap(&mut s, &[ground, group]);
    assert_eq!(top(&s), [ground, group, new[0]]);
    let b = reach(&s, &new);
    assert!((b.x0 - (10.0 - REACH)).abs() < 0.1 && (b.x1 - (60.0 + REACH)).abs() < 0.1, "around the path and its copy: {b:?}");
}

/// The copies of one path in a group that traps stay out of trap with each other where a gradient gives them
/// other colors at the edge between them.
#[test]
fn copies_beside_each_other_in_a_group_without_traps_inside_trap() {
    let mut s = session();
    let art = rect(&mut s, Rect::new(10.0, 20.0, 30.0, 80.0), YELLOW);
    let stops = vec![GradientStop::new(0.0, YELLOW), GradientStop::new(1.0, BLUE)];
    let ramp = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    change(&mut s, art, |n| n.appearance.set_fill(Paint::Gradient(Box::new(ramp))));
    let group = made(&mut s, "object.group", &[art]);
    change(&mut s, group, |g| {
        g.knockout = Knockout::On;
        effect(g, "distort.transform", json!({"moveH": 20, "copies": 1}));
    });
    let apart = rect(&mut s, Rect::new(200.0, 20.0, 220.0, 80.0), RED);

    let new = trap(&mut s, &[group, apart]);
    assert_eq!(members(&s, group), [art]);
    assert_eq!(top(&s), [group, apart, new[0]]);
    assert_along(reach(&s, &new), 30.0);
}

/// Traps across the edge of a clip group with a Transform effect follow its clipping path where the effect
/// moves it.
#[test]
fn traps_across_the_edge_of_a_moved_clip_group_follow_the_moved_clipping_path() {
    let mut s = session();
    let ground = rect(&mut s, Rect::new(10.0, 10.0, 90.0, 90.0), BLUE);
    let yellow = rect(&mut s, Rect::new(20.0, 20.0, 50.0, 80.0), YELLOW);
    let red = rect(&mut s, Rect::new(50.0, 20.0, 80.0, 80.0), RED);
    let [mask, group] = clipped(&mut s, &[yellow, red]);
    change(&mut s, group, |g| effect(g, "distort.transform", json!({"moveH": 15})));

    let new = trap(&mut s, &[ground, group]);
    assert_eq!(new.len(), 2);
    assert_eq!(members(&s, group), [yellow, red, new[0], mask]);
    let inner = traps(&s, new[0]);
    assert_eq!(inner.len(), 1);
    assert_whole(&inner[0]);
    assert_along(inner[0].geometric_bounds().unwrap(), 50.0);
    let (b, shown) = (reach(&s, &new[1..]), Rect::new(MASK.x0 + 15.0, MASK.y0, MASK.x1 + 15.0, MASK.y1));
    let around = shown.inflate(REACH, REACH);
    let off = [b.x0 - around.x0, b.x1 - around.x1, b.y0 - around.y0, b.y1 - around.y1].into_iter().map(f64::abs).fold(0.0, f64::max);
    assert!(off < 0.1, "{b:?}, not {around:?}");
}

/// A compound path that clips has no traps, though it has a fill, nor have the source shapes of a
/// Shaper Group: with one shape left there is nothing to trap.
#[test]
fn clipping_compound_paths_and_shaper_sources_make_no_traps() {
    let mut s = session();
    let [yellow, blue] = pair(&mut s);
    let far = rect(&mut s, Rect::new(0.0, 0.0, 10.0, 10.0), BLUE);
    let mask = made(&mut s, "object.compoundPath.make", &[blue, far]);
    let clip = made(&mut s, "object.clippingMask.make", &[yellow, mask]);
    change(&mut s, mask, |n| n.appearance.set_fill(Paint::solid(BLUE)));

    let mut shaper = session();
    let [source, drawn] = pair(&mut shaper);
    let group = made(&mut shaper, "object.group", &[source, drawn]);
    change(&mut shaper, group, |g| g.extras_mut().shaper = Some(Box::default()));

    for (name, mut s, id) in [("clipping path", s, clip), ("shaper source", shaper, group)] {
        select(&mut s, &[id]);
        let undo = history(&s).0;
        let e = s.execute("object.pathfinder.trap", &json!({"thickness": REACH})).unwrap_err().to_string();
        assert!(e.contains("two or more objects"), "{name}: {e}");
        assert_eq!(history(&s).0, undo, "{name}");
    }
}

/// A clip group whose clipping path is a group of a [`pair`]: the pair and the clip group.
fn clipped_by_a_group(s: &mut Session) -> ([NodeId; 2], NodeId) {
    let masks = pair(s);
    let mask = made(s, "object.group", &masks);
    let art = rect(s, Rect::new(10.0, 10.0, 90.0, 90.0), RED);
    let group = made(s, "object.group", &[mask, art]);
    change(s, group, |g| {
        let NodeKind::Group { clip, .. } = &mut g.kind else { panic!("not a group") };
        *clip = true;
    });
    assert_eq!(members(s, group), [mask, art]);
    (masks, group)
}

/// The source shapes of a Shaper Group and the members of a group that clips make no traps when they
/// are selected themselves, and the document stays as it was.
#[test]
fn undrawn_shapes_selected_themselves_make_no_traps() {
    let mut shaper = session();
    let sources = pair(&mut shaper);
    select(&mut shaper, &sources);
    let made_group = id_of(&shaper.execute("shaper.scribble", &json!({"points": [[35, 50], [65, 50]]})).unwrap());
    assert!(node(&shaper, made_group).extras().shaper.is_some());
    let holder = members(&shaper, made_group)[0];
    assert_eq!(members(&shaper, holder), sources, "the Shaper Group keeps its source shapes");

    let mut clip = session();
    let (masks, _) = clipped_by_a_group(&mut clip);

    for (name, mut s, ids) in [("shaper sources", shaper, sources), ("members of a clipping group", clip, masks)] {
        select(&mut s, &ids);
        assert_eq!(s.doc().unwrap().selection.objects, ids, "{name}");
        let (undo, before) = (history(&s).0, s.doc().unwrap().doc.layers.clone());
        let e = s.execute("object.pathfinder.trap", &json!({"thickness": REACH})).unwrap_err().to_string();
        assert!(e.contains("two or more objects"), "{name}: {e}");
        assert_eq!(history(&s).0, undo, "{name}");
        assert_eq!(s.doc().unwrap().doc.layers, before, "{name}");
    }
}

/// A live Pathfinder effect on a clipping layer combines the clipping path with the other members and
/// clips nothing, so the shapes in the clipping path make traps when they are selected themselves, and
/// so does a shape outside it. The same goes for a clip group inside a group with such an effect.
#[test]
fn clipping_shapes_that_an_effect_combines_make_traps_when_selected_themselves() {
    let mut s = session();
    let [yellow, blue] = pair(&mut s);
    let mask = made(&mut s, "object.group", &[yellow, blue]);
    let red = rect(&mut s, Rect::new(80.0, 20.0, 95.0, 80.0), RED);
    let layer = s.doc().unwrap().doc.layers[0].id;
    change(&mut s, layer, |l| {
        effect(l, "pathfinder.merge", json!({}));
        let NodeKind::Layer { clip, .. } = &mut l.kind else { panic!("not a layer") };
        *clip = true;
    });
    assert_eq!(top(&s), [mask, red]);
    let made: Vec<Rect> = trap(&mut s, &[yellow, blue, red]).iter().flat_map(|g| traps(&s, *g)).filter_map(|t| t.geometric_bounds()).collect();
    for edge in [50.0, 80.0] {
        assert!(made.iter().any(|b| b.x0 < edge + 0.1 && b.x1 > edge - 0.1), "no trap at the edge at {edge}: {made:?}");
    }

    let mut s = session();
    let (masks, group) = clipped_by_a_group(&mut s);
    let outer = self::made(&mut s, "object.group", &[group]);
    change(&mut s, outer, |g| effect(g, "pathfinder.merge", json!({})));
    let new = trap(&mut s, &masks);
    assert_eq!(top(&s), [outer, new[0]]);
}

/// A clip group inside a group with a live Pathfinder effect, which combines the clipping path with
/// the other members: a clipping path that is one path makes traps when it is selected itself, and any
/// clipping path does when its clip group is selected.
#[test]
fn a_clipping_path_that_an_effect_combines_makes_traps_with_its_clip_group() {
    let cases = [("path itself", false, false), ("clip group of a path", false, true), ("clip group of a group", true, true)];
    for (name, grouped, selects_group) in cases {
        let mut s = session();
        let [yellow, blue] = pair(&mut s);
        let mask = if grouped { made(&mut s, "object.group", &[yellow, blue]) } else { blue };
        let red = rect(&mut s, Rect::new(80.0, 20.0, 95.0, 80.0), RED);
        let clip = made(&mut s, "object.group", &[mask, red]);
        change(&mut s, clip, |g| {
            g.set_clips(true);
            if !grouped {
                g.children_mut().unwrap().iter_mut().take(1).for_each(|c| std::sync::Arc::make_mut(c).set_clipping_path(true));
            }
        });
        assert_eq!(node(&s, blue).is_clipping_path(), !grouped, "{name}");
        let outer = made(&mut s, "object.group", &[clip]);
        change(&mut s, outer, |g| effect(g, "pathfinder.merge", json!({})));

        let ids = if selects_group { vec![clip] } else { vec![blue, red] };
        let new = trap(&mut s, &ids);
        assert_eq!(top(&s).last(), Some(&new[0]), "{name}");
        assert!(top(&s).contains(&outer), "{name}");
        let made: Vec<Rect> = traps(&s, new[0]).iter().filter_map(|t| t.geometric_bounds()).collect();
        let edges = if grouped { vec![50.0, 80.0] } else { vec![80.0] };
        for edge in edges {
            let along = |b: &Rect| b.x0 < edge + 0.1 && b.x1 > edge - 0.1 && b.y0 < 20.1 && b.y1 > 79.9;
            assert!(made.iter().any(along), "{name}: no trap along the whole edge at {edge}: {made:?}");
        }
    }
}

/// A selected clipping path or Shaper source makes no traps, but when it is the topmost selected object
/// the traps go above the group around it, so the art below that group doesn't cover them.
#[test]
fn traps_go_above_the_group_around_an_undrawn_selected_shape() {
    for name in ["clipping path", "shaper source"] {
        let mut s = session();
        let [yellow, blue] = pair(&mut s);
        let between = rect(&mut s, Rect::new(10.0, 10.0, 90.0, 90.0), RED);
        let undrawn = rect(&mut s, Rect::new(0.0, 0.0, 5.0, 5.0), RED);
        let drawn = rect(&mut s, Rect::new(0.0, 0.0, 5.0, 5.0), RED);
        let group = made(&mut s, "object.group", &[undrawn, drawn]);
        change(&mut s, group, |g| if name == "clipping path" { g.set_clips(true) } else { g.extras_mut().shaper = Some(Box::default()) });

        let new = trap(&mut s, &[yellow, blue, undrawn]);
        assert_eq!(members(&s, group), [undrawn, drawn], "{name}");
        assert_eq!(top(&s), [yellow, blue, between, group, new[0]], "{name}");
    }
}

/// A blue square in the back layer and a yellow one, smaller, above it in a front layer with
/// `look`: the layer and the two squares.
fn layers(s: &mut Session, look: impl FnOnce(&mut Session, NodeId)) -> [NodeId; 3] {
    let blue = rect(s, Rect::new(10.0, 10.0, 90.0, 90.0), BLUE);
    let front = id_of(&s.execute("layer.new", &json!({})).unwrap());
    let yellow = rect(s, Rect::new(20.0, 20.0, 80.0, 80.0), YELLOW);
    look(s, front);
    [front, blue, yellow]
}

/// Traps between two plain layers go above the topmost selected object, in the front layer.
#[test]
fn traps_between_plain_layers_go_in_the_front_one() {
    let mut s = session();
    let [front, blue, yellow] = layers(&mut s, |_, _| ());
    let new = trap(&mut s, &[blue, yellow]);
    assert_eq!(top(&s), [blue]);
    assert_eq!(members(&s, front), [yellow, new[0]]);
}

/// A trap round what a clipping layer shows goes in the layer of the art it lies on, where the
/// clipping path doesn't hide it, at the clipping layer's opacity.
#[test]
fn a_trap_round_a_clipping_layer_goes_in_the_layer_below() {
    let mut s = session();
    let [front, blue, yellow] = layers(&mut s, |s, front| {
        let mask = rect(s, MASK, RED);
        change(s, front, |l| {
            l.children_mut().unwrap().rotate_right(1);
            l.set_clips(true);
            l.opacity = 0.5;
        });
        assert_eq!(members(s, front)[0], mask);
    });
    let before = render(&s);
    let new = trap(&mut s, &[blue, yellow]);
    assert_eq!(top(&s), [blue, new[0]]);
    assert_eq!(members(&s, front).last(), Some(&yellow));
    assert_eq!(traps(&s, new[0])[0].opacity, 0.5);
    let after = render(&s);
    let (strip, art) = (after.pixel(38, 50), before.pixel(50, 50));
    // The layer's opacity and the trap's round apart.
    assert!(strip.iter().zip(art).all(|(a, b)| a.abs_diff(b) <= 2), "the trap shows as the yellow does in its layer: {strip:?}, {art:?}");
    assert_eq!(after.pixel(50, 50), before.pixel(50, 50));
}
