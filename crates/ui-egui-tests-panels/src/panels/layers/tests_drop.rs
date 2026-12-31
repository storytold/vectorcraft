//! Rows and the selection square dragged with the pointer onto top-level layers and sublayers: the mark, the layer the
//! art lands in and the undo step (#10580).

use craft::ui::contract::Role;
use craft::ui::runtime::drag::{self, DropMark};
use egui::{Key, Modifiers, Pos2};
use serde_json::json;
use vectorcraft_engine::Session;

use super::tests::undo_len;
use super::*;
use crate::tests::panel_harness::Panel;

/// The panel over, top down: the empty layers "Three" and "Two", the open layer "One" holding the empty sublayer "Sub"
/// and the rectangles "Upper" and "Lower", and the empty layer "Base".
struct Rig {
    panel: Panel,
    three: NodeId,
    two: NodeId,
    one: NodeId,
    sub: NodeId,
    base: NodeId,
    upper: NodeId,
    lower: NodeId,
}

fn run(app: &mut VectorcraftApp, id: &str, p: serde_json::Value) -> serde_json::Value {
    app.session.execute(id, &p).unwrap()
}

fn made(v: &serde_json::Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

impl Rig {
    fn new() -> Self {
        Self::with(|_, _| ())
    }

    /// The rig, its document changed by `edit` (given the layer "Three") before the panel shows it.
    fn with(edit: impl FnOnce(&mut VectorcraftApp, NodeId)) -> Self {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({"width": 200, "height": 200}));
        let base = app.session.active().unwrap().doc.layers[0].id;
        run(&mut app, "layer.setProps", json!({"ids": [base.0], "name": "Base"}));
        let one = made(&run(&mut app, "layer.new", json!({"name": "One"})));
        let mut rect = |name: &str, x: u32| {
            let id = made(&run(&mut app, "shape.rectangle", json!({"x": x, "y": 20, "width": 30, "height": 30})));
            run(&mut app, "layer.setProps", json!({"ids": [id.0], "name": name}));
            id
        };
        let (lower, upper) = (rect("Lower", 10), rect("Upper", 60));
        run(&mut app, "select.none", json!({}));
        let sub = made(&run(&mut app, "layer.newSublayer", json!({"parent": one.0, "name": "Sub"})));
        let two = made(&run(&mut app, "layer.new", json!({"name": "Two", "top": true})));
        let three = made(&run(&mut app, "layer.new", json!({"name": "Three", "top": true})));
        expand(&mut app, &json!({})).unwrap();
        edit(&mut app, three);
        let top: Vec<NodeId> = app.session.active().unwrap().doc.layers.iter().rev().map(|l| l.id).collect();
        assert_eq!(top, [three, two, one, base]);
        Self { panel: Panel::new(app, show), three, two, one, sub, base, upper, lower }
    }

    /// The point `share` of the way down the row `name`, in the middle of its width.
    fn at(&self, name: &str, share: f32) -> Pos2 {
        let row = self.panel.rect_role(name, Role::TREE_ITEM);
        Pos2::new(row.center().x, row.top() + row.height() * share)
    }

    /// Drags the row `name` to `to` and returns the mark shown there before the release.
    fn drop_row(&mut self, name: &str, to: Pos2) -> Option<DropMark> {
        let from = self.at(name, 0.5);
        self.drop_from(from, to)
    }

    fn drop_from(&mut self, from: Pos2, to: Pos2) -> Option<DropMark> {
        self.panel.drag_hold_between(from, to);
        let mark = drag::mark(self.panel.ctx());
        self.panel.release();
        mark
    }

    fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.panel.app().session.active().unwrap().doc.parent_of(id)
    }

    /// What `layer` holds, top down.
    fn inside(&self, layer: NodeId) -> Vec<NodeId> {
        let app = self.panel.app();
        app.session.active().unwrap().doc.node(layer).unwrap().children().unwrap().iter().rev().map(|n| n.id).collect()
    }

    fn steps(&self) -> usize {
        undo_len(&self.panel.app())
    }

    fn undo(&mut self) {
        self.panel.app().run("edit.undo", json!({})).unwrap();
        self.panel.frame();
    }
}

/// The row `name` of the layer "One" while the rig is made.
fn object_in_one(app: &VectorcraftApp, name: &str) -> NodeId {
    let one = &app.session.active().unwrap().doc.layers[1];
    one.children().unwrap().iter().find(|n| n.name.as_deref() == Some(name)).unwrap().id
}

/// Whether `mark` is the box on the row that holds `at`.
fn boxes(mark: Option<DropMark>, at: Pos2) -> bool {
    matches!(mark, Some(DropMark::Into(row)) if row.contains(at))
}

/// An object row released over the middle or either edge of an empty top-level layer goes into that layer, which shows
/// the box, in one undo step.
#[test]
fn an_object_row_dropped_on_an_empty_layer_goes_into_it() {
    let mut rig = Rig::new();
    for (name, layer) in [("Three", rig.three), ("Two", rig.two), ("Base", rig.base)] {
        for share in [0.1, 0.5, 0.9] {
            let (before, to) = (rig.steps(), rig.at(name, share));
            let mark = rig.drop_row("Upper", to);
            assert!(boxes(mark, to), "{name} at {share} shows the box: {mark:?}");
            assert_eq!(rig.parent(rig.upper), Some(layer), "{name} at {share}");
            assert_eq!(rig.steps(), before + 1, "{name} at {share} is one step");
            rig.undo();
            assert_eq!(rig.parent(rig.upper), Some(rig.one), "one Undo takes it back from {name}");
        }
    }
}

/// Several highlighted rows go into an empty layer together, in their order and in one step; with Alt their copies do
/// and the rows stay.
#[test]
fn several_rows_dropped_on_an_empty_layer_go_into_it_together() {
    let mut rig = Rig::with(|app, _| {
        let name = |app: &VectorcraftApp, name: &str| {
            let doc = &app.session.active().unwrap().doc;
            doc.layers[1].children().unwrap().iter().find(|n| n.name.as_deref() == Some(name)).unwrap().id.0
        };
        let ids = [name(app, "Upper"), name(app, "Lower")];
        run(app, "layer.highlight", json!({"ids": ids, "mode": "set"}));
    });
    let (before, edge) = (rig.steps(), rig.at("Three", 0.9));
    let mark = rig.drop_row("Upper", edge);
    assert!(boxes(mark, edge), "{mark:?}");
    assert_eq!(rig.inside(rig.three), [rig.upper, rig.lower]);
    assert_eq!(rig.steps(), before + 1);
    rig.undo();
    assert!(rig.inside(rig.three).is_empty(), "one Undo takes both back");
    let source = rig.panel.app().session.active().unwrap().doc.clone();
    let (from, to) = (rig.at("Upper", 0.5), rig.at("Three", 0.1));
    rig.panel.drag_between(from, to, Modifiers::ALT);
    assert_eq!(rig.inside(rig.three).len(), 2, "both are copied");
    let copies = rig.inside(rig.three);
    assert_ne!(copies[0], copies[1], "each row has its own copy");
    let app = rig.panel.app();
    let doc = &app.session.active().unwrap().doc;
    for (copy, original) in copies.iter().zip([rig.upper, rig.lower]) {
        assert!(![rig.upper, rig.lower].contains(copy), "a copy has a new ID");
        let (copy, original) = (doc.node(*copy).unwrap(), source.node(original).unwrap());
        assert_eq!(copy.name, original.name, "Upper and Lower are copied in display order");
        assert_eq!(copy.kind, original.kind, "the copy preserves the original geometry");
    }
    drop(app);
    assert_eq!(rig.inside(rig.one), [rig.sub, rig.upper, rig.lower], "the rows stay");
    assert_eq!(rig.steps(), before + 1);
}

/// The selection square carries the selected art into an empty layer over its middle and its edges.
#[test]
fn a_selection_square_dropped_on_an_empty_layer_goes_into_it() {
    let mut rig = Rig::with(|app, _| {
        let art = app.session.active().unwrap().doc.layers[1].children().unwrap().iter().find(|n| n.name.as_deref() == Some("Upper")).unwrap().id;
        run(app, "select.set", json!({"ids": [art.0]}));
    });
    for share in [0.1, 0.5, 0.9] {
        let from = rig.panel.rect_role("Select art of Upper", Role::BUTTON).center();
        let to = rig.at("Three", share);
        let mark = rig.drop_from(from, to);
        assert!(boxes(mark, to), "Three at {share}: {mark:?}");
        assert_eq!(rig.parent(rig.upper), Some(rig.three), "Three at {share}");
        rig.undo();
    }
}

/// An empty sublayer takes an object over its middle and shows the box; over its edges the object lands beside it, in
/// the layer that holds it.
#[test]
fn an_object_row_dropped_on_an_empty_sublayer_goes_into_it_over_its_middle() {
    let mut rig = Rig::new();
    let middle = rig.at("Sub", 0.5);
    let mark = rig.drop_row("Lower", middle);
    assert!(boxes(mark, middle), "{mark:?}");
    assert_eq!(rig.parent(rig.lower), Some(rig.sub));
    rig.undo();
    for (share, order) in [(0.1, [rig.lower, rig.sub, rig.upper]), (0.9, [rig.sub, rig.lower, rig.upper])] {
        let to = rig.at("Sub", share);
        let mark = rig.drop_row("Lower", to);
        assert!(matches!(mark, Some(DropMark::Line { .. })), "Sub at {share}: {mark:?}");
        assert_eq!(rig.inside(rig.one), order, "Sub at {share}");
        rig.undo();
    }
}

/// Below the last row of a layer an object stays in that layer, at the left end of the row too, and does not go into the
/// layer under it.
#[test]
fn an_object_row_dropped_below_the_last_row_of_a_layer_stays_in_it() {
    let mut rig = Rig::new();
    let row = rig.panel.rect_role("Lower", Role::TREE_ITEM);
    for x in [row.left() + 2.0, row.center().x] {
        let mark = rig.drop_row("Upper", Pos2::new(x, row.bottom() - 2.0));
        assert!(matches!(mark, Some(DropMark::Line { .. })), "{mark:?}");
        assert_eq!(rig.inside(rig.one), [rig.sub, rig.lower, rig.upper]);
        assert!(rig.inside(rig.base).is_empty());
        rig.undo();
    }
}

/// The lower edge of an open, populated layer shows a line above its first child and inserts the art there.
#[test]
fn an_object_row_dropped_on_an_open_layers_lower_edge_goes_above_its_first_child() {
    let mut rig = Rig::new();
    let (layer, first) = (rig.panel.rect_role("One", Role::TREE_ITEM), rig.panel.rect_role("Sub", Role::TREE_ITEM));
    let mark = rig.drop_row("Lower", rig.at("One", 0.9));
    assert!(
        matches!(mark, Some(DropMark::Line { from, to, .. })
            if from.y > layer.center().y && to.y > layer.center().y && from.y < first.center().y && to.y < first.center().y),
        "the line is between the layer and its first child: {mark:?}"
    );
    assert_eq!(rig.parent(rig.lower), Some(rig.one));
    assert_eq!(rig.inside(rig.one), [rig.lower, rig.sub, rig.upper]);
}

/// A guide is listed before the layer's art: a drop at the lower edge enters the layer rather than moving beside it.
#[test]
fn an_object_row_dropped_on_a_guide_first_layers_lower_edge_goes_inside() {
    let mut rig = Rig::with(|app, three| {
        run(app, "guide.add", json!({"vertical": false, "pos": 40, "layer": three.0}));
    });
    let (layer, guide) = (rig.panel.rect_role("Three", Role::TREE_ITEM), rig.panel.rect_role("<Horizontal Guide>", Role::TREE_ITEM));
    let before = rig.steps();
    let original = rig.inside(rig.three);
    let mark = rig.drop_row("Upper", rig.at("Three", 0.9));
    assert!(
        matches!(mark, Some(DropMark::Line { from, to, .. })
            if from.y > layer.center().y && to.y > layer.center().y && from.y < guide.center().y && to.y < guide.center().y),
        "the line is between the layer and its guide: {mark:?}"
    );
    assert_eq!(rig.parent(rig.upper), Some(rig.three));
    let art: Vec<NodeId> = {
        let app = rig.panel.app();
        let doc = &app.session.active().unwrap().doc;
        let children = doc.node(rig.three).unwrap().children().unwrap();
        children.iter().rev().filter(|node| !node.is_ruler_guide()).map(|node| node.id).collect()
    };
    assert_eq!(art, [rig.upper]);
    assert_eq!(rig.inside(rig.three).len(), original.len() + 1);
    assert_eq!(rig.panel.app().session.active().unwrap().doc.ruler_guides()[0].layer, Some(rig.three));
    assert_eq!(rig.steps(), before + 1);
    rig.undo();
    assert_eq!(rig.parent(rig.upper), Some(rig.one));
    assert_eq!(rig.inside(rig.three), original);
}

/// In the empty space under the list an object goes into the bottom layer, an empty one here, and a dragged layer goes
/// below it.
#[test]
fn rows_dropped_under_the_list_go_into_or_below_the_bottom_layer() {
    let mut rig = Rig::new();
    let row = rig.panel.rect_role("Base", Role::TREE_ITEM);
    let under = Pos2::new(row.center().x, row.bottom() + row.height());
    let mark = rig.drop_row("Upper", under);
    assert!(matches!(mark, Some(DropMark::Into(_))), "{mark:?}");
    assert_eq!(rig.parent(rig.upper), Some(rig.base));
    rig.undo();
    let mark = rig.drop_row("Three", under);
    assert!(matches!(mark, Some(DropMark::Line { .. })), "{mark:?}");
    assert_eq!(rig.panel.app().session.active().unwrap().doc.layers[0].id, rig.three, "the bottom layer now");
}

/// Under a populated bottom layer, the insertion line places the art after its last visible child.
#[test]
fn an_object_row_dropped_under_a_populated_bottom_layer_goes_below_its_last_child() {
    let mut rig = Rig::with(|app, _| {
        let doc = &app.session.active().unwrap().doc;
        let base = doc.layers[0].id;
        let lower = doc.layers[1].children().unwrap().iter().find(|n| n.name.as_deref() == Some("Lower")).unwrap().id;
        run(app, "layer.move", json!({"ids": [lower.0], "target": base.0, "place": "inside"}));
        expand(app, &json!({})).unwrap();
    });
    let last = rig.panel.rect_role("Lower", Role::TREE_ITEM);
    let under = Pos2::new(last.center().x, last.bottom() + last.height());
    let mark = rig.drop_row("Upper", under);
    assert!(
        matches!(mark, Some(DropMark::Line { from, to, .. }) if from.y > last.center().y && to.y > last.center().y),
        "the line is below the last child: {mark:?}"
    );
    assert_eq!(rig.parent(rig.upper), Some(rig.base));
    assert_eq!(rig.inside(rig.base), [rig.lower, rig.upper]);
}

/// The stacking keys move a focused object row within its own layer. At the edge of the layer they do nothing and add no
/// undo step.
#[test]
fn stacking_keys_on_an_object_row_keep_it_in_its_layer() {
    type Order = fn(&Rig) -> [NodeId; 3];
    let start: Order = |rig| [rig.sub, rig.upper, rig.lower];
    let keys: [(&str, Key, Modifiers, Order, usize); _] = [
        ("Upper", Key::OpenBracket, Modifiers::COMMAND, |rig| [rig.sub, rig.lower, rig.upper], 1),
        ("Lower", Key::CloseBracket, ALL_THE_WAY, |rig| [rig.lower, rig.sub, rig.upper], 1),
        ("Lower", Key::OpenBracket, Modifiers::COMMAND, start, 0),
        ("Lower", Key::OpenBracket, ALL_THE_WAY, start, 0),
    ];
    for (row, key, mods, order, steps) in keys {
        let mut rig = Rig::new();
        let at = rig.at(row, 0.5);
        rig.panel.click_at(at);
        let before = rig.steps();
        rig.panel.key(key, mods);
        assert_eq!(rig.inside(rig.one), order(&rig), "{row} with {key:?} and {mods:?}");
        assert_eq!(rig.steps(), before + steps, "{row} with {key:?} and {mods:?}");
    }
}

/// The keys that Bring to Front and Send to Back have beside the bracket.
const ALL_THE_WAY: Modifiers = Modifiers { alt: false, ctrl: false, shift: true, mac_cmd: false, command: true };

/// In a group the stacking keys move an object row among the group's own rows only.
#[test]
fn stacking_keys_on_a_row_in_a_group_keep_it_in_the_group() {
    for (row, steps) in [("Lower", 1), ("Upper", 0)] {
        let mut rig = Rig::with(|app, _| {
            let rows = ["Upper", "Lower"].map(|name| object_in_one(app, name).0);
            run(app, "select.set", json!({"ids": rows}));
            run(app, "object.group", json!({}));
            expand(app, &json!({})).unwrap();
        });
        let group = rig.parent(rig.upper).unwrap();
        assert_eq!(rig.parent(group), Some(rig.one));
        let at = rig.at(row, 0.5);
        rig.panel.click_at(at);
        let before = rig.steps();
        rig.panel.key(Key::CloseBracket, ALL_THE_WAY);
        let order = if steps == 1 { [rig.lower, rig.upper] } else { [rig.upper, rig.lower] };
        assert_eq!(rig.inside(group), order, "{row}");
        assert_eq!(rig.steps(), before + steps, "{row}");
    }
}

/// Rows that are selected in two layers do not move with the stacking keys.
#[test]
fn stacking_keys_leave_rows_of_two_layers_where_they_are() {
    let mut rig = Rig::with(|app, _| {
        let (lower, sub) = (object_in_one(app, "Lower"), object_in_one(app, "Sub"));
        let over = made(&run(app, "shape.rectangle", json!({"x": 110, "y": 20, "width": 30, "height": 30})));
        run(app, "layer.move", json!({"ids": [lower.0, over.0], "target": sub.0, "place": "inside"}));
        expand(app, &json!({})).unwrap();
    });
    let inside = rig.inside(rig.sub);
    assert_eq!(inside[1..], [rig.lower], "under the other rectangle");
    let (upper, lower) = (rig.at("Upper", 0.5), rig.at("Lower", 0.5));
    rig.panel.click_at(upper);
    rig.panel.click_at_with(lower, Modifiers::COMMAND);
    assert_eq!(rig.panel.app().session.active().unwrap().layer_rows.len(), 2);
    let before = rig.steps();
    rig.panel.key(Key::CloseBracket, ALL_THE_WAY);
    assert_eq!(rig.inside(rig.one), [rig.sub, rig.upper]);
    assert_eq!(rig.inside(rig.sub), inside);
    assert_eq!(rig.steps(), before);
}

/// The top object under a layer's ruler guides is at the front already: Bring to Front makes no undo step.
#[test]
fn stacking_keys_on_the_top_object_under_a_ruler_guide_do_nothing() {
    let mut rig = Rig::with(|app, _| {
        let (lower, sub) = (object_in_one(app, "Lower"), object_in_one(app, "Sub"));
        run(app, "layer.move", json!({"ids": [lower.0], "target": sub.0, "place": "above"}));
        let one = app.session.active().unwrap().doc.layers[1].id;
        run(app, "guide.add", json!({"layer": one.0, "vertical": true, "pos": 120}));
        expand(app, &json!({})).unwrap();
    });
    let order = rig.inside(rig.one);
    assert_eq!(order[1..], [rig.lower, rig.sub, rig.upper], "the guide is over the art");
    let at = rig.at("Lower", 0.5);
    rig.panel.click_at(at);
    let before = rig.steps();
    for mods in [Modifiers::COMMAND, ALL_THE_WAY] {
        rig.panel.key(Key::CloseBracket, mods);
        assert_eq!(rig.inside(rig.one), order, "{mods:?}");
        assert_eq!(rig.steps(), before, "{mods:?}");
    }
}

/// A dragged layer lands beside a top-level layer over its edges, with a line, and inside an empty one over its middle.
#[test]
fn a_layer_row_lands_beside_an_empty_layer_over_its_edges_and_inside_over_its_middle() {
    let mut rig = Rig::new();
    let top = |rig: &Rig| -> Vec<NodeId> { rig.panel.app().session.active().unwrap().doc.layers.iter().rev().map(|l| l.id).collect() };
    for (share, order) in [(0.1, [rig.base, rig.three, rig.two, rig.one]), (0.9, [rig.three, rig.base, rig.two, rig.one])] {
        let to = rig.at("Three", share);
        let mark = rig.drop_row("Base", to);
        assert!(matches!(mark, Some(DropMark::Line { .. })), "Three at {share}: {mark:?}");
        assert_eq!(top(&rig), order, "Three at {share}");
        rig.undo();
    }
    let middle = rig.at("Three", 0.5);
    let mark = rig.drop_row("Base", middle);
    assert!(boxes(mark, middle), "{mark:?}");
    assert_eq!(rig.parent(rig.base), Some(rig.three));
}

/// A layer dragged with one of its own objects also highlighted moves as the layer alone: over the upper edge of a
/// top-level layer it lands above it, with a line, and is not nested.
#[test]
fn a_layer_row_dragged_with_its_own_object_lands_beside_a_top_level_layer() {
    let mut rig = Rig::with(|app, _| {
        let doc = &app.session.active().unwrap().doc;
        let one = doc.layers[1].id;
        let upper = doc.layers[1].children().unwrap().iter().find(|n| n.name.as_deref() == Some("Upper")).unwrap().id;
        run(app, "layer.highlight", json!({"ids": [one.0, upper.0], "mode": "set"}));
    });
    let top = |rig: &Rig| -> Vec<NodeId> { rig.panel.app().session.active().unwrap().doc.layers.iter().rev().map(|l| l.id).collect() };
    let mark = rig.drop_row("One", rig.at("Three", 0.1));
    assert!(matches!(mark, Some(DropMark::Line { .. })), "{mark:?}");
    assert_eq!(top(&rig), [rig.one, rig.three, rig.two, rig.base]);
    assert_eq!(rig.parent(rig.upper), Some(rig.one), "the object moves with its layer");
}

/// A layer and an unrelated object are independent roots: both go inside a top-level destination at its edge.
#[test]
fn a_layer_row_dragged_with_an_unrelated_object_goes_into_the_top_level_layer() {
    let mut rig = Rig::with(|app, _| {
        let doc = &app.session.active().unwrap().doc;
        let two = doc.layers[2].id;
        let upper = doc.layers[1].children().unwrap().iter().find(|n| n.name.as_deref() == Some("Upper")).unwrap().id;
        run(app, "layer.highlight", json!({"ids": [two.0, upper.0], "mode": "set"}));
    });
    let edge = rig.at("Three", 0.1);
    let mark = rig.drop_row("Two", edge);
    assert!(boxes(mark, edge), "{mark:?}");
    assert_eq!(rig.parent(rig.two), Some(rig.three), "the independent layer goes inside");
    assert_eq!(rig.parent(rig.upper), Some(rig.three), "the unrelated object goes inside too");
    assert_eq!(rig.inside(rig.three), [rig.two, rig.upper]);
}

/// A locked empty layer shows no mark over any part of its row, and a release there moves nothing.
#[test]
fn an_object_row_held_over_a_locked_empty_layer_shows_no_mark() {
    let mut rig = Rig::with(|app, three| {
        run(app, "layer.setProps", json!({"ids": [three.0], "locked": true}));
    });
    let before = rig.steps();
    for share in [0.1, 0.5, 0.9] {
        let to = rig.at("Three", share);
        assert!(rig.drop_row("Upper", to).is_none(), "Three at {share}");
        assert_eq!(rig.inside(rig.one), [rig.sub, rig.upper, rig.lower], "Three at {share}");
    }
    assert_eq!(rig.steps(), before);
}

/// A ruler guide's row dropped over an edge of an empty layer moves the guide to that layer.
#[test]
fn a_guide_row_dropped_on_an_empty_layer_goes_into_it() {
    let mut rig = Rig::with(|app, _| {
        let one = app.session.active().unwrap().doc.layers[1].id;
        run(app, "guide.add", json!({"vertical": false, "pos": 40, "layer": one.0}));
    });
    let guide_layer = |rig: &Rig| rig.panel.app().session.active().unwrap().doc.ruler_guides()[0].layer;
    assert_eq!(guide_layer(&rig), Some(rig.one));
    let to = rig.at("Three", 0.1);
    let mark = rig.drop_row("<Horizontal Guide>", to);
    assert!(boxes(mark, to), "{mark:?}");
    assert_eq!(guide_layer(&rig), Some(rig.three));
}

/// A ruler guide's row dropped beside the sublayer "Sub", over either edge of its row, goes to "One", the layer the line
/// is in, not into "Sub"; over Sub's middle it goes into Sub.
#[test]
fn a_guide_row_dropped_beside_a_sublayer_goes_to_its_parent_layer() {
    let mut rig = Rig::with(|app, three| {
        run(app, "guide.add", json!({"vertical": false, "pos": 40, "layer": three.0}));
    });
    let guide_layer = |rig: &Rig| rig.panel.app().session.active().unwrap().doc.ruler_guides()[0].layer;
    for share in [0.1, 0.9] {
        let to = rig.at("Sub", share);
        let mark = rig.drop_row("<Horizontal Guide>", to);
        assert!(matches!(mark, Some(DropMark::Line { .. })), "Sub at {share}: {mark:?}");
        assert_eq!(guide_layer(&rig), Some(rig.one), "Sub at {share}");
        rig.undo();
        assert_eq!(guide_layer(&rig), Some(rig.three), "one Undo takes it back from Sub at {share}");
    }
    let middle = rig.at("Sub", 0.5);
    let mark = rig.drop_row("<Horizontal Guide>", middle);
    assert!(boxes(mark, middle), "{mark:?}");
    assert_eq!(guide_layer(&rig), Some(rig.sub));
}

/// In isolation mode a row dropped over an edge of the isolated layer's row goes on top in that layer: nothing lies
/// beside the isolated art.
#[test]
fn a_row_dropped_on_the_edge_of_the_isolated_layer_stays_in_it() {
    for (name, sublayer) in [("Lower", false), ("Sub", true)] {
        let mut rig = Rig::with(|app, _| {
            let one = app.session.active().unwrap().doc.layers[1].clone();
            if sublayer {
                // Under the objects, so a move to the top shows.
                let sub = one.children().unwrap().last().unwrap().id;
                run(app, "layer.move", json!({"ids": [sub.0], "target": one.children().unwrap()[0].id.0, "place": "below"}));
            }
            run(app, "object.isolate", json!({"id": one.id.0}));
        });
        assert!(!rig.panel.shows("Three"), "only the isolated layer is listed");
        let moved = if sublayer { rig.sub } else { rig.lower };
        assert_ne!(rig.inside(rig.one)[0], moved);
        let edge = rig.at("One", 0.1);
        let mark = rig.drop_row(name, edge);
        assert!(boxes(mark, edge), "{name}: {mark:?}");
        assert_eq!(rig.inside(rig.one)[0], moved, "{name} is on top");
    }
}

/// With a search on, an object still goes into the top-level layer under the pointer.
#[test]
fn an_object_row_dropped_in_a_searched_list_goes_into_the_layer_under_the_pointer() {
    let mut rig = Rig::with(|app, three| {
        run(app, "layer.setCurrent", json!({"id": three.0}));
        let art = made(&run(app, "shape.rectangle", json!({"x": 100, "y": 20, "width": 30, "height": 30})));
        run(app, "layer.setProps", json!({"ids": [art.0], "name": "Super"}));
        app.ui.layers_ui.filter.name = "per".into();
    });
    assert!(!rig.panel.shows("Two"), "the search left the empty layer out");
    let to = rig.at("Three", 0.1);
    let mark = rig.drop_row("Upper", to);
    assert!(boxes(mark, to), "{mark:?}");
    assert_eq!(rig.parent(rig.upper), Some(rig.three));
}
