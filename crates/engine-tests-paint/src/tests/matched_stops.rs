//! `paint.editGradient` with `stop` on two gradients that differ: which of their stops go together with `matching`, and the
//! stops that an edit adds, copies, removes and recolors in each.

use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_color::{Color, FreeformPoint, GradientKind, Paint};
use vectorcraft_doc::{Document, Node, NodeKind, TextObject};

use crate::*;

/// Where the two gradients of a test are.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    /// The fills of two rectangles.
    Fills,
    /// The strokes of two rectangles.
    Strokes,
    /// Two runs of point type, all of its characters selected with the Type tool.
    Characters,
    /// Two runs of a selected type object.
    WholeType,
    /// Two frames of threaded text, all of it selected with the Type tool.
    Story,
    /// The type paths of two area type objects.
    TypePaths,
}

const PLACES: [Place; 6] = [Place::Fills, Place::Strokes, Place::Characters, Place::WholeType, Place::Story, Place::TypePaths];

/// The color and the place (%) of each stop of a gradient.
type Ramp = Vec<(String, f64)>;

fn ramp<const N: usize>(stops: [(&str, f64); N]) -> Ramp {
    stops.map(|(hex, percent)| (hex.to_owned(), percent)).to_vec()
}

fn ramp_of(paint: &Paint) -> Ramp {
    let Paint::Gradient(g) = paint else { panic!("not a gradient: {paint:?}") };
    g.gradient.stops.iter().map(|stop| (stop.color.to_hex(), (f64::from(stop.offset) * 100.0).round())).collect()
}

fn grays() -> Ramp {
    ramp([("#ffffff", 0.0), ("#808080", 40.0), ("#404040", 60.0), ("#000000", 100.0)])
}

/// [`grays`] after a move of the second stop past the third one.
fn grays_with_a_passed_stop() -> Ramp {
    ramp([("#ffffff", 0.0), ("#404040", 60.0), ("#808080", 70.0), ("#000000", 100.0)])
}

fn colors() -> Ramp {
    ramp([("#ff0000", 0.0), ("#00ff00", 40.0), ("#0000ff", 90.0), ("#ffff00", 100.0)])
}

/// [`colors`] with the second stop where the tests move one to.
fn colors_at_70() -> Ramp {
    ramp([("#ff0000", 0.0), ("#00ff00", 70.0), ("#0000ff", 90.0), ("#ffff00", 100.0)])
}

/// A gradient with fewer stops than [`grays`].
fn short() -> Ramp {
    ramp([("#ff0000", 0.0), ("#ffff00", 100.0)])
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn text(node: &Node) -> &TextObject {
    match &node.kind {
        NodeKind::Text(text) => text,
        other => panic!("not type: {other:?}"),
    }
}

/// A document with two gradients at a [`Place`].
struct Two {
    s: Session,
    place: Place,
    /// The objects that hold the gradients, or the one that holds both.
    ids: Vec<NodeId>,
}

impl Two {
    /// The gradients `ramps`, both selected.
    fn new(place: Place, ramps: [Ramp; 2]) -> Self {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 800, "height": 600}));
        let rectangle = |x: f64| ("shape.rectangle", json!({"x": x, "y": 20, "width": 100, "height": 50}));
        let frame = |x: f64, text: &str| ("text.create", json!({"x": x, "y": 20, "area": {"width": 100, "height": 40}, "text": text}));
        let objects = match place {
            Place::Fills | Place::Strokes => vec![rectangle(20.0), rectangle(320.0)],
            Place::Characters | Place::WholeType => vec![("text.create", json!({"x": 20, "y": 100, "text": "AABB"}))],
            Place::Story => vec![frame(20.0, &"First frame ".repeat(20)), rectangle(320.0)],
            Place::TypePaths => vec![frame(20.0, "Hi"), frame(320.0, "Hi")],
        };
        let ids: Vec<NodeId> = objects.into_iter().map(|(id, params)| NodeId(run(&mut s, id, params)["id"].as_u64().unwrap())).collect();
        if place == Place::Story {
            run(&mut s, "select.set", json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()}));
            run(&mut s, "text.thread.create", json!({}));
        }
        let mut two = Self { s, place, ids };
        for (i, stops) in ramps.iter().enumerate() {
            two.select(Some(i));
            let stops: Vec<Value> = stops.iter().map(|(color, percent)| json!({"color": color, "offset": percent / 100.0})).collect();
            two.edit(json!({"kind": "linear", "stops": stops}));
        }
        two.select(None);
        assert_eq!(two.ramps(), ramps, "{place:?} at the start");
        two
    }

    /// [`grays`] and [`colors`] after a move of the second stop, which passes its neighbor in the first gradient alone: the
    /// third stop of the first gradient goes with the second one of the other.
    fn with_a_passed_stop(place: Place) -> Self {
        let mut two = Self::new(place, [grays(), colors()]);
        two.edit_stop(json!({"index": 1, "offset": 0.7, "matching": true}));
        assert_eq!(two.ramps(), [grays_with_a_passed_stop(), colors_at_70()], "{place:?} after the move");
        two
    }

    /// Select what holds gradient `one`, or what holds both.
    fn select(&mut self, one: Option<usize>) {
        let all: Vec<u64> = self.ids.iter().map(|id| id.0).collect();
        let ids = one.and_then(|i| all.get(i)).filter(|_| all.len() > 1).map_or_else(|| all.clone(), |id| vec![*id]);
        let s = &mut self.s;
        s.select_tool("selection", ViewInfo::default()).unwrap();
        run(s, if self.place == Place::TypePaths { "select.typePath" } else { "select.set" }, json!({"ids": ids}));
        let (from, to) = match (self.place, one) {
            (Place::Characters | Place::WholeType, Some(i)) => (2 * i, 2 * i + 2),
            (Place::Characters, None) => (0, 4),
            (Place::Story, None) => (0, 1),
            _ => return,
        };
        s.select_tool("type", ViewInfo::default()).unwrap();
        s.set_tool_option("textSelection", &json!({"editing": ids[0], "anchor": from, "caret": to}));
        if self.place == Place::Story {
            s.set_tool_option("selectAll", &json!({"story": ids, "editing": ids[0]}));
        }
    }

    fn edit(&mut self, mut params: Value) {
        params["stroke"] = json!(self.place == Place::Strokes);
        run(&mut self.s, "paint.editGradient", params);
    }

    fn edit_stop(&mut self, stop: Value) {
        self.edit(json!({"stop": stop}));
    }

    /// Put a solid color ahead of both gradients, on an object of its own or on the first character, and select it with them.
    fn put_a_solid_color_first(&mut self) {
        let solid = "#123456";
        match self.place {
            Place::Fills | Place::Strokes => {
                let id = run(&mut self.s, "shape.rectangle", json!({"x": 620, "y": 20, "width": 100, "height": 50}))["id"].as_u64().unwrap();
                for command in ["paint.setFill", "paint.setStroke"] {
                    run(&mut self.s, command, json!({"ids": [id], "color": solid}));
                }
                self.ids.insert(0, NodeId(id));
            }
            Place::TypePaths => {
                let area = json!({"width": 100, "height": 40});
                let id = run(&mut self.s, "text.create", json!({"x": 620, "y": 20, "area": area, "text": "Hi"}))["id"].as_u64().unwrap();
                run(&mut self.s, "paint.setFill", json!({"ids": [id], "typePaths": true, "color": solid}));
                self.ids.insert(0, NodeId(id));
            }
            Place::Characters | Place::WholeType | Place::Story => {
                run(&mut self.s, "text.setRangeStyle", json!({"id": self.ids[0].0, "start": 0, "end": 1, "fill": solid}));
            }
        }
        self.select(None);
    }

    /// [`Self::with_a_passed_stop`] with a contour gradient ahead of the two, all selected. The Selection tool's Fill proxy
    /// shows that one, and the Gradient tool's proxy and bar show the next.
    fn with_contour_first(place: Place) -> Self {
        let mut two = Self::with_a_passed_stop(place);
        let (command, params) = if place == Place::TypePaths {
            ("text.create", json!({"x": 620, "y": 20, "area": {"width": 100, "height": 40}, "text": "Hi"}))
        } else {
            ("shape.rectangle", json!({"x": 620, "y": 20, "width": 100, "height": 50}))
        };
        let id = run(&mut two.s, command, params)["id"].as_u64().unwrap();
        two.ids.insert(0, NodeId(id));
        two.select(Some(0));
        let stops: Vec<Value> = grays().iter().map(|(color, percent)| json!({"color": color, "offset": percent / 100.0})).collect();
        two.edit(json!({"kind": "contour", "stops": stops}));
        two.select(None);
        two
    }

    /// The paints of the object `id`. Type has one for each of its runs.
    fn paints(&self, id: NodeId) -> Vec<Paint> {
        let node = self.s.doc().unwrap().doc.node(id).unwrap();
        match self.place {
            Place::Fills => vec![node.appearance.fill_paint()],
            Place::Strokes => vec![node.appearance.stroke_paint()],
            Place::Characters | Place::WholeType | Place::Story => text(node).runs.iter().map(|run| run.style.fill.clone()).collect(),
            Place::TypePaths => vec![text(node).type_path_appearance().unwrap().fill_paint()],
        }
    }

    /// The freeform gradients in order, or the ones with editable stops.
    fn gradients(&self, freeform: bool) -> Vec<Paint> {
        let is_one = |paint: &Paint| matches!(paint, Paint::Gradient(g) if (g.gradient.kind == GradientKind::Freeform) == freeform);
        // The characters of a frame have one gradient.
        let most = if self.place == Place::Story { 1 } else { usize::MAX };
        self.ids.iter().flat_map(|id| self.paints(*id).into_iter().filter(is_one).take(most)).collect()
    }

    /// The gradients with editable stops, in order.
    fn ramps(&self) -> Vec<Ramp> {
        self.gradients(false).iter().map(ramp_of).collect()
    }

    /// The indices of the stops of the color `hex` in each gradient.
    fn stops_of(&self, hex: &str) -> Vec<Vec<usize>> {
        let indices = |ramp: Ramp| -> Vec<usize> { ramp.iter().enumerate().filter(|(_, (color, _))| color == hex).map(|(i, _)| i).collect() };
        self.ramps().into_iter().map(indices).collect()
    }

    /// How many steps there are to undo and to redo.
    fn steps(&self) -> (usize, usize) {
        let history = &self.s.doc().unwrap().history;
        (history.undo.len(), history.redo.len())
    }
}

/// A stop passes its neighbor in the first gradient alone: the stop that goes with it in the second one passes none, is at
/// the new place already, or does not exist. A color for the moved stop or for its neighbor then goes to the stop of the
/// second gradient that went with it before the move.
#[test]
fn stops_that_go_together_still_do_after_a_move_past_a_neighbor() {
    let in_both = [
        ramp([("#ffffff", 0.0), ("#00aa00", 60.0), ("#aa0000", 70.0), ("#000000", 100.0)]),
        ramp([("#ff0000", 0.0), ("#aa0000", 70.0), ("#00aa00", 90.0), ("#ffff00", 100.0)]),
    ];
    let in_the_first =
        [ramp([("#ffffff", 0.0), ("#aa0000", 10.0), ("#00aa00", 40.0), ("#000000", 100.0)]), ramp([("#ff0000", 0.0), ("#00aa00", 100.0)])];
    // The second gradient, the stop to move and its new offset, the indices of that stop and its neighbor after the move,
    // and the stops when the moved one is red and its neighbor is green.
    let cases = [(colors(), 1, 0.7, [2, 1], &in_both), (colors_at_70(), 1, 0.7, [2, 1], &in_both), (short(), 2, 0.1, [1, 2], &in_the_first)];
    for place in PLACES {
        for (second, index, offset, [moved, neighbor], want) in &cases {
            let what = format!("{place:?}, stop {index} to {offset} beside {second:?}");
            let mut two = Two::new(place, [grays(), second.clone()]);
            let (start, steps) = (two.ramps(), two.steps().0);
            two.edit_stop(json!({"index": index, "offset": offset, "matching": true}));
            let after = two.ramps();
            assert_ne!(after, start, "{what}");
            assert_eq!(two.steps().0, steps + 1, "{what}: one step for both");
            run(&mut two.s, "edit.undo", json!({}));
            assert_eq!(two.ramps(), start, "{what}: undone");
            run(&mut two.s, "edit.redo", json!({}));
            assert_eq!(two.ramps(), after, "{what}: redone");
            two.select(Some(1));
            two.select(None);
            two.edit_stop(json!({"index": moved, "color": "#aa0000", "matching": true}));
            two.edit_stop(json!({"index": neighbor, "color": "#00aa00", "matching": true}));
            assert_eq!(two.ramps(), **want, "{what}");
        }
    }
}

/// The selection begins inside a run whose stop is at the new place already, so the move leaves that run's paint as it is.
/// Later colors still go to the stops that were moved together, and not to the characters ahead of the selection.
#[test]
fn a_move_pairs_the_stops_of_a_run_that_is_selected_in_part() {
    let mut two = Two::new(Place::Characters, [colors_at_70(), grays()]);
    let id = two.ids[0].0;
    two.s.set_tool_option("textSelection", &json!({"editing": id, "anchor": 1, "caret": 4}));
    two.edit_stop(json!({"index": 1, "offset": 0.7, "matching": true}));
    assert_eq!(two.ramps(), [colors_at_70(), grays_with_a_passed_stop()], "the paint ahead of the selection and in it is one run");
    two.edit_stop(json!({"index": 1, "color": "#aa0000", "matching": true}));
    two.edit_stop(json!({"index": 2, "color": "#00aa00", "matching": true}));
    assert_eq!(two.stops_of("#aa0000"), [vec![], vec![1], vec![2]], "the moved stops");
    assert_eq!(two.stops_of("#00aa00"), [vec![], vec![2], vec![1]], "their neighbors");
}

/// Undo of a move also takes back which stops go together.
#[test]
fn an_undone_move_leaves_the_stops_together_as_they_were() {
    let mut two = Two::with_a_passed_stop(Place::Fills);
    run(&mut two.s, "edit.undo", json!({}));
    two.edit_stop(json!({"index": 1, "color": "#aa0000", "matching": true}));
    assert_eq!(two.stops_of("#aa0000"), [[1], [1]]);
}

/// A stop of one of the two gradients then moves together with one of a third gradient, which the index counts in. With the
/// two selected again, their stops still go together as before.
#[test]
fn an_edit_with_another_gradient_leaves_the_stops_together_as_they_were() {
    let mut two = Two::with_a_passed_stop(Place::Fills);
    let other = run(&mut two.s, "shape.rectangle", json!({"x": 620, "y": 20, "width": 100, "height": 50}))["id"].as_u64().unwrap();
    let stops = json!([0.0, 0.2, 0.4, 1.0].map(|offset| json!({"color": "#123456", "offset": offset})));
    run(&mut two.s, "paint.setFill", json!({"ids": [other], "gradient": {"kind": "linear", "stops": stops}}));
    run(&mut two.s, "select.set", json!({"ids": [other, two.ids[0].0]}));
    two.edit_stop(json!({"index": 3, "offset": 0.95, "matching": true}));
    assert_eq!(two.ramps()[0][3], ("#000000".to_owned(), 95.0), "the move changes the first of the two");
    two.select(None);
    two.edit_stop(json!({"index": 2, "color": "#aa0000", "matching": true}));
    assert_eq!(two.stops_of("#aa0000"), [[2], [1]]);
}

/// Both fills of two objects are edited, and then the fills of one object change places. An edit of the top fills changes the
/// stop at the same index in both, since no edit has changed these two fills together.
#[test]
fn a_reordered_fill_goes_with_the_fill_in_the_same_place() {
    let mut two = Two::new(Place::Fills, [grays(), colors()]);
    run(&mut two.s, "appearance.addFill", json!({}));
    for row in [2, 0] {
        two.edit(json!({"item": row, "stop": {"index": 1, "offset": 0.7, "matching": true}}));
    }
    run(&mut two.s, "appearance.moveItem", json!({"ids": [two.ids[1].0], "from": 0, "to": 2}));
    assert_eq!(two.ramps(), [grays_with_a_passed_stop(), colors_at_70()], "the top fills");
    two.edit(json!({"item": 2, "stop": {"index": 1, "color": "#aa0000", "matching": true}}));
    assert_eq!(two.stops_of("#aa0000"), [[1], [1]]);
}

/// Both fills of two objects are edited, and then the fills of the second object change places. An edit of the bottom fills
/// now changes the fill of the second object that was on top. With that fill on top again, the stops of the top fills go
/// together as before.
#[test]
fn fills_that_change_places_and_back_keep_their_stops_together() {
    let mut two = Two::new(Place::Fills, [grays(), colors()]);
    run(&mut two.s, "appearance.addFill", json!({}));
    for row in [2, 0] {
        two.edit(json!({"item": row, "stop": {"index": 1, "offset": 0.7, "matching": true}}));
    }
    let second = json!([two.ids[1].0]);
    run(&mut two.s, "appearance.moveItem", json!({"ids": second, "from": 2, "to": 0}));
    two.edit(json!({"item": 0, "stop": {"index": 0, "offset": 0.05, "matching": true}}));
    run(&mut two.s, "appearance.moveItem", json!({"ids": second, "from": 0, "to": 2}));
    assert_eq!(two.ramps()[1][0], ("#ff0000".to_owned(), 5.0), "the edit of the bottom fills changed the fill that is on top again");
    two.edit(json!({"item": 2, "stop": {"index": 2, "color": "#aa0000", "matching": true}}));
    assert_eq!(two.stops_of("#aa0000"), [[2], [1]]);
}

/// The fill of the first object is duplicated, the copy on top of it loses a stop, and an edit changes the copy together with
/// the fill of the second object. Without the copy, the stops of the first two fills go together as before.
#[test]
fn an_edit_with_a_copied_fill_that_lost_a_stop_leaves_the_stops_together_as_they_were() {
    let mut two = Two::with_a_passed_stop(Place::Fills);
    let first = json!([two.ids[0].0]);
    run(&mut two.s, "appearance.duplicateItem", json!({"ids": first, "index": 0}));
    two.edit(json!({"ids": first, "stop": {"action": "remove", "index": 2}}));
    two.edit_stop(json!({"index": 0, "offset": 0.05, "matching": true}));
    let copy = ramp([("#ffffff", 5.0), ("#404040", 60.0), ("#000000", 100.0)]);
    let second = ramp([("#ff0000", 5.0), ("#00ff00", 70.0), ("#0000ff", 90.0), ("#ffff00", 100.0)]);
    assert_eq!(two.ramps(), [copy, second], "the copy and the fill of the second object");
    run(&mut two.s, "appearance.removeItem", json!({"ids": first, "index": 1}));
    assert_eq!(two.ramps()[0], grays_with_a_passed_stop(), "the first fill is on top again");
    two.edit_stop(json!({"index": 2, "color": "#aa0000", "matching": true}));
    assert_eq!(two.stops_of("#aa0000"), [[2], [1]]);
}

/// Without `matching` an index counts in each gradient. With it, an index counts in the gradient of the first object in
/// `ids`, else in the one that the proxy shows.
#[test]
fn an_index_counts_in_each_gradient_or_in_the_first_one() {
    for (matching, order, want) in [(false, [0, 1], [[2], [2]]), (true, [0, 1], [[2], [1]]), (true, [1, 0], [[1], [2]])] {
        for named in [false, true] {
            let mut two = Two::with_a_passed_stop(Place::Fills);
            let ids = json!(order.map(|i: usize| two.ids[i].0));
            let mut params = json!({"stop": {"index": 2, "color": "#aa0000", "matching": matching}});
            if named {
                run(&mut two.s, "select.none", json!({}));
                params["ids"] = ids;
            } else {
                run(&mut two.s, "select.set", json!({"ids": ids}));
            }
            two.edit(params);
            assert_eq!(two.stops_of("#aa0000"), want, "matching: {matching}, objects {order:?}, in `ids`: {named}");
        }
    }
}

/// A solid color comes before the gradients. The index counts in the first gradient after it, also when `ids` gives the
/// objects.
#[test]
fn an_index_counts_in_the_first_gradient_after_a_solid_color() {
    for place in PLACES {
        let mut two = Two::with_a_passed_stop(place);
        two.put_a_solid_color_first();
        two.edit_stop(json!({"index": 2, "color": "#aa0000", "matching": true}));
        assert_eq!(two.stops_of("#aa0000"), [[2], [1]], "{place:?}");
        if matches!(place, Place::Fills | Place::Strokes) {
            let ids: Vec<u64> = two.ids.iter().map(|id| id.0).collect();
            run(&mut two.s, "select.none", json!({}));
            two.edit(json!({"ids": ids, "stop": {"index": 1, "color": "#00aa00", "matching": true}}));
            assert_eq!(two.stops_of("#00aa00"), [[1], [2]], "{place:?} in `ids`");
        }
    }
}

/// The Gradient tool shows a bar on the first linear gradient when a contour gradient comes before it. When a freeform
/// gradient comes first, the tool shows the points of that one, and the index counts in the first gradient with stops.
#[test]
fn an_index_counts_in_the_first_linear_gradient_with_the_gradient_tool() {
    for kinds in [["contour", "freeform"], ["freeform", "contour"]] {
        let mut two = Two::with_a_passed_stop(Place::Fills);
        let mut ids: Vec<u64> = two.ids.iter().map(|id| id.0).collect();
        for (at, kind) in [0, 3].into_iter().zip(kinds) {
            let id = run(&mut two.s, "shape.rectangle", json!({"x": 620, "y": 20, "width": 100, "height": 50}))["id"].as_u64().unwrap();
            let stops = json!([{"color": "#112233", "offset": 0}, {"color": "#445566", "offset": 1}]);
            run(&mut two.s, "paint.setFill", json!({"ids": [id], "gradient": {"kind": kind, "stops": stops}}));
            ids.insert(at, id);
        }
        run(&mut two.s, "select.set", json!({"ids": ids}));
        two.s.select_tool("gradient", ViewInfo::default()).unwrap();
        two.edit_stop(json!({"index": 2, "color": "#aa0000", "matching": true, "skipFreeform": true}));
        assert_eq!(two.stops_of("#aa0000"), [[2], [1]], "{kinds:?} around the two");
    }
}

/// A contour gradient comes before a linear one with the same stops. The index counts in the one that the tool shows, and a
/// saved step keeps its place: the step of the Gradient tool still finds its stop when the contour gradient has fewer stops.
#[test]
fn an_index_counts_in_the_shown_one_of_two_equal_gradients() {
    for (command, params) in matched_color_commands() {
        for (tool, count_in) in [("selection", 0), ("gradient", 1)] {
            let case = format!("{command} with the {tool} tool");
            let mut two = Two::new(Place::Fills, [grays(), grays()]);
            let contour = two.ids[0].0;
            run(&mut two.s, "paint.editGradient", json!({"ids": [contour], "stroke": false, "kind": "contour"}));
            two.s.select_tool(tool, ViewInfo::default()).unwrap();
            let start = two.s.journal.len();
            run(&mut two.s, command, params.clone());
            assert_eq!(two.stops_of("#aa0000"), [[2], [2]], "{case}");
            let action = two.s.journal_for_action(start);
            let [(id, saved)] = action.as_slice() else { panic!("{case}: {action:?}") };
            assert_eq!(saved["countIn"], count_in, "{case}");
            if tool == "gradient" {
                run(&mut two.s, "edit.undo", json!({}));
                let fewer = json!([{"color": "#ffffff", "offset": 0}, {"color": "#000000", "offset": 1}]);
                run(&mut two.s, "paint.editGradient", json!({"ids": [contour], "stroke": false, "stops": fewer}));
                two.s.replay(id, saved).unwrap();
                assert_eq!(two.stops_of("#aa0000"), [vec![], vec![2]], "{case}: replay");
            }
        }
    }
}

/// Each action edits the stop of each gradient that goes with the given one, in one undo step for both. The stops that one
/// edit adds or copies go together afterward.
#[test]
fn an_action_edits_the_stops_that_go_together_in_one_step() {
    let cases = [
        (
            json!({"action": "add", "offset": 0.75}),
            [
                ramp([("#ffffff", 0.0), ("#404040", 60.0), ("#808080", 70.0), ("#6b6b6b", 75.0), ("#000000", 100.0)]),
                ramp([("#ff0000", 0.0), ("#00ff00", 70.0), ("#00bf40", 75.0), ("#0000ff", 90.0), ("#ffff00", 100.0)]),
            ],
        ),
        (
            json!({"action": "copy", "index": 2, "offset": 0.8}),
            [
                ramp([("#ffffff", 0.0), ("#404040", 60.0), ("#808080", 70.0), ("#808080", 80.0), ("#000000", 100.0)]),
                ramp([("#ff0000", 0.0), ("#00ff00", 70.0), ("#00ff00", 80.0), ("#0000ff", 90.0), ("#ffff00", 100.0)]),
            ],
        ),
        (
            json!({"action": "remove", "index": 2}),
            [ramp([("#ffffff", 0.0), ("#404040", 60.0), ("#000000", 100.0)]), ramp([("#ff0000", 0.0), ("#0000ff", 90.0), ("#ffff00", 100.0)])],
        ),
        (
            json!({"action": "swapColors", "index": 0, "with": 2}),
            [
                ramp([("#808080", 0.0), ("#404040", 60.0), ("#ffffff", 70.0), ("#000000", 100.0)]),
                ramp([("#00ff00", 0.0), ("#ff0000", 70.0), ("#0000ff", 90.0), ("#ffff00", 100.0)]),
            ],
        ),
        (
            json!({"index": 2, "recolor": "invert"}),
            [
                ramp([("#ffffff", 0.0), ("#404040", 60.0), ("#7f7f7f", 70.0), ("#000000", 100.0)]),
                ramp([("#ff0000", 0.0), ("#ff00ff", 70.0), ("#0000ff", 90.0), ("#ffff00", 100.0)]),
            ],
        ),
        (
            json!({"index": 2, "recolor": "complement"}),
            [
                ramp([("#ffffff", 0.0), ("#404040", 60.0), ("#808080", 70.0), ("#000000", 100.0)]),
                ramp([("#ff0000", 0.0), ("#ff00ff", 70.0), ("#0000ff", 90.0), ("#ffff00", 100.0)]),
            ],
        ),
    ];
    for place in PLACES {
        for (stop, want) in &cases {
            let what = format!("{place:?}: {stop}");
            let mut two = Two::with_a_passed_stop(place);
            let (before, steps) = (two.ramps(), two.steps().0);
            let mut matching = stop.clone();
            matching["matching"] = json!(true);
            two.edit_stop(matching);
            assert_eq!(two.ramps(), *want, "{what}");
            assert_eq!(two.steps().0, steps + 1, "{what}: one step for both");
            run(&mut two.s, "edit.undo", json!({}));
            assert_eq!(two.ramps(), before, "{what}: undone");
            run(&mut two.s, "edit.redo", json!({}));
            assert_eq!(two.ramps(), *want, "{what}: redone");
            if matches!(stop["action"].as_str(), Some("add" | "copy")) {
                two.select(None);
                two.edit_stop(json!({"index": 3, "color": "#aa0000", "matching": true}));
                assert_eq!(two.stops_of("#aa0000"), [[3], [2]], "{what}: a color for the new stops");
            }
        }
    }
}

/// A gradient with two stops keeps both when another one loses a stop, and a later color for a stop that goes with neither
/// of them leaves it alone.
#[test]
fn a_gradient_with_two_stops_keeps_them_when_another_loses_one() {
    for place in PLACES {
        let mut two = Two::new(place, [grays(), short()]);
        let steps = two.steps().0;
        two.edit_stop(json!({"action": "remove", "index": 1, "matching": true}));
        assert_eq!(two.ramps(), [ramp([("#ffffff", 0.0), ("#404040", 60.0), ("#000000", 100.0)]), short()], "{place:?}");
        assert_eq!(two.steps().0, steps + 1, "{place:?}: one step");
        two.edit_stop(json!({"index": 1, "color": "#aa0000", "matching": true}));
        two.edit_stop(json!({"index": 0, "color": "#00aa00", "matching": true}));
        assert_eq!(two.stops_of("#aa0000"), [vec![1], vec![]], "{place:?}: no stop of the other gradient");
        assert_eq!(two.stops_of("#00aa00"), [[0], [0]], "{place:?}: the first stops");
    }
}

/// An unmatched end stop stays unmatched when the selection also includes art without editable stops.
#[test]
fn art_without_stops_keeps_an_unmatched_end_stop_unmatched() {
    for place in PLACES {
        for extra in ["none", "solid", "freeform"] {
            if (extra == "solid" && place == Place::Story) || (extra == "freeform" && matches!(place, Place::Characters | Place::Story)) {
                continue;
            }
            let three = ramp([("#ffffff", 0.0), ("#808080", 40.0), ("#000000", 100.0)]);
            let mut two = Two::new(place, [three, short()]);
            if extra == "solid" && place == Place::Characters {
                two.put_a_solid_color_first();
                // The removal selects just the two gradients. The recolor includes the solid character too.
                two.s.set_tool_option("textSelection", &json!({"editing": two.ids[0].0, "anchor": 1, "caret": 4}));
            }
            two.edit_stop(json!({"index": 1, "action": "remove", "matching": true, "skipFreeform": true}));
            assert_eq!(two.ramps(), [ramp([("#ffffff", 0.0), ("#000000", 100.0)]), short()], "{place:?}, {extra}: after removal");

            if extra == "solid" && place != Place::Characters {
                two.put_a_solid_color_first();
            } else if extra == "freeform" {
                let (command, params) = match place {
                    Place::WholeType => ("text.create", json!({"x": 620, "y": 100, "text": "Hi"})),
                    Place::TypePaths => ("text.create", json!({"x": 620, "y": 20, "area": {"width": 100, "height": 40}, "text": "Hi"})),
                    _ => ("shape.rectangle", json!({"x": 620, "y": 20, "width": 100, "height": 50})),
                };
                let id = run(&mut two.s, command, params)["id"].as_u64().unwrap();
                let index = two.ids.len();
                two.ids.push(NodeId(id));
                // Whole type is selected as an object, without a character range.
                if place != Place::WholeType {
                    two.select(Some(index));
                }
                two.edit(json!({"kind": "freeform"}));
            }
            two.select(None);
            two.edit_stop(json!({"index": 1, "color": "#aa0000", "matching": true, "skipFreeform": true}));
            assert_eq!(two.ramps(), [ramp([("#ffffff", 0.0), ("#aa0000", 100.0)]), short()], "{place:?}, {extra}: after recolor");
        }
    }
}

/// An edit that changes no stop keeps the document, the step to redo and the gradient for new art.
#[test]
fn an_edit_that_changes_no_stop_makes_no_undo_step() {
    let even = || ramp([("#808080", 0.0), ("#808080", 100.0)]);
    let mut two = Two::new(Place::Fills, [even(), even()]);
    run(&mut two.s, "object.move", json!({"dx": 5, "dy": 0}));
    run(&mut two.s, "edit.undo", json!({}));
    let (before, steps, paint) = (two.s.doc().unwrap().doc.clone(), two.steps(), two.s.paint.clone());
    assert_eq!(steps.1, 1, "the move is left to redo");
    for stop in [
        json!({"action": "remove", "index": 1}),
        json!({"action": "remove", "index": 5}),
        json!({"action": "copy", "index": 5, "offset": 0.5}),
        json!({"action": "swapColors", "index": 0, "with": 1}),
        json!({"action": "swapColors", "index": 0, "with": 5}),
        json!({"index": 0, "recolor": "complement"}),
        json!({"index": 5, "recolor": "invert"}),
    ] {
        for matching in [false, true] {
            let mut stop = stop.clone();
            stop["matching"] = json!(matching);
            let what = stop.to_string();
            two.edit_stop(stop);
            assert_eq!(two.s.doc().unwrap().doc, before, "{what}");
            assert_eq!(two.steps(), steps, "{what}");
            assert_eq!(two.s.paint, paint, "{what}: the paint for new art");
        }
    }
}

/// An action refuses a field that is missing, has the wrong value or belongs to another action, and then changes neither the
/// art nor the gradient for new art.
#[test]
fn an_action_refuses_the_fields_it_does_not_take() {
    let mut two = Two::new(Place::Fills, [grays(), colors()]);
    let (before, steps, paint) = (two.s.doc().unwrap().doc.clone(), two.steps(), two.s.paint.clone());
    for (stop, error) in [
        (json!({"action": null, "index": 0, "color": "#ff0000"}), "`stop.action` must be a string"),
        (json!({"action": "Add", "offset": 0.5}), "`stop.action` must be edit|add|copy|remove|swapColors, got Add"),
        (json!({"action": "add"}), "`action` add needs offset"),
        (json!({"action": "add", "offset": "0.5"}), "`stop.offset` must be a finite number"),
        (json!({"action": "add", "offset": 1.5}), "`stop.offset` must be between 0 and 1"),
        (json!({"action": "add", "offset": 0.5, "index": 1}), "`stop.index` cannot be combined with `action` add"),
        (json!({"action": "add", "offset": 0.5, "midpoint": 0.5}), "`stop.midpoint` cannot be combined with `action` add"),
        (json!({"action": "add", "offset": 0.5, "opacity": 101}), "`stop.opacity` must be between 0 and 100"),
        (json!({"action": "copy", "index": 0}), "`action` copy needs offset"),
        (json!({"action": "copy", "offset": 0.5}), "`stop.index` must be a whole number"),
        (json!({"action": "copy", "index": 0, "offset": 0.5, "color": "#ff0000"}), "`stop.color` cannot be combined with `action` copy"),
        (json!({"action": "remove"}), "`stop.index` must be a whole number"),
        (json!({"action": "remove", "index": -1}), "`stop.index` must be a whole number"),
        (json!({"action": "remove", "index": 0.5}), "`stop.index` must be a whole number"),
        (json!({"action": "remove", "index": 0, "offset": 0.5}), "`stop.offset` cannot be combined with `action` remove"),
        (json!({"action": "swapColors", "index": 0}), "`stop.with` must be a whole number"),
        (json!({"action": "swapColors", "index": 0, "with": "1"}), "`stop.with` must be a whole number"),
        (json!({"action": "swapColors", "index": 1, "with": 1}), "`stop.with` must be another stop than `stop.index`"),
        (json!({"index": 0, "with": 1, "color": "#ff0000"}), "`stop.with` cannot be combined with `action` edit"),
        (json!({"index": 0, "recolor": null}), "`stop.recolor` must be invert|complement"),
        (json!({"index": 0, "recolor": "darker"}), "`stop.recolor` must be invert|complement"),
        (json!({"index": 0, "recolor": "invert", "color": "#ff0000"}), "`stop.recolor` cannot be combined with color"),
        (json!({"index": 0, "color": "#ff0000", "matching": 1}), "`stop.matching` must be a bool"),
        (json!({"index": 0, "color": "#ff0000", "skipFreeform": "yes"}), "`stop.skipFreeform` must be a bool"),
        (json!({"index": 0, "color": "#ff0000", "recolorFreeform": 1}), "`stop.recolorFreeform` must be a bool"),
        (
            json!({"index": 0, "color": "#ff0000", "skipFreeform": true, "recolorFreeform": true}),
            "`stop.recolorFreeform` cannot be combined with skipFreeform",
        ),
    ] {
        let got = two.s.execute("paint.editGradient", &json!({"stroke": false, "stop": stop})).unwrap_err().to_string();
        assert!(got.contains(error), "{stop}: {got}");
        assert_eq!(two.s.doc().unwrap().doc, before, "{stop}");
        assert_eq!(two.steps(), steps, "{stop}");
        assert_eq!(two.s.paint, paint, "{stop}: the paint for new art");
    }
}

/// An action is refused for freeform art, whose points have a command of their own. With `skipFreeform` it leaves that art
/// out and edits the rest.
#[test]
fn an_action_leaves_out_freeform_art_only_with_skip_freeform() {
    for stop in [
        json!({"action": "add", "offset": 0.5}),
        json!({"action": "copy", "index": 0, "offset": 0.5}),
        json!({"action": "remove", "index": 1}),
        json!({"action": "swapColors", "index": 0, "with": 1}),
        json!({"index": 0, "recolor": "invert"}),
    ] {
        let mut two = Two::new(Place::Fills, [grays(), colors()]);
        two.select(Some(1));
        two.edit(json!({"kind": "freeform"}));
        two.select(None);
        let before = two.s.doc().unwrap().doc.clone();
        let error = two.s.execute("paint.editGradient", &json!({"stroke": false, "stop": stop})).unwrap_err().to_string();
        assert!(error.contains("paint.freeform.setPoint"), "{stop}: {error}");
        assert_eq!(two.s.doc().unwrap().doc, before, "{stop}");
        let mut skipping = stop.clone();
        skipping["skipFreeform"] = json!(true);
        two.edit_stop(skipping);
        let fill = |doc: &Document, i: usize| doc.node(two.ids[i]).unwrap().appearance.fill_paint();
        let after = &two.s.doc().unwrap().doc;
        assert_ne!(fill(after, 0), fill(&before, 0), "{stop}: the linear gradient");
        assert_eq!(fill(after, 1), fill(&before, 1), "{stop}: the freeform gradient");
    }
}

/// The stored points of a freeform gradient.
fn points_of(paint: &Paint) -> &[FreeformPoint] {
    let Paint::Gradient(g) = paint else { panic!("not a gradient: {paint:?}") };
    &g.freeform.as_ref().unwrap().points
}

/// The place and the color of each point of a freeform gradient.
fn colored_points(paint: &Paint) -> Vec<(Point, String)> {
    points_of(paint).iter().map(|point| (point.at, point.color.to_hex())).collect()
}

/// With `recolorFreeform`, an action edits the stops of freeform art too: each point takes the color of the stop at its index
/// and stays in its place.
#[test]
fn an_action_edits_the_stops_of_freeform_art_with_recolor_freeform() {
    let mut two = Two::new(Place::Fills, [grays(), colors()]);
    two.select(Some(1));
    two.edit(json!({"kind": "freeform"}));
    two.select(None);
    let (before, steps) = (colored_points(&two.gradients(true)[0]), two.steps().0);
    two.edit_stop(json!({"action": "swapColors", "index": 0, "with": 1, "recolorFreeform": true}));
    let mut want = before.clone();
    (want[0].1, want[1].1) = (before[1].1.clone(), before[0].1.clone());
    assert_ne!(want, before, "the two points have different colors");
    assert_eq!(colored_points(&two.gradients(true)[0]), want, "the freeform gradient");
    let swapped = ramp([("#808080", 0.0), ("#ffffff", 40.0), ("#404040", 60.0), ("#000000", 100.0)]);
    assert_eq!(two.ramps(), [swapped], "the linear gradient");
    assert_eq!(two.steps().0, steps + 1, "one step for both");
}

/// An edit of one stop of freeform art leaves the other points as they are, in the color models that they have, and a mode
/// converts the edited point alone. A color sampled into a stop does the same.
#[test]
fn an_edit_of_one_stop_of_freeform_art_keeps_the_color_models_of_its_points() {
    use vectorcraft_color::cms::Model;
    let mut two = Two::new(Place::Fills, [grays(), colors()]);
    two.select(Some(1));
    two.edit(json!({"kind": "freeform"}));
    two.select(None);
    let paints = |two: &Two| -> Vec<(Color, f32)> { points_of(&two.gradients(true)[0]).iter().map(|point| (point.color, point.opacity)).collect() };
    let before = paints(&two);
    assert!(before.len() > 2 && before.iter().all(|(color, _)| color.model() == Model::Rgb), "{before:?}");

    two.edit_stop(json!({"index": 1, "colorMode": "cmyk", "recolorFreeform": true}));
    let converted = paints(&two);
    assert_eq!(converted[1].0.model(), Model::Cmyk, "the edited point");
    for (i, (now, was)) in converted.iter().zip(&before).enumerate().filter(|(i, _)| *i != 1) {
        assert_eq!(now, was, "point {i} beside the converted one");
    }

    two.select(Some(1));
    run(&mut two.s, "paint.sampleColor", json!({"color": "#aa0000", "stop": 0, "stroke": false}));
    let sampled = paints(&two);
    assert_eq!(sampled[0].0.to_hex(), "#aa0000");
    assert_eq!(sampled[1..], converted[1..], "the points behind the sampled one");
}

/// A stop or a diamond that a drag on the Gradient tool's bar leaves at its place edits neither gradient, since the same edit
/// would move the stop or the midpoint of the other one there. The drag makes no undo step and selects the stop.
#[test]
fn a_drag_on_the_bar_that_moves_nothing_edits_neither_gradient() {
    use vectorcraft_tools::{Overlay, PointerEvent, PointerKind};
    let view = ViewInfo::default();
    for real_time in [true, false] {
        let mut two = Two::new(Place::Fills, [short(), ramp([("#ff0000", 10.0), ("#ffff00", 90.0)])]);
        two.s.prefs.real_time_drawing = real_time;
        let first = two.ids[0].0;
        run(&mut two.s, "paint.editGradient", json!({"ids": [first], "stroke": false, "stop": {"index": 0, "midpoint": 0.13}}));
        two.s.select_tool("gradient", view).unwrap();
        let chips: Vec<Point> =
            two.s.overlays(view).into_iter().filter_map(|o| if let Overlay::Swatch { p, .. } = o { Some(p) } else { None }).collect();
        let [start, end] = chips[..] else { panic!("the bar shows the two stops of the first gradient: {chips:?}") };
        // The diamonds are on the other side of the bar.
        let diamond = Point::new(start.x + 0.13 * (end.x - start.x), start.y - 17.0);
        let before = (two.gradients(false), two.steps());
        for (what, at, drags, selected) in [
            ("the first stop", start, vec![-15.0], Some(0)),
            ("the last stop", end, vec![15.0], Some(1)),
            ("the first stop, away and back", start, vec![30.0, -15.0], Some(0)),
            ("the last stop, away and back", end, vec![-30.0, 15.0], Some(1)),
            ("the diamond", diamond, vec![-8.0], None),
            ("the diamond, away and back", diamond, vec![30.0, -8.0], None),
        ] {
            let case = format!("{what}, real-time drawing: {real_time}");
            let (moves, last) = (drags.iter().map(|dx| (PointerKind::Drag, *dx)), *drags.last().unwrap());
            for (kind, dx) in [(PointerKind::Down, 0.0)].into_iter().chain(moves).chain([(PointerKind::Up, last)]) {
                two.s.pointer(&PointerEvent::new(kind, at.x + dx, at.y), view).unwrap();
            }
            assert_eq!((two.gradients(false), two.steps()), before, "{case}");
            if selected.is_some() {
                assert_eq!(two.s.selected_stop(), selected, "{case}");
            }
        }
        // A drag that moves the stop edits both.
        for (kind, dx) in [(PointerKind::Down, 0.0), (PointerKind::Drag, 30.0), (PointerKind::Up, 30.0)] {
            two.s.pointer(&PointerEvent::new(kind, start.x + dx, start.y), view).unwrap();
        }
        let moved = ramp([("#ff0000", 30.0), ("#ffff00", 100.0)]);
        assert_eq!(two.ramps(), [moved, ramp([("#ff0000", 30.0), ("#ffff00", 90.0)])], "real-time drawing: {real_time}");
    }
}

/// A freeform point has a color and no swatch link. With `recolorFreeform`, a global swatch for a stop of freeform art is
/// refused, and then the linear gradient beside it does not change either. A swatch that is not global gives its color to both.
#[test]
fn a_global_swatch_is_refused_for_a_stop_of_freeform_art() {
    let mut two = Two::new(Place::Fills, [grays(), colors()]);
    for (name, global) in [("Linked", true), ("Unlinked", false)] {
        run(&mut two.s, "swatch.new", json!({"name": name, "color": "#aa0000", "global": global}));
    }
    two.select(Some(1));
    two.edit(json!({"kind": "freeform"}));
    two.select(None);
    let (doc, steps, before) = (two.s.doc().unwrap().doc.clone(), two.steps(), colored_points(&two.gradients(true)[0]));
    let edit = |swatch: &str| json!({"stroke": false, "stop": {"index": 1, "swatch": swatch, "recolorFreeform": true}});
    let error = two.s.execute("paint.editGradient", &edit("Linked")).unwrap_err().to_string();
    assert!(error.contains("`stop.swatch`"), "{error}");
    assert_eq!(two.s.doc().unwrap().doc, doc);
    assert_eq!(two.steps(), steps);

    run(&mut two.s, "paint.editGradient", edit("Unlinked"));
    let mut want = before;
    want[1].1 = "#aa0000".to_owned();
    assert_eq!(colored_points(&two.gradients(true)[0]), want, "the freeform gradient");
    assert_eq!(two.stops_of("#aa0000"), [[1]], "the linear gradient");
}

/// Freeform points have no midpoints. With `recolorFreeform`, a midpoint leaves freeform art as it is: the edit makes no undo
/// step, and the art stays linked to its gradient swatch. A new color for a point removes that link.
#[test]
fn a_midpoint_for_freeform_art_keeps_its_gradient_swatch() {
    let mut two = Two::new(Place::Fills, [grays(), colors()]);
    // A mix of these opacities with a fraction of 1 rounds to another one than 0.1.
    let stops = json!([{"color": "#ff0000", "offset": 0}, {"color": "#0000ff", "offset": 1, "opacity": 0.1}]);
    run(&mut two.s, "swatch.new", json!({"name": "Ramp", "gradient": {"kind": "freeform", "stops": stops}}));
    two.select(Some(1));
    run(&mut two.s, "paint.setFill", json!({"swatch": "Ramp"}));
    // This places the points on the art.
    two.edit(json!({"mode": "lines"}));
    let link = |two: &Two| {
        let Paint::Gradient(g) = two.gradients(true).remove(0) else { panic!("the fill must be a gradient") };
        g.swatch
    };
    assert_eq!(link(&two).as_deref(), Some("Ramp"));
    let (doc, steps, before) = (two.s.doc().unwrap().doc.clone(), two.steps(), colored_points(&two.gradients(true)[0]));
    two.edit_stop(json!({"index": 0, "midpoint": 0.3, "recolorFreeform": true}));
    assert_eq!(two.s.doc().unwrap().doc, doc);
    assert_eq!(two.steps(), steps);

    two.edit_stop(json!({"index": 0, "color": "#00aa00", "recolorFreeform": true}));
    let mut want = before;
    want[0].1 = "#00aa00".to_owned();
    assert_eq!(colored_points(&two.gradients(true)[0]), want);
    assert_eq!(link(&two), None);
}

/// An edit of a freeform point is refused when a solid color is selected with the freeform gradients. With `skipMissing`
/// it changes that point in each gradient and leaves the solid color as it is, and the first gradient that it changes
/// becomes the last one used.
#[test]
fn a_freeform_point_edit_leaves_out_solid_colors_only_with_skip_missing() {
    for place in PLACES {
        let edit_point = |two: &mut Two, mut params: Value| {
            params["index"] = json!(0);
            params["stroke"] = json!(place == Place::Strokes);
            two.s.execute("paint.freeform.setPoint", &params).map_err(|e| e.to_string())
        };
        let mut two = Two::new(place, [grays(), colors()]);
        two.edit(json!({"kind": "freeform"}));
        for (i, color) in ["#808080", "#a0c0e0"].into_iter().enumerate() {
            two.select(Some(i));
            edit_point(&mut two, json!({"color": color})).unwrap();
        }
        two.put_a_solid_color_first();
        let (solid, last_solid) = (two.paints(two.ids[0])[0].clone(), Color::rgb8(1, 2, 3));
        two.s.last_solid = last_solid;

        let (doc, steps) = (two.s.doc().unwrap().doc.clone(), two.steps());
        for params in [json!({"opacity": 0.5}), json!({"color": "#ff0000"}), json!({"recolor": "invert", "skipMissing": false})] {
            let what = format!("{place:?}, {params}");
            let error = edit_point(&mut two, params).unwrap_err();
            assert!(error.contains("not a freeform gradient"), "{what}: {error}");
            assert_eq!(two.s.doc().unwrap().doc, doc, "{what}");
            assert_eq!(two.steps(), steps, "{what}");
        }

        // The color of the point in each gradient after the edit, and the first gradient that the edit changes. A gray is
        // its own complement.
        for (mut params, want, changed) in [
            (json!({"recolor": "complement"}), ["#808080", "#e0c0a0"], 1),
            (json!({"recolor": "invert"}), ["#7f7f7f", "#1f3f5f"], 0),
            (json!({"color": "#1f3f5f"}), ["#1f3f5f", "#1f3f5f"], 0),
        ] {
            let what = format!("{place:?}, {params}");
            params["skipMissing"] = json!(true);
            let undo = two.steps().0;
            edit_point(&mut two, params).unwrap();
            let gradients = two.gradients(true);
            assert_eq!(gradients.iter().map(|paint| points_of(paint)[0].color.to_hex()).collect::<Vec<_>>(), want, "{what}");
            assert_eq!(two.paints(two.ids[0])[0], solid, "{what}");
            assert_eq!(Paint::Gradient(Box::new(two.s.last_gradient.clone())), gradients[changed], "{what}: the last gradient used");
            assert_eq!(two.s.last_solid, last_solid, "{what}: the last color used");
            assert_eq!(two.steps().0, undo + 1, "{what}: one step");
        }
    }
}

/// With `skipMissing` an edit of a freeform point also leaves out gradients with fewer points, as one undo step. Without
/// it, the edit is refused. It is also refused for a point that none of the gradients has, and for a value of the option
/// that is not a boolean.
#[test]
fn a_freeform_point_edit_leaves_out_gradients_with_fewer_points_only_with_skip_missing() {
    for place in PLACES {
        let stroke = place == Place::Strokes;
        let mut two = Two::new(place, [grays(), colors()]);
        two.edit(json!({"kind": "freeform"}));
        for i in [0, 1] {
            two.select(Some(i));
            run(&mut two.s, "paint.freeform.setPoint", json!({"stroke": stroke, "index": 0, "color": "#808080"}));
        }
        // The second gradient, which is still selected, gets fewer points than the first.
        let last = points_of(&two.gradients(true)[0]).len() - 1;
        while points_of(&two.gradients(true)[1]).len() > last {
            run(&mut two.s, "paint.freeform.deletePoint", json!({"stroke": stroke, "index": 0}));
        }
        two.select(None);

        let (doc, steps, before) = (two.s.doc().unwrap().doc.clone(), two.steps(), two.gradients(true));
        let edit = |index: usize| json!({"stroke": stroke, "index": index, "color": "#ff0000"});
        let skipping = |index: usize, skip: Value| {
            let mut params = edit(index);
            params["skipMissing"] = skip;
            params
        };
        for (params, want) in [
            (edit(last), format!("no point {last} ")),
            (skipping(last + 1, json!(true)), format!("no point {} ", last + 1)),
            (skipping(last, json!("yes")), "`skipMissing` must be true or false".to_owned()),
            (skipping(last, Value::Null), "`skipMissing` must be true or false".to_owned()),
        ] {
            let error = two.s.execute("paint.freeform.setPoint", &params).unwrap_err().to_string();
            assert!(error.contains(&want), "{place:?}, {params}: {error}");
            assert_eq!(two.s.doc().unwrap().doc, doc, "{place:?}, {params}");
            assert_eq!(two.steps(), steps, "{place:?}, {params}");
        }

        run(&mut two.s, "paint.freeform.setPoint", skipping(last, json!(true)));
        let after = two.gradients(true);
        let mut want = points_of(&before[0]).to_vec();
        want[last].color = Color::rgb8(255, 0, 0);
        assert_eq!(points_of(&after[0]), want, "{place:?}: the gradient with the point");
        assert_eq!(after[1], before[1], "{place:?}: the gradient without it");
        assert_eq!(two.steps().0, steps.0 + 1, "{place:?}: one step");
        assert_eq!(Paint::Gradient(Box::new(two.s.last_gradient.clone())), after[0], "{place:?}: the last gradient used");
        run(&mut two.s, "edit.undo", json!({}));
        assert_eq!(two.gradients(true), before, "{place:?}: undone");
    }
}

/// Each preview of an edit starts from the gradients that the first one found: however often it runs, the art and the
/// gradient for new art show one edit. A cancel puts both back, and a commit makes one undo step.
#[test]
fn repeated_previews_of_an_action_edit_the_stops_once() {
    let five = |hex: &str| ramp([("#ffffff", 0.0), ("#808080", 40.0), (hex, 50.0), ("#404040", 60.0), ("#000000", 100.0)]);
    let cases = [
        (json!({"action": "add", "offset": 0.5}), five("#606060")),
        (json!({"action": "copy", "index": 0, "offset": 0.5}), five("#ffffff")),
        (json!({"action": "remove", "index": 1}), ramp([("#ffffff", 0.0), ("#404040", 60.0), ("#000000", 100.0)])),
        (json!({"action": "swapColors", "index": 0, "with": 1}), ramp([("#808080", 0.0), ("#ffffff", 40.0), ("#404040", 60.0), ("#000000", 100.0)])),
        (json!({"index": 0, "recolor": "invert"}), ramp([("#000000", 0.0), ("#808080", 40.0), ("#404040", 60.0), ("#000000", 100.0)])),
    ];
    for selected in [true, false] {
        for (stop, want) in &cases {
            let what = format!("{stop}, art selected: {selected}");
            let mut two = Two::new(Place::Fills, [grays(), grays()]);
            if !selected {
                run(&mut two.s, "select.none", json!({}));
            }
            let mut matching = stop.clone();
            matching["matching"] = json!(true);
            let params = json!({"stroke": false, "stop": matching});
            let steps = two.steps().0;
            let shown = |two: &Two| (two.ramps(), ramp_of(&two.s.paint.fill));
            let start = (vec![grays(), grays()], grays());
            let edited = (if selected { vec![want.clone(), want.clone()] } else { vec![grays(), grays()] }, want.clone());
            assert_eq!(shown(&two), start, "{what}");
            for commit in [false, true] {
                two.s.begin_interaction("Gradient").unwrap();
                for _ in 0..2 {
                    two.s.preview("paint.editGradient", &params).unwrap();
                    assert_eq!(shown(&two), edited, "{what}");
                }
                if commit {
                    two.s.commit_interaction().unwrap();
                    assert_eq!(shown(&two), edited, "{what}, committed");
                } else {
                    two.s.cancel_interaction().unwrap();
                    assert_eq!(shown(&two), start, "{what}, canceled");
                }
            }
            if selected {
                assert_eq!(two.steps().0, steps + 1, "{what}: one step");
            }
        }
    }
}

/// A color sampled for a stop goes to the stop of each selected gradient that goes with it.
#[test]
fn a_color_sampled_for_a_stop_goes_to_the_stops_that_go_together() {
    for place in PLACES {
        let mut two = Two::with_a_passed_stop(place);
        run(&mut two.s, "paint.sampleColor", json!({"color": "#aa0000", "stop": 2, "stroke": place == Place::Strokes}));
        assert_eq!(two.stops_of("#aa0000"), [[2], [1]], "{place:?}");
    }
}

/// A color sampled into a stop of a freeform gradient changes one point of it. Another freeform gradient changes at the point
/// with the same index, and a linear one at the stop with that index. A solid color stays as it is.
#[test]
fn a_color_sampled_into_a_freeform_stop_changes_one_stop_of_each_gradient() {
    let even = |hex: &str| ramp([(hex, 0.0), (hex, 100.0)]);
    let recolored = |paint: &Paint| {
        let mut points = colored_points(paint);
        points[1].1 = "#aa0000".to_owned();
        points
    };
    for place in PLACES {
        let stroke = place == Place::Strokes;
        for second in [Some(GradientKind::Linear), Some(GradientKind::Freeform), None] {
            let what = format!("{place:?}, the other paint: {second:?}");
            let mut two = Two::new(place, [even("#808080"), even("#336699")]);
            if second.is_none() {
                two.select(Some(1));
                run(&mut two.s, if stroke { "paint.setStroke" } else { "paint.setFill" }, json!({"color": "#123456"}));
            }
            two.select(if second == Some(GradientKind::Freeform) { None } else { Some(0) });
            two.edit(json!({"kind": "freeform"}));
            two.select(None);
            let paints = |two: &Two| (two.paints(two.ids[0]).remove(0), two.paints(two.ids[two.ids.len() - 1]).pop().unwrap());
            let ((source, other), steps) = (paints(&two), two.steps().0);

            run(&mut two.s, "paint.sampleColor", json!({"color": "#aa0000", "stop": 1, "stroke": stroke}));
            let (source_after, other_after) = paints(&two);
            assert_eq!(colored_points(&source_after), recolored(&source), "{what}");
            match second {
                Some(GradientKind::Freeform) => assert_eq!(colored_points(&other_after), recolored(&other), "{what}"),
                Some(_) => assert_eq!(ramp_of(&other_after), ramp([("#336699", 0.0), ("#aa0000", 100.0)]), "{what}"),
                None => assert_eq!(other_after, other, "{what}"),
            }
            assert_eq!(two.steps().0, steps + 1, "{what}: one step");
        }
    }
}

/// Two stops stand for the point of a freeform gradient that has only one. A color sampled into its first stop goes to the first
/// point of each freeform gradient, and a sample into a second stop is refused, also when another gradient has more points.
#[test]
fn a_sample_into_a_freeform_gradient_counts_its_points() {
    let mut two = Two::new(Place::Fills, [grays(), colors()]);
    two.edit(json!({"kind": "freeform"}));
    two.select(Some(0));
    while points_of(&two.gradients(true)[0]).len() > 1 {
        run(&mut two.s, "paint.freeform.deletePoint", json!({"stroke": false, "index": 0}));
    }
    two.select(None);
    let before: Vec<_> = two.gradients(true).iter().map(colored_points).collect();
    assert!(before[1].len() > 1, "the second gradient has more points: {before:?}");
    let (doc, steps) = (two.s.doc().unwrap().doc.clone(), two.steps());
    let sample = |stop: usize| json!({"color": "#aa0000", "stop": stop, "stroke": false});
    let error = two.s.execute("paint.sampleColor", &sample(1)).unwrap_err().to_string();
    assert!(error.contains("no stop 1 "), "{error}");
    assert_eq!(two.s.doc().unwrap().doc, doc);
    assert_eq!(two.steps(), steps);

    run(&mut two.s, "paint.sampleColor", sample(0));
    let mut want = before;
    for points in &mut want {
        points[0].1 = "#aa0000".to_owned();
    }
    assert_eq!(two.gradients(true).iter().map(colored_points).collect::<Vec<_>>(), want);
}

/// The two commands that recolor the third stop of a gradient and the stops that go with it.
fn matched_color_commands() -> [(&'static str, Value); 2] {
    [
        ("paint.editGradient", json!({"stroke": false, "stop": {"index": 2, "matching": true, "color": "#aa0000"}})),
        ("paint.sampleColor", json!({"stop": 2, "color": "#aa0000"})),
    ]
}

/// A recorded step recolors the same stops with another tool active, which shows another one of the gradients. So does the
/// gradient edit of type paths whose frames are then selected as objects.
#[test]
fn saved_stop_colors_keep_the_counted_gradient() {
    for place in [Place::Fills, Place::TypePaths] {
        for (command, params) in matched_color_commands() {
            for (record, play, count_in, partner) in [("gradient", "selection", 1, 1_usize), ("selection", "gradient", 0, 2)] {
                let case = format!("{place:?}, {command}, recorded with {record}");
                let mut two = Two::with_contour_first(place);
                let expected = [[2], [2], [partner]];
                two.s.select_tool(record, ViewInfo::default()).unwrap();
                let start = two.s.journal.len();
                run(&mut two.s, command, params.clone());
                assert_eq!(two.stops_of("#aa0000"), expected, "{case}");
                let action = two.s.journal_for_action(start);
                assert_eq!(action.len(), 1, "{case}");
                let (id, saved) = &action[0];
                assert_eq!(id, command);
                assert_eq!(saved["countIn"], count_in, "{case}");
                run(&mut two.s, "edit.undo", json!({}));
                assert_eq!(two.stops_of("#aa0000"), [Vec::<usize>::new(), vec![], vec![]], "{case}: undo");
                two.select(None);
                two.s.select_tool(play, ViewInfo::default()).unwrap();
                two.s.replay(id, saved).unwrap();
                assert_eq!(two.stops_of("#aa0000"), expected, "{case}: replay");
                if place == Place::TypePaths && command == "paint.editGradient" {
                    run(&mut two.s, "edit.undo", json!({}));
                    let ids: Vec<u64> = two.ids.iter().map(|id| id.0).collect();
                    run(&mut two.s, "select.set", json!({"ids": ids}));
                    two.s.replay(id, saved).unwrap();
                    assert_eq!(two.stops_of("#aa0000"), expected, "{case}: replay with the frames selected as objects");
                }
            }
        }
    }
}

/// `countIn` names the gradient among those of `ids` too, and a place past the last gradient is the first one.
#[test]
fn a_given_counted_gradient_overrides_the_first_named_gradient() {
    for (command, mut params) in matched_color_commands() {
        for (count, partner) in [(1, 1_usize), (3, 2)] {
            let mut two = Two::with_contour_first(Place::Fills);
            let ids: Vec<u64> = two.ids.iter().map(|id| id.0).collect();
            params["ids"] = json!(ids);
            params["countIn"] = json!(count);
            run(&mut two.s, command, params.clone());
            assert_eq!(two.stops_of("#aa0000"), [[2], [2], [partner]], "{command}, countIn {count}");
        }
    }
}

/// A saved step without `countIn` counts in the first gradient that it changes, also when the bar shows another one.
#[test]
fn saved_stop_edits_without_a_count_use_the_first_gradient() {
    for (command, params) in matched_color_commands() {
        for count in [None, Some(Value::Null)] {
            let mut two = Two::with_contour_first(Place::Fills);
            two.s.select_tool("gradient", ViewInfo::default()).unwrap();
            let mut params = params.clone();
            if let Some(count) = count {
                params["countIn"] = count;
            }
            two.s.replay(command, &params).unwrap();
            assert_eq!(two.stops_of("#aa0000"), [[2], [2], [2]], "{command}, {params}");
        }
    }
}

/// A `countIn` that is no whole number, or that comes without a matched stop, is an error, and the document stays as it is.
#[test]
fn invalid_counted_gradients_are_refused() {
    for (command, params) in matched_color_commands() {
        let mut two = Two::with_a_passed_stop(Place::Fills);
        let doc = two.s.doc().unwrap().doc.clone();
        let steps = two.steps();
        let mut absent = params.clone();
        absent.as_object_mut().unwrap().remove("stop");
        absent["countIn"] = json!(0);
        let mut unmatched = params.clone();
        unmatched["countIn"] = json!(0);
        let key = if command == "paint.editGradient" {
            unmatched["stop"]["matching"] = json!(false);
            "countIn"
        } else {
            // A sampled stop always matches. An object specifying a nonmatching stop is invalid.
            unmatched["stop"] = json!({"index": 2, "matching": false});
            "stop"
        };
        let invalid_count = |value| {
            let mut invalid = params.clone();
            invalid["countIn"] = value;
            (invalid, "countIn")
        };
        let cases = [
            (absent, "countIn"),
            (unmatched, key),
            invalid_count(json!(-1)),
            invalid_count(json!(0.5)),
            invalid_count(json!("1")),
            invalid_count(Value::Null),
        ];
        for (params, key) in cases {
            let error = two.s.execute(command, &params).unwrap_err().to_string();
            assert!(error.contains(key), "{command}, {params}: {error}");
            assert_eq!(two.s.doc().unwrap().doc, doc, "{command}, {params}");
            assert_eq!(two.steps(), steps, "{command}, {params}");
        }
    }
}

/// A contour gradient comes before a freeform one. The Selection tool's proxy shows the first, and the Gradient tool's the
/// second. A recorded sample keeps which of the two sorts takes the color, and recolors the same art with the other tool.
#[test]
fn a_saved_sample_recolors_freeform_art_as_it_did_at_first() {
    let even = |hex: &str| ramp([(hex, 0.0), (hex, 100.0)]);
    for (record, play, freeform) in [("gradient", "selection", true), ("selection", "gradient", false)] {
        let mut two = Two::new(Place::Fills, [even("#808080"), even("#336699")]);
        for (i, kind) in ["contour", "freeform"].into_iter().enumerate() {
            two.select(Some(i));
            two.edit(json!({"kind": kind}));
        }
        two.select(None);
        two.s.select_tool(record, ViewInfo::default()).unwrap();
        let paints = |two: &Two| two.ids.iter().flat_map(|id| two.paints(*id)).collect::<Vec<_>>();
        let before = paints(&two);
        let start = two.s.journal.len();
        run(&mut two.s, "paint.sampleColor", json!({"color": "#aa0000", "stop": 1, "stroke": false}));
        let after = paints(&two);
        assert_eq!(ramp_of(&after[0])[1].0, "#aa0000", "recorded with {record}: the contour gradient");
        let mut points = colored_points(&before[1]);
        if freeform {
            points[1].1 = "#aa0000".to_owned();
        }
        assert_eq!(colored_points(&after[1]), points, "recorded with {record}: the freeform gradient");

        let action = two.s.journal_for_action(start);
        assert_eq!(action.len(), 1, "recorded with {record}");
        let (id, saved) = &action[0];
        assert_eq!(saved["recolorFreeform"], freeform, "recorded with {record}");
        run(&mut two.s, "edit.undo", json!({}));
        two.select(None);
        two.s.select_tool(play, ViewInfo::default()).unwrap();
        assert_eq!(paints(&two), before, "recorded with {record}: undo");
        two.s.replay(id, saved).unwrap();
        assert_eq!(paints(&two), after, "played with {play}");
    }
}

/// `recolorFreeform` says whether freeform art takes a sample into a stop, whatever gradient the proxy shows. It needs a
/// `stop`, and true is refused with `countIn` and for a stop that no gradient has.
#[test]
fn a_sample_recolors_freeform_art_as_its_params_say() {
    let mut two = Two::new(Place::Fills, [grays(), short()]);
    two.select(Some(1));
    two.edit(json!({"kind": "freeform"}));
    two.select(None);
    let points = colored_points(&two.gradients(true)[0]);
    assert_eq!(points.len(), 8, "more points than the other gradient has stops");
    let sample = |stop: Value, freeform: Value| json!({"color": "#aa0000", "stop": stop, "recolorFreeform": freeform, "stroke": false});
    let mut counted = sample(json!(0), json!(true));
    counted["countIn"] = json!(0);
    let cases = [
        (sample(Value::Null, json!(true)), "recolorFreeform"),
        (sample(json!(0), Value::Null), "recolorFreeform"),
        (sample(json!(0), json!(1)), "recolorFreeform"),
        (counted, "recolorFreeform"),
        (sample(json!(8), json!(true)), "no stop 8 "),
        (sample(json!(4), json!(false)), "no stop 4 "),
    ];
    let (doc, steps) = (two.s.doc().unwrap().doc.clone(), two.steps());
    for (params, want) in cases {
        let error = two.s.execute("paint.sampleColor", &params).unwrap_err().to_string();
        assert!(error.contains(want), "{params}: {error}");
        assert_eq!(two.s.doc().unwrap().doc, doc, "{params}");
        assert_eq!(two.steps(), steps, "{params}");
    }
    for (freeform, point) in [(false, points[1].1.as_str()), (true, "#aa0000")] {
        run(&mut two.s, "paint.sampleColor", sample(json!(1), json!(freeform)));
        assert_eq!(two.stops_of("#aa0000"), [[1]], "recolorFreeform: {freeform}");
        assert_eq!(colored_points(&two.gradients(true)[0])[1].1, point, "recolorFreeform: {freeform}");
        run(&mut two.s, "edit.undo", json!({}));
    }
    run(&mut two.s, "paint.sampleColor", sample(json!(4), json!(true)));
    assert_eq!(two.stops_of("#aa0000"), [Vec::<usize>::new()], "the gradient without the stop");
    assert_eq!(colored_points(&two.gradients(true)[0])[4].1, "#aa0000", "the freeform gradient, which has it");
}

/// A saved sample without `countIn` counts in the first gradient that it changes, also when the Gradient tool shows the next
/// one and that one has another number of stops.
#[test]
fn a_saved_sample_without_a_count_checks_the_stop_in_the_first_gradient() {
    for (kind, ramps, want) in [
        ("contour", [short(), grays()], None),
        ("freeform", [short(), grays()], None),
        ("contour", [grays(), short()], Some([vec![3_usize], vec![]])),
    ] {
        let mut two = Two::new(Place::Fills, ramps);
        two.select(Some(0));
        two.edit(json!({"kind": kind}));
        if kind == "freeform" {
            for _ in 2..colored_points(&two.gradients(true)[0]).len() {
                run(&mut two.s, "paint.freeform.deletePoint", json!({"stroke": false, "index": 0}));
            }
        }
        two.select(None);
        two.s.select_tool("gradient", ViewInfo::default()).unwrap();
        let (doc, steps) = (two.s.doc().unwrap().doc.clone(), two.steps());
        let result = two.s.replay("paint.sampleColor", &json!({"color": "#aa0000", "stop": 3, "stroke": false}));
        if let Some(want) = want {
            result.unwrap();
            assert_eq!(two.stops_of("#aa0000"), want);
        } else {
            let error = result.unwrap_err().to_string();
            assert!(error.contains("no stop 3 (the gradient has 2)"), "{kind}: {error}");
            assert_eq!(two.s.doc().unwrap().doc, doc);
            assert_eq!(two.steps(), steps);
        }
    }
}

/// The stop of a sample is one of the gradient that `countIn` names, whichever gradient the proxy shows. A sample into a stop
/// that this gradient does not have, or into art without gradients, is an error.
#[test]
fn a_sample_checks_the_stop_in_the_counted_ramp() {
    let mut two = Two::new(Place::Fills, [short(), grays()]);
    run(&mut two.s, "paint.sampleColor", json!({"color": "#aa0000", "stop": 2, "countIn": 1}));
    assert_eq!(two.stops_of("#aa0000"), [vec![], vec![2]]);
    for (stop, want) in [(2, "no stop 2 (the gradient has 2)"), (0, "no gradient with stops")] {
        let doc = two.s.doc().unwrap().doc.clone();
        let steps = two.steps();
        let error = two.s.execute("paint.sampleColor", &json!({"color": "#aa0000", "stop": stop, "countIn": 0})).unwrap_err().to_string();
        assert!(error.contains(want), "{error}");
        assert_eq!(two.steps(), steps, "{want}");
        assert_eq!(two.s.doc().unwrap().doc, doc, "{want}");
        run(&mut two.s, "paint.setFill", json!({"color": "#123456"}));
    }
}

/// An edit leaves the art of a graph design out. A sample into a stop of that art alone is an error, and the gradient for new
/// art keeps its stops. With empty `ids` the sample goes to that gradient.
#[test]
fn a_sample_into_the_art_of_a_graph_design_is_refused() {
    let mut two = Two::new(Place::Fills, [grays(), colors()]);
    let art = two.ids[0];
    run(&mut two.s, "select.none", json!({}));
    super::gradient::wrap_in_graph_design(std::sync::Arc::make_mut(&mut two.s.doc_mut().unwrap().doc), art);
    let (doc, steps, paint) = (two.s.doc().unwrap().doc.clone(), two.steps(), two.s.paint.clone());
    let sample = |ids: Value| json!({"color": "#aa0000", "stop": 0, "countIn": 0, "stroke": false, "ids": ids});
    let error = two.s.execute("paint.sampleColor", &sample(json!([art.0]))).unwrap_err().to_string();
    assert!(error.contains("no gradient with stops"), "{error}");
    assert_eq!(two.s.doc().unwrap().doc, doc);
    assert_eq!(two.steps(), steps);
    assert_eq!(two.s.paint, paint, "the paint for new art");
    run(&mut two.s, "paint.sampleColor", sample(json!([])));
    assert_eq!(ramp_of(&two.s.paint.fill)[0].0, "#aa0000");
    assert_eq!(two.s.doc().unwrap().doc, doc, "no art takes the sample for new art");
}

/// A field's preview runs again when a command from outside it has changed the document. It still counts in the gradient that
/// the bar showed at first, although the bar shows another one after that command.
#[test]
fn a_stop_preview_keeps_its_counted_gradient_after_an_outside_edit() {
    let mut two = Two::with_contour_first(Place::Fills);
    let contour = two.ids[0].0;
    two.s.select_tool("gradient", ViewInfo::default()).unwrap();
    two.s.begin_interaction("Gradient").unwrap();
    let it = two.s.doc_mut().unwrap().interaction.as_mut().unwrap();
    it.dialog = true;
    it.keep_on_switch = true;
    it.field_preview = true;
    let (command, params) = &matched_color_commands()[0];
    two.s.preview(command, params).unwrap();
    assert_eq!(two.stops_of("#aa0000"), [[2], [2], [1]]);
    run(&mut two.s, "paint.editGradient", json!({"ids": [contour], "stroke": false, "kind": "linear"}));
    assert_eq!(two.stops_of("#aa0000"), [[2], [2], [1]], "the preview after the command");
    two.s.cancel_interaction().unwrap();
    assert_eq!(two.stops_of("#aa0000"), [Vec::<usize>::new(), vec![], vec![]], "canceled");
    run(&mut two.s, command, params.clone());
    assert_eq!(two.stops_of("#aa0000"), [[2], [2], [2]], "a new edit counts in the gradient that the bar shows now");
}

/// A stop added between two spot swatches in a CMYK document has the color that the document shows there, which is the two
/// inks printed over each other, and no swatch.
#[test]
fn a_stop_added_between_two_spot_inks_has_the_color_shown_there() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"}));
    run(&mut s, "swatch.new", json!({"name": "First", "color": Color::cmyk(1.0, 0.2, 0.0, 0.0), "spot": true}));
    run(&mut s, "swatch.new", json!({"name": "Second", "color": Color::cmyk(1.0, 0.0, 0.5, 0.0), "spot": true}));
    let id = NodeId(run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 100, "height": 50}))["id"].as_u64().unwrap());
    let stops = json!([{"swatch": "First", "offset": 0, "opacity": 0.2}, {"swatch": "Second", "offset": 1, "opacity": 0.8}]);
    run(&mut s, "paint.editGradient", json!({"stroke": false, "kind": "linear", "stops": stops}));
    run(&mut s, "paint.editGradient", json!({"stroke": false, "stop": {"action": "add", "offset": 0.3}}));
    let Paint::Gradient(g) = s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint() else { panic!("the fill must be a gradient") };
    let [_, added, _] = g.gradient.stops.as_slice() else { panic!("the gradient must have three stops: {:?}", g.gradient.stops) };
    let Color::Cmyk { c, m, y, k } = added.color else { panic!("the stop must have inks: {:?}", added.color) };
    let percent = [c, m, y, k, added.opacity].map(|v| (v * 100.0).round());
    assert_eq!(percent, [79.0, 14.0, 15.0, 0.0, 38.0], "70% of the first ink under 30% of the second, and the opacity between");
    assert_eq!(added.swatch, None);
}

/// A stop added without a color in a CMYK document has the mix of the inks beside it. RGB stops mix the inks that they
/// separate into, which are those that the document stores without `keepModel`.
#[test]
fn a_stop_added_in_a_cmyk_document_mixes_the_inks_beside_it() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 200, "colorMode": "cmyk"}));
    let inks = json!([{"color": {"c": 100, "m": 20, "y": 0, "k": 0}, "offset": 0}, {"color": {"c": 0, "m": 60, "y": 40, "k": 0}, "offset": 1}]);
    let screen = json!([{"color": "#ff8000", "offset": 0}, {"color": "#0080ff", "offset": 1}]);
    let mut ids = vec![];
    for (i, (stops, keep)) in [(&inks, false), (&screen, false), (&screen, true)].into_iter().enumerate() {
        let id = run(&mut s, "shape.rectangle", json!({"x": 20 + 120 * i, "y": 20, "width": 100, "height": 50}))["id"].as_u64().unwrap();
        run(&mut s, "paint.editGradient", json!({"ids": [id], "stroke": false, "kind": "linear", "stops": stops, "keepModel": keep}));
        ids.push(id);
    }
    run(&mut s, "paint.editGradient", json!({"ids": ids, "stroke": false, "stop": {"action": "add", "offset": 0.25}}));
    let doc = &s.doc().unwrap().doc;
    let [from_inks, from_stored, from_rgb] = [0, 1, 2].map(|i: usize| {
        let Paint::Gradient(g) = doc.node(NodeId(ids[i])).unwrap().appearance.fill_paint() else { panic!("the fill must be a gradient") };
        let [first, added, _] = g.gradient.stops.as_slice() else { panic!("the gradient must have three stops: {:?}", g.gradient.stops) };
        assert_eq!(matches!(first.color, Color::Rgb { .. }), i == 2, "only the last gradient keeps RGB stops: {:?}", first.color);
        let Color::Cmyk { c, m, y, k } = added.color else { panic!("the stop must have inks: {:?}", added.color) };
        [c, m, y, k].map(|v| (v * 100.0).round())
    });
    assert_eq!(from_inks, [75.0, 30.0, 10.0, 0.0], "75% of the first color and 25% of the second");
    assert_eq!(from_rgb, from_stored);
}

/// The art of an opacity mask is drawn in the colors on screen, also in a CMYK document. A stop added without a color has the
/// mix of those colors there, which the document stores as CMYK without `keepModel`. The same gradient on the page mixes its inks.
#[test]
fn a_stop_added_in_an_opacity_mask_mixes_the_colors_on_screen() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 200, "colorMode": "cmyk"}));
    let [masked, mask, page] = [20, 30, 200].map(|x| {
        let params = json!({"x": x, "y": 20, "width": 100, "height": 50});
        run(&mut s, "shape.rectangle", params)["id"].as_u64().unwrap()
    });
    run(&mut s, "select.set", json!({"ids": [masked, mask]}));
    run(&mut s, "transparency.makeOpacityMask", json!({}));
    run(&mut s, "transparency.editOpacityMask", json!({"id": masked}));
    let art = s.doc().unwrap().selection.objects[0].0;
    let color = |s: &Session, id: u64, stop: usize| {
        let Paint::Gradient(g) = s.doc().unwrap().doc.node(NodeId(id)).unwrap().appearance.fill_paint() else {
            panic!("the fill must be a gradient")
        };
        g.gradient.stops[stop].color
    };
    let mut added = |keep: bool| {
        let stops = json!([{"color": "#ff8000", "offset": 0}, {"color": "#0080ff", "offset": 1}]);
        run(&mut s, "paint.editGradient", json!({"ids": [art, page], "stroke": false, "kind": "linear", "stops": stops, "keepModel": true}));
        let stop = json!({"action": "add", "offset": 0.25});
        run(&mut s, "paint.editGradient", json!({"ids": [art, page], "stroke": false, "stop": stop, "keepModel": keep}));
        [art, page].map(|id| color(&s, id, 1))
    };
    let ([kept, kept_page], [stored, stored_page]) = (added(true), added(false));
    assert!(matches!(kept, Color::Rgb { .. }), "{kept:?}");
    assert_eq!(kept.to_hex(), "#bf8040", "75% of the first color and 25% of the second");
    assert_eq!(kept_page, stored_page, "the inks beside the stop");

    // The same color, given for a stop on the page, has the inks that the document stores for it.
    run(&mut s, "paint.editGradient", json!({"ids": [page], "stroke": false, "stop": {"index": 0, "color": "#bf8040"}}));
    let given = color(&s, page, 0);
    let apart = |one: Color, other: Color| -> f32 {
        let inks = |color: Color| {
            let Color::Cmyk { c, m, y, k } = color else { panic!("the stop must have inks: {color:?}") };
            [c, m, y, k]
        };
        inks(one).into_iter().zip(inks(other)).map(|(a, b)| (a - b).abs()).sum()
    };
    assert!(apart(stored, given) < 0.02, "{stored:?}, {given:?}");
    assert!(apart(stored_page, given) > 0.05, "{stored_page:?}, {given:?}");
}
