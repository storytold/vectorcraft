//! Live-effect plug-ins that paint what they return, run on each fill a painted effect returned.

use craft_geom::{Anchor, PathData, Point, Rect, SubPath, shapes};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Effect, Node, NodeId, NodeKind};
use vectorcraft_plugins::wat as tpl;

use crate::geometry::Budget;
use crate::reshape;
use crate::reshape::{DRESSED, HELD_PEAK, PLUGIN_RUNS};

/// Installs live-effect plug-in `id`, which paints what it returns, replacing one with the same id:
/// its effect returns `output` whatever it is given.
pub(super) fn install_painting(id: &str, output: &serde_json::Value) {
    let manifest = format!(r#"{{"id":"{id}","name":"Test {id}","version":"1","kind":"effect","api":2,"paintOutput":true,"params":{{}}}}"#);
    let module = wat::parse_str(tpl::returning(&manifest, &output.to_string())).unwrap();
    vectorcraft_plugins::registry::install_bytes(&module).unwrap();
}

/// Without a document, a painted effect whose pieces name a swatch is left to the evaluation that
/// has one, and one whose result is refused is incomplete.
#[test]
fn a_painted_effect_without_a_document_is_incomplete_only_when_it_fails() {
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
    let mut named = serde_json::to_value(Paint::solid(Color::BLACK)).unwrap();
    named["swatch"] = json!("Ink");
    for (id, output, whole) in [
        ("test.effects.nodoc.named", json!({"objects": [{"path": square, "fills": [named]}]}), true),
        ("test.effects.nodoc.refused", json!({"objects": "none"}), false),
    ] {
        install_painting(id, &output);
        let effects = [Effect { id: format!("plugin.{id}"), params: json!({}), visible: true }];
        let drawn = crate::try_whole_effects(|| crate::apply_geometry(&effects, &square, Rect::new(0.0, 0.0, 20.0, 20.0)));
        assert_eq!(drawn, if whole { Ok(square.clone()) } else { Err(crate::IncompleteEffect) }, "{id}");
        vectorcraft_plugins::registry::remove(id);
    }
}

/// An object whose painted effect returns no pieces takes part in a Pathfinder operation as a shape
/// without area: Crop to it and Intersect with it leave nothing, and Minus Front takes nothing away.
#[test]
fn an_object_whose_painted_effect_returns_nothing_takes_part_without_area() {
    let id = "test.effects.nothing";
    install_painting(id, &json!({"objects": []}));
    let bar = |node: u64, x1: f64| {
        Node::path(NodeId(node), shapes::rectangle(Rect::new(0.0, 0.0, x1, 10.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
    };
    let mut emptied = bar(2, 20.0);
    emptied.appearance.effects.push(Effect { id: format!("plugin.{id}"), params: json!({}), visible: true });
    let mut pieces = 0;
    reshape(None, &emptied, None).unwrap().walk(&mut |c| pieces += usize::from(c.path_data().is_some()));
    assert_eq!(pieces, 0, "the plug-in returns no pieces");
    for (op, front, want) in [
        ("pathfinder.crop", None, None),
        ("pathfinder.intersect", None, None),
        ("pathfinder.subtract", None, Some(Rect::new(30.0, 0.0, 40.0, 10.0))),
        // Behind the object that Crop cuts to, it does not count.
        ("pathfinder.crop", Some(bar(3, 15.0)), Some(Rect::new(0.0, 0.0, 15.0, 10.0))),
    ] {
        let name = format!("{op}, {} in front", if front.is_some() { "a path" } else { "nothing" });
        let members = [bar(1, 40.0), bar(4, 30.0), emptied.clone()].into_iter().chain(front).map(std::sync::Arc::new).collect();
        let mut g = Node::group(NodeId(10), members);
        g.appearance.effects.push(Effect { id: op.into(), params: json!({}), visible: true });
        let out = crate::pathfinder_children(None, &g, None).unwrap();
        let got = out.iter().filter_map(|n| n.geometric_bounds()).reduce(|a, b| a.union(b));
        let near = |a: Rect, b: Rect| (a.x0 - b.x0).abs() < 0.01 && (a.x1 - b.x1).abs() < 0.01;
        assert!(got.zip(want).map_or(got == want, |(got, want)| near(got, want)), "{name}: {got:?}, not {want:?}");
    }
    vectorcraft_plugins::registry::remove(id);
}

/// A path whose fill is at 0% opacity paints nothing, unless an effect on the fill paints there: a white
/// Rasterize background and an installed painting plug-in do, a blur and a missing plug-in don't.
#[test]
fn a_path_with_a_clear_fill_is_clear_unless_an_effect_paints_there() {
    let id = "test.effects.clearfill";
    install_painting(id, &json!({"objects": []}));
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
    for (effect, params, clear) in [
        ("blur.gaussian", json!({"radius": 2}), true),
        ("plugin.test.effects.clearfillmissing", json!({}), true),
        (crate::RASTERIZE, json!({"background": "white"}), false),
        ("plugin.test.effects.clearfill", json!({}), false),
    ] {
        let mut n = Node::path(NodeId(1), square.clone(), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        assert!(!crate::is_clear_path(&n), "an opaque fill paints");
        let fill = n.appearance.fill_mut().unwrap();
        fill.opacity = 0.0;
        fill.effects.push(Effect { id: effect.into(), params, visible: true });
        assert_eq!(crate::is_clear_path(&n), clear, "{effect}");
        n.appearance.fill_mut().unwrap().effects[0].visible = false;
        assert!(crate::is_clear_path(&n), "a hidden {effect}");
    }
    vectorcraft_plugins::registry::remove(id);
}

/// A fill of closed subpaths alone paints those of the pieces a painted effect returns, whatever a later
/// effect of the object closes.
#[test]
fn the_fill_of_closed_subpaths_goes_by_those_of_a_painted_piece() {
    let id = "test.effects.parts.piece";
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
    let mut open = shapes::rectangle(Rect::new(40.0, 0.0, 60.0, 20.0));
    open.subpaths[0].closed = false;
    let piece = PathData::new(open.subpaths.iter().chain(&square.subpaths).cloned().collect());
    install_painting(id, &json!({"objects": [{"path": piece}]}));
    let fx = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
    let mut n = Node::path(NodeId(9), piece, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    n.appearance.items[0].effects_mut().push(fx(vectorcraft_doc::open_fills::CLOSED_PARTS, json!(null)));
    n.appearance.effects = vec![fx(&format!("plugin.{id}"), json!({})), fx("addon.path.close", json!({}))];
    let art = crate::expand_outlined(None, &n, None);
    vectorcraft_plugins::registry::remove(id);
    let mut fills = vec![];
    art.expect("the art of the path").walk(&mut |c| {
        if c.appearance.items.iter().any(|i| i.is_fill()) {
            fills.extend(reshape::leaf_geometry(c).map(|(path, _)| path.subpaths));
        }
    });
    assert_eq!(fills, [square.subpaths]);
}

/// [`after_painted`] with a Transform effect that turns the fill half round.
fn turned_after_painted(id: &str, returned: impl Fn(&PathData, bool) -> String) -> Rect {
    after_painted(id, returned, &[Effect { id: "distort.transform".into(), params: json!({"rotate": 180}), visible: true }])
}

/// The fill of the closed square 0..20 of a path that reaches from 0 to 60, with the effects `later` after a
/// painted effect `id`, which returns what `returned` makes of the whole path and of the square.
fn after_painted(id: &str, returned: impl Fn(&PathData, bool) -> String, later: &[Effect]) -> Rect {
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
    let mut open = shapes::rectangle(Rect::new(40.25, 0.0, 60.0, 20.0));
    open.subpaths[0].closed = false;
    let path = PathData::new(open.subpaths.iter().chain(&square.subpaths).cloned().collect());
    let manifest = format!(
        r#"{{"id":"{id}","name":"Test {id}","version":"1","kind":"effect","api":3,"paintOutput":true,"appearanceOutput":true,"params":{{}}}}"#
    );
    // What the effect is given holds this number only when it is the whole path.
    let module = tpl::when_given_else(&manifest, tpl::Given::Input, "40.25", &returned(&path, true), &returned(&square, false));
    vectorcraft_plugins::registry::install_bytes(&wat::parse_str(module).unwrap()).unwrap();
    let fx = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
    let mut n = Node::path(NodeId(9), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    // Without the stroke row, whose path is the whole one, the bounds of the art are those of the fill.
    n.appearance.items.truncate(1);
    let row = n.appearance.items[0].effects_mut();
    row.push(fx(vectorcraft_doc::open_fills::CLOSED_PARTS, json!(null)));
    row.push(fx(&format!("plugin.{id}"), json!({})));
    row.extend(later.iter().cloned());
    let art = reshape(None, &n, None);
    vectorcraft_plugins::registry::remove(id);
    art.expect("the art of the path").geometric_bounds().unwrap()
}

/// The effects after a painted effect on a fill of closed subpaths alone measure what the plug-in makes
/// of the whole path.
#[test]
fn the_effects_after_a_painted_one_measure_the_whole_path() {
    let object = |path: &PathData, effects: serde_json::Value| json!({"objects": [{"path": path, "effects": effects}]}).to_string();
    let refused = || json!({"objects": "none"}).to_string();
    let near = |b: Rect, want: Rect, what: &str| {
        let off = [b.x0 - want.x0, b.y0 - want.y0, b.x1 - want.x1, b.y1 - want.y1];
        assert!(off.iter().all(|d| d.abs() < 1e-6), "{what}: {b:?}, not {want:?}");
    };
    let turned = Rect::new(40.0, 0.0, 60.0, 20.0);
    near(turned_after_painted("test.effects.parts.measured", |path, _| object(path, json!([]))), turned, "the path it is given");
    // A piece is drawn with its own effects: the whole path then reaches from 100 to 160.
    let moved = json!([{"id": "distort.transform", "params": {"moveH": 100.0}}]);
    near(
        turned_after_painted("test.effects.parts.moved", |path, _| object(path, moved.clone())),
        Rect::new(140.0, 0.0, 160.0, 20.0),
        "a piece with an effect that moves it",
    );
    // An effect that fails on one of the two is left out for both.
    let far = |path: &PathData, whole: bool, fails: bool| if whole == fails { refused() } else { object(path, moved.clone()) };
    near(turned_after_painted("test.effects.parts.square", |path, whole| far(path, whole, false)), turned, "it fails on the closed subpath");
    near(turned_after_painted("test.effects.parts.whole", |path, whole| far(path, whole, true)), turned, "it fails on the whole path");
    // So is one with no effect after it.
    let last = |id: &str, fails: Option<bool>| {
        after_painted(id, |path, whole| if fails == Some(whole) { refused() } else { object(path, moved.clone()) }, &[])
    };
    near(last("test.effects.parts.last", None), Rect::new(100.0, 0.0, 120.0, 20.0), "the last effect");
    let square = Rect::new(0.0, 0.0, 20.0, 20.0);
    near(last("test.effects.parts.lastsquare", Some(false)), square, "the last effect fails on the closed subpath");
    near(last("test.effects.parts.lastwhole", Some(true)), square, "the last effect fails on the whole path");
}

/// Without a document, a painted effect that names a swatch for the whole path alone is left to the
/// evaluation that has one, and one that fails on the whole path or on the closed subpath is incomplete.
#[test]
fn a_painted_effect_that_names_a_swatch_for_the_whole_path_waits_for_the_document() {
    let mut named = serde_json::to_value(Paint::solid(Color::BLACK)).unwrap();
    named["swatch"] = json!("Ink");
    let plain = json!({"objects": [{"path": square_at(0.0)}]});
    let swatch = json!({"objects": [{"path": square_at(100.0), "fills": [named]}]});
    let refused = json!({"objects": "none"});
    let square = Ok(Rect::new(0.0, 0.0, 20.0, 20.0));
    for (id, on_whole, on_square, want) in [
        ("test.effects.parts.swatch", &swatch, &plain, square),
        ("test.effects.parts.refused", &refused, &plain, Err(crate::IncompleteEffect)),
        ("test.effects.parts.swatchrefused", &swatch, &refused, Err(crate::IncompleteEffect)),
    ] {
        let returned = |_: &PathData, whole: bool| if whole { on_whole } else { on_square }.to_string();
        assert_eq!(crate::try_whole_effects(|| after_painted(id, returned, &[])), want, "{id}");
    }
}

/// The painting plug-in of a compound shape in a group with an effect gives a Pathfinder operation the
/// pieces it returns, as that of a path does, without the shape's own fill or its area beside them.
#[test]
fn a_compound_shapes_painted_effect_gives_its_pieces_under_the_effect_of_a_group() {
    let id = "test.effects.compoundshape";
    let square = |x: f64| shapes::rectangle(Rect::new(x, 0.0, x + 20.0, 20.0));
    let red = Color::rgb(1.0, 0.0, 0.0);
    let piece = |x: f64, color: Color| json!({"path": square(x), "fills": [serde_json::to_value(Paint::solid(color)).unwrap()]});
    install_painting(id, &json!({"objects": [piece(0.0, Color::BLACK), piece(30.0, red)]}));
    let mut path = Node::path(NodeId(2), square(0.0), Appearance::basic(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), Paint::None, 0.0));
    let mut shape = Node::group(NodeId(2), vec![std::sync::Arc::new(Node::path(NodeId(1), square(0.0), Appearance::default()))]);
    shape.extras_mut().compound_shape = true;
    shape.appearance = path.appearance.clone();
    for (what, n) in [("path", &mut path), ("compound shape", &mut shape)] {
        n.appearance.effects.push(Effect { id: format!("plugin.{id}"), params: json!({}), visible: true });
        let mut group = Node::group(NodeId(3), vec![std::sync::Arc::new(n.clone())]);
        group.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true });
        let leaves = crate::member_leaves(None, &group, None);
        let colors: Vec<_> = leaves.iter().map(|l| l.appearance.fill_paint().color()).collect();
        assert_eq!(colors, [Some(Color::BLACK), Some(red)], "{what}");
    }
    vectorcraft_plugins::registry::remove(id);
}

/// A painting plug-in on the fill or the stroke of a compound shape in a group with an effect stays on
/// it: the compound shape takes part in a Pathfinder operation as one path with both, also when it has
/// a geometry effect of its own, which reshapes that path.
#[test]
fn a_painted_effect_on_a_fill_or_stroke_leaves_a_compound_shape_one_shape_under_the_effect_of_a_group() {
    let id = "test.effects.compoundshaperow";
    let plugin = format!("plugin.{id}");
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
    let red = serde_json::to_value(Paint::solid(Color::rgb(1.0, 0.0, 0.0))).unwrap();
    install_painting(id, &json!({"objects": [{"path": square, "fills": [red]}]}));
    let paints = [Paint::solid(Color::rgb(0.0, 1.0, 0.0)), Paint::solid(Color::BLACK)];
    for row in [0, 1] {
        // The area moved by 5 pt, and offset by 10 pt before that.
        for (offset, want) in [(false, Rect::new(5.0, 0.0, 25.0, 20.0)), (true, Rect::new(-5.0, -10.0, 35.0, 30.0))] {
            let mut shape = Node::group(NodeId(2), vec![std::sync::Arc::new(Node::path(NodeId(1), square.clone(), Appearance::default()))]);
            shape.extras_mut().compound_shape = true;
            shape.appearance = Appearance::basic(paints[0].clone(), paints[1].clone(), 1.0).into();
            shape.appearance.items[row].effects_mut().push(Effect { id: plugin.clone(), params: json!({}), visible: true });
            if offset {
                shape.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 10}), visible: true });
            }
            assert_eq!(crate::member_leaves(None, &shape, None).len(), 1, "a member itself, plug-in on item {row}, offset: {offset}");
            let mut group = Node::group(NodeId(3), vec![std::sync::Arc::new(shape)]);
            group.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true });

            let leaves = crate::member_leaves(None, &group, None);
            assert_eq!(leaves.len(), 1, "plug-in on item {row}, offset: {offset}");
            let items = &leaves[0].appearance.items;
            let kept: Vec<Paint> = items.iter().map(|i| i.paint().clone()).collect();
            assert_eq!(kept, paints, "plug-in on item {row}, offset: {offset}");
            let plugged: Vec<bool> = items.iter().map(|i| i.effects().iter().any(|e| e.id == plugin)).collect();
            assert_eq!(plugged, [row == 0, row == 1], "offset: {offset}");
            let b = leaves[0].geometric_bounds().unwrap();
            let off = [b.x0 - want.x0, b.y0 - want.y0, b.x1 - want.x1, b.y1 - want.y1];
            assert_eq!(off.iter().filter(|d| d.abs() < 1e-3).count(), 4, "plug-in on item {row}, offset: {offset}, {b:?}");
        }
    }
    vectorcraft_plugins::registry::remove(id);
}

/// The 20 pt square with its left side at `x`.
fn square_at(x: f64) -> PathData {
    shapes::rectangle(Rect::new(x, 0.0, x + 20.0, 20.0))
}

/// The green fill of the objects the painting plug-ins below are on.
fn green() -> Appearance {
    Appearance::basic(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), Paint::None, 0.0)
}

/// Compound shape `id` of `members`, filled green.
fn compound_shape_of(id: u64, members: Vec<Node>) -> Node {
    let mut shape = Node::group(NodeId(id), members.into_iter().map(std::sync::Arc::new).collect());
    shape.extras_mut().compound_shape = true;
    shape.appearance = green().into();
    shape
}

/// A visible effect.
fn visible(id: &str, params: serde_json::Value) -> Effect {
    Effect { id: id.into(), params, visible: true }
}

/// Installs painting plug-in `id`, which returns a black square at 0 and a red one at 30, and gives
/// its effect.
fn two_squares(id: &str) -> Effect {
    let piece = |x: f64, color: Color| json!({"path": square_at(x), "fills": [serde_json::to_value(Paint::solid(color)).unwrap()]});
    install_painting(id, &json!({"objects": [piece(0.0, Color::BLACK), piece(30.0, Color::rgb(1.0, 0.0, 0.0))]}));
    visible(&format!("plugin.{id}"), json!({}))
}

/// `members` in a group with `effect`.
fn grouped(members: Vec<Node>, effect: Effect) -> Node {
    let mut group = Node::group(NodeId(9), members.into_iter().map(std::sync::Arc::new).collect());
    group.appearance.effects.push(effect);
    group
}

/// The fill color, opacity and box, to a hundredth of a point, of each of `leaves`.
fn looks(leaves: &[Node]) -> Vec<(Option<Color>, f32, [f64; 4])> {
    let rounded = |v: f64| (v * 1e2).round() / 1e2;
    leaves
        .iter()
        .map(|l| {
            let b = l.geometric_bounds().unwrap();
            (l.appearance.fill_paint().color(), l.opacity, [b.x0, b.y0, b.x1, b.y1].map(rounded))
        })
        .collect()
}

/// A compound shape with a painting plug-in in its own effect list gives a Pathfinder operation the
/// pieces, each in its own paint and at the shape's opacity, as a path with the plug-in does: as a
/// member of the operation and in a group with an effect. An Offset Path after the plug-in widens each
/// piece, and one before it changes only what the plug-in is given. So does a compound shape that
/// holds another one.
#[test]
fn a_compound_shapes_painted_effect_gives_its_pieces_as_a_path_does() {
    let id = "test.effects.compoundmember";
    let plugin = two_squares(id);
    let offset = visible("path.offsetPath", json!({"offset": 10}));
    let square = || Node::path(NodeId(1), square_at(0.0), Appearance::default());
    let path = Node::path(NodeId(2), square_at(0.0), green());
    let plain = compound_shape_of(2, vec![square()]);
    let nested = compound_shape_of(2, vec![compound_shape_of(3, vec![square()])]);
    for (what, n) in [("path", path), ("compound shape", plain), ("nested compound shape", nested)] {
        for (effects, grow) in [(vec![&plugin], 0.0), (vec![&plugin, &offset], 10.0), (vec![&offset, &plugin], 0.0)] {
            let mut n = n.clone();
            n.opacity = 0.5;
            n.appearance.effects = effects.into_iter().cloned().collect();
            let want = |dx: f64| {
                [(Color::BLACK, 0.0), (Color::rgb(1.0, 0.0, 0.0), 30.0)]
                    .map(|(color, x)| (Some(color), 0.5, [x + dx - grow, -grow, x + dx + 20.0 + grow, 20.0 + grow]))
                    .to_vec()
            };
            assert_eq!(looks(&crate::member_leaves(None, &n, None)), want(0.0), "{what}, {:?}", n.appearance.effects);
            let group = grouped(vec![n.clone()], visible("distort.transform", json!({"moveH": 5})));
            assert_eq!(looks(&crate::member_leaves(None, &group, None)), want(5.0), "{what} in a group, {:?}", n.appearance.effects);
        }
    }
    vectorcraft_plugins::registry::remove(id);
}

/// A symbol instance gives a Pathfinder operation the pieces of the compound shape in its symbol,
/// without an effect of its own and with one.
#[test]
fn a_compound_shapes_painted_effect_gives_its_pieces_in_a_symbol() {
    let id = "test.effects.compoundsymbol";
    let mut shape = compound_shape_of(2, vec![Node::path(NodeId(1), square_at(0.0), Appearance::default())]);
    shape.appearance.effects.push(two_squares(id));
    let mut doc = vectorcraft_doc::Document::new(100.0, 100.0);
    let art = Node::group(NodeId(3), vec![shape.into()]);
    doc.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "shape".into(), art: art.into() });
    let hook = |c: &Node| crate::outline_object(Some(&doc), c);
    let plain = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "shape".into(), xf: craft_geom::Affine::IDENTITY });
    let mut moved = plain.clone();
    moved.appearance.effects.push(visible("distort.transform", json!({"moveH": 5})));
    for (n, dx) in [(plain, 0.0), (moved, 5.0)] {
        let leaves = looks(&crate::member_leaves(Some(&doc), &n, Some(&hook)));
        let got: Vec<_> = leaves.iter().map(|(color, _, b)| (*color, b[0])).collect();
        assert_eq!(got, [(Some(Color::BLACK), dx), (Some(Color::rgb(1.0, 0.0, 0.0)), 30.0 + dx)]);
    }
    vectorcraft_plugins::registry::remove(id);
}

/// Divide and Add over a compound shape with a painting plug-in give the results a path with it gives:
/// Divide each piece in its paint, Add one area in the paint of the top piece.
#[test]
fn pathfinder_results_take_the_paints_of_a_compound_shapes_painted_effect() {
    let id = "test.effects.compoundresults";
    let plugin = two_squares(id);
    let mut path = Node::path(NodeId(2), square_at(0.0), green());
    let mut shape = compound_shape_of(2, vec![Node::path(NodeId(1), square_at(0.0), Appearance::default())]);
    path.appearance.effects.push(plugin.clone());
    shape.appearance.effects.push(plugin);
    let red = Color::rgb(1.0, 0.0, 0.0);
    for (op, paints) in [("pathfinder.divide", vec![Color::BLACK, red]), ("pathfinder.add", vec![red])] {
        let results = |n: &Node| {
            let made = crate::pathfinder_children(None, &grouped(vec![n.clone()], visible(op, json!({}))), None).unwrap();
            looks(&made.iter().map(|m| (**m).clone()).collect::<Vec<_>>())
        };
        let made = results(&shape);
        assert_eq!(made, results(&path), "{op}");
        assert_eq!(made.len(), paints.len(), "{op}");
        for color in paints {
            assert!(made.iter().any(|(c, ..)| *c == Some(color)), "{op}: {color:?} in {made:?}");
        }
    }
    vectorcraft_plugins::registry::remove(id);
}

/// A compound shape with a visible Pathfinder effect of its own that operates on its area takes part as
/// one path in its own paint. With a hidden one, or with Trap, it gives the plug-in's pieces.
#[test]
fn a_compound_shape_with_a_pathfinder_effect_of_its_own_gives_no_pieces() {
    let id = "test.effects.compoundoperates";
    let plugin = two_squares(id);
    let hidden = Effect { visible: false, ..visible("pathfinder.divide", json!({})) };
    let pieces = vec![Some(Color::BLACK), Some(Color::rgb(1.0, 0.0, 0.0))];
    for (own, want) in [
        (visible("pathfinder.divide", json!({})), vec![Some(Color::rgb(0.0, 1.0, 0.0))]),
        (hidden, pieces.clone()),
        (visible(crate::trap::TRAP, json!({})), pieces),
    ] {
        let mut shape = compound_shape_of(2, vec![Node::path(NodeId(1), square_at(0.0), Appearance::default())]);
        shape.appearance.effects = vec![own.clone(), plugin.clone()];
        let got: Vec<_> = looks(&crate::member_leaves(None, &shape, None)).into_iter().map(|(color, ..)| color).collect();
        assert_eq!(got, want, "{own:?}");
    }
    vectorcraft_plugins::registry::remove(id);
}

/// A compound shape with a visible Pathfinder effect of its own takes part as the same one path, with
/// its fill and its stroke, in a group with an effect and as a member of the operation itself: its two
/// squares apart, an Offset Path of its own, or the outline of what a painting plug-in returns.
#[test]
fn a_compound_shape_with_a_pathfinder_effect_of_its_own_is_one_path_under_the_effect_of_a_group() {
    let id = "test.effects.compoundoperatesgrouped";
    let plugin = two_squares(id);
    let offset = visible("path.offsetPath", json!({"offset": 10}));
    for op in ["pathfinder.divide", "pathfinder.outline", "pathfinder.add"] {
        for (later, want) in [(None, [0.0, 0.0, 80.0, 20.0]), (Some(&offset), [-10.0, -10.0, 90.0, 30.0]), (Some(&plugin), [0.0, 0.0, 50.0, 20.0])] {
            let squares = [0.0, 60.0].map(|x| Node::path(NodeId(1), square_at(x), Appearance::default()));
            let mut shape = compound_shape_of(2, squares.to_vec());
            shape.opacity = 0.5;
            shape.appearance = Appearance::basic(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), Paint::solid(Color::BLACK), 1.0).into();
            shape.appearance.effects = std::iter::once(visible(op, json!({}))).chain(later.cloned()).collect();
            let group = grouped(vec![shape.clone()], visible("distort.transform", json!({"moveH": 5})));
            for (what, n, dx) in [("a member itself", &shape, 0.0), ("in a group", &group, 5.0)] {
                let leaves = crate::member_leaves(None, n, None);
                let at = [want[0] + dx, want[1], want[2] + dx, want[3]];
                assert_eq!(looks(&leaves), [(Some(Color::rgb(0.0, 1.0, 0.0)), 0.5, at)], "{op}, {later:?}, {what}");
                assert_eq!(leaves[0].appearance.items, shape.appearance.items, "{op}, {later:?}, {what}");
            }
        }
    }
    vectorcraft_plugins::registry::remove(id);
}

/// Crop leaves nothing of the area of a compound shape, and so does Divide with Remove Unpainted Artwork
/// of one without a fill. The shape then draws nothing: it gives Add neither its area nor its paint and
/// Subtract takes nothing away with it, as a member of the operation itself and in a group with an
/// effect, also with an Offset Path of its own. Intersect with it leaves nothing in both places, and so
/// does Crop to a group that has it in front, with an effect and without one.
#[test]
fn a_compound_shape_its_own_pathfinder_effect_leaves_nothing_of_takes_part_without_an_area() {
    let offset = visible("path.offsetPath", json!({"offset": 1}));
    let square = Node::path(NodeId(4), square_at(0.0), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let stroked = Appearance::basic(Paint::None, Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 1.0);
    let crop = (green(), visible("pathfinder.crop", json!({})));
    let divide = (stroked, visible("pathfinder.divide", json!({"removeUnpainted": true})));
    for ((appearance, own), later) in [(crop.clone(), None), (crop, Some(offset.clone())), (divide.clone(), None), (divide, Some(offset))] {
        let mut shape = compound_shape_of(2, vec![Node::path(NodeId(1), square_at(10.0), Appearance::default())]);
        shape.appearance = appearance.into();
        shape.appearance.effects = std::iter::once(own.clone()).chain(later.clone()).collect();
        let made = |member: &Node, op: &str| {
            let made = crate::pathfinder_children(None, &grouped(vec![square.clone(), member.clone()], visible(op, json!({}))), None).unwrap();
            looks(&made.iter().map(|m| (**m).clone()).collect::<Vec<_>>())
        };
        let group = grouped(vec![shape.clone()], visible("distort.transform", json!({"moveH": 5})));
        for (what, n) in [("a member itself", &shape), ("in a group", &group)] {
            for op in ["pathfinder.add", "pathfinder.subtract"] {
                assert_eq!(made(n, op), [(Some(Color::BLACK), 1.0, [0.0, 0.0, 20.0, 20.0])], "{op}, {own:?}, {later:?}, {what}");
            }
            assert_eq!(made(n, "pathfinder.intersect").len(), 0, "{own:?}, {later:?}, {what}");
        }
        let behind = Node::group(NodeId(9), vec![square.clone().into(), shape.clone().into()]);
        let moved = grouped(vec![square.clone(), shape], visible("distort.transform", json!({"moveH": 5})));
        for (what, n) in [("a group", &behind), ("a group with an effect", &moved)] {
            assert_eq!(made(n, "pathfinder.crop").len(), 0, "{own:?}, {later:?}, Crop to {what}");
        }
    }
}

/// A compound shape whose members leave no area adds nothing to a Pathfinder operation, whatever its
/// own effects make of an empty path: the pieces of a painting plug-in or a rectangle. Intersect with
/// one leaves nothing, with such an effect and without one, as a member itself and in a group with an
/// effect.
#[test]
fn a_compound_shape_without_an_area_adds_nothing_with_effects_of_its_own() {
    let id = "test.effects.compoundempty";
    let mut apart = Node::path(NodeId(4), square_at(50.0), Appearance::default());
    apart.extras_mut().shape_mode = vectorcraft_doc::ShapeMode::Intersect;
    let empty = compound_shape_of(2, vec![Node::path(NodeId(1), square_at(0.0), Appearance::default()), apart]);
    for own in [two_squares(id), visible("convertToShape.rectangle", json!({}))] {
        let mut shape = empty.clone();
        shape.appearance.effects.push(own.clone());
        let made = crate::pathfinder_children(None, &grouped(vec![shape], visible("pathfinder.add", json!({}))), None).unwrap();
        assert_eq!(made.len(), 0, "{own:?}");
    }
    for own in [None, Some(two_squares(id)), Some(visible("convertToShape.rectangle", json!({})))] {
        let mut shape = empty.clone();
        shape.appearance.effects.extend(own.clone());
        let group = grouped(vec![shape.clone()], visible("distort.transform", json!({"moveH": 5})));
        for (what, n) in [("a member itself", shape), ("in a group", group)] {
            let square = Node::path(NodeId(5), square_at(0.0), green());
            let made = crate::pathfinder_children(None, &grouped(vec![square, n], visible("pathfinder.intersect", json!({}))), None).unwrap();
            assert_eq!(made.len(), 0, "{own:?}, {what}");
        }
    }
    vectorcraft_plugins::registry::remove(id);
}

/// A path or compound shape whose painting plug-in returns no pieces is still a member of the compound
/// shape around it, without an area: Intersect with it leaves nothing, and Subtract takes nothing. So
/// it is in a group and in a symbol, without an effect of their own and with one. In front in a group it
/// does not give Add its paint. Intersect with it leaves nothing, and so does Subtract from it.
#[test]
fn a_painted_effect_without_pieces_keeps_its_place_in_a_compound_shape() {
    let id = "test.effects.compoundnopieces";
    install_painting(id, &json!({"objects": []}));
    let path = Node::path(NodeId(2), square_at(0.0), green());
    let shape = compound_shape_of(2, vec![Node::path(NodeId(1), square_at(0.0), Appearance::default())]);
    for (what, mut n) in [("path", path), ("compound shape", shape)] {
        n.appearance.effects.push(visible(&format!("plugin.{id}"), json!({})));
        for (mode, empty) in [(vectorcraft_doc::ShapeMode::Intersect, true), (vectorcraft_doc::ShapeMode::Subtract, false)] {
            n.extras_mut().shape_mode = mode;
            let outer = compound_shape_of(5, vec![Node::path(NodeId(4), square_at(0.0), Appearance::default()), n.clone()]);
            assert_eq!(crate::compound_shape_area(None, &outer, None).unwrap().is_empty(), empty, "{what}, {mode:?}");
            let moved = visible("distort.transform", json!({"moveH": 5}));
            for own in [None, Some(moved.clone())] {
                let mut group = Node::group(NodeId(6), vec![n.clone().into()]);
                group.extras_mut().shape_mode = mode;
                group.appearance.effects.extend(own.clone());
                let outer = compound_shape_of(5, vec![Node::path(NodeId(4), square_at(0.0), Appearance::default()), group]);
                assert_eq!(crate::compound_shape_area(None, &outer, None).unwrap().is_empty(), empty, "{what} in a group, {own:?}, {mode:?}");
            }
            let mut doc = vectorcraft_doc::Document::new(100.0, 100.0);
            let art = Node::group(NodeId(3), vec![n.clone().into()]);
            doc.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "shape".into(), art: art.into() });
            let hook = |c: &Node| crate::outline_object(Some(&doc), c);
            for own in [None, Some(moved)] {
                let mut instance = Node::new(NodeId(7), NodeKind::SymbolInstance { symbol: "shape".into(), xf: craft_geom::Affine::IDENTITY });
                instance.extras_mut().shape_mode = mode;
                instance.appearance.effects.extend(own.clone());
                let outer = compound_shape_of(5, vec![Node::path(NodeId(4), square_at(0.0), Appearance::default()), instance]);
                let area = crate::compound_shape_area(Some(&doc), &outer, Some(&hook)).unwrap();
                assert_eq!(area.is_empty(), empty, "{what} in a symbol, {own:?}, {mode:?}");
            }
        }
        let black = Node::path(NodeId(4), square_at(0.0), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let made = |members: Vec<Node>, op: &str| {
            let made = crate::pathfinder_children(None, &grouped(members, visible(op, json!({}))), None).unwrap();
            made.iter().map(|m| m.appearance.fill_paint().color()).collect::<Vec<_>>()
        };
        let inner = Node::group(NodeId(6), vec![black.clone().into(), n.clone().into()]);
        assert_eq!(made(vec![inner], "pathfinder.add"), [Some(Color::BLACK)], "{what}");
        assert_eq!(made(vec![black.clone(), n.clone()], "pathfinder.intersect").len(), 0, "{what}, Intersect");
        assert_eq!(made(vec![n, black], "pathfinder.subtract").len(), 0, "{what}, Subtract");
    }
    vectorcraft_plugins::registry::remove(id);
}

/// Compound shapes in one another past the limits give the pieces of a member's painting plug-in once,
/// each in its own paint, and nothing for a member whose plug-in returns no pieces: with and without a
/// Transform effect on the group around them.
#[test]
fn nested_compound_shapes_past_the_limits_give_the_pieces_of_a_painted_effect_once() {
    let (pieces, none) = ("test.effects.pastlimits", "test.effects.pastlimitsnone");
    let mut painted = Node::path(NodeId(2), square_at(0.0), green());
    painted.appearance.effects.push(two_squares(pieces));
    install_painting(none, &json!({"objects": []}));
    let mut emptied = Node::path(NodeId(3), square_at(0.0), green());
    emptied.appearance.effects.push(visible(&format!("plugin.{none}"), json!({})));
    // 200 squares in one place overlap in 19,900 pairs.
    let squares = (100..300).map(|id| Node::path(NodeId(id), square_at(0.0), green()));
    let inner = compound_shape_of(4, squares.chain([painted, emptied]).collect());
    let outer = compound_shape_of(5, vec![inner, Node::path(NodeId(6), square_at(60.0), green())]);
    for (what, moved, n) in
        [("alone", 0.0, outer.clone()), ("in a group", 5.0, grouped(vec![outer], visible("distort.transform", json!({"moveH": 5}))))]
    {
        let looks = looks(&crate::member_leaves(None, &n, None));
        assert_eq!(looks.len(), 203, "{what}");
        let green = Some(Color::rgb(0.0, 1.0, 0.0));
        let at = |color, x: f64| (color, 1.0, [x + moved, 0.0, x + moved + 20.0, 20.0]);
        assert_eq!(looks[199..], [at(green, 0.0), at(Some(Color::BLACK), 0.0), at(Some(Color::rgb(1.0, 0.0, 0.0)), 30.0), at(green, 60.0)], "{what}");
    }
    vectorcraft_plugins::registry::remove(pieces);
    vectorcraft_plugins::registry::remove(none);
}

/// Without a document, a compound shape whose painting plug-in names a swatch takes part as its area,
/// left to the evaluation that has one, and one whose plug-in fails is an incomplete effect. So it is
/// as a member itself and in a group with an effect.
#[test]
fn a_compound_shapes_painted_effect_without_a_document_is_incomplete_only_when_it_fails() {
    let id = "test.effects.compoundnodoc";
    let mut named = serde_json::to_value(Paint::solid(Color::BLACK)).unwrap();
    named["swatch"] = json!("Ink");
    for (output, whole) in [(json!({"objects": [{"path": square_at(30.0), "fills": [named]}]}), true), (json!({"objects": "none"}), false)] {
        install_painting(id, &output);
        let mut shape = compound_shape_of(2, vec![Node::path(NodeId(1), square_at(0.0), Appearance::default())]);
        shape.appearance.effects.push(visible(&format!("plugin.{id}"), json!({})));
        let group = grouped(vec![shape.clone()], visible("distort.transform", json!({"moveH": 5})));
        for (what, n, dx) in [("a member itself", &shape, 0.0), ("in a group", &group, 5.0)] {
            let got = crate::try_whole_effects(|| looks(&crate::member_leaves(None, n, None)));
            let area = vec![(Some(Color::rgb(0.0, 1.0, 0.0)), 1.0, [dx, 0.0, dx + 20.0, 20.0])];
            assert_eq!(got, if whole { Ok(area) } else { Err(crate::IncompleteEffect) }, "{output}, {what}");
        }
    }
    vectorcraft_plugins::registry::remove(id);
}

/// Without a document, a painting plug-in on a fill that names a swatch is left to the evaluation that
/// has one, and one that fails is an incomplete effect: as the fill's only effect, after another one,
/// and on each of the two fills of a piece that the one before it returned.
#[test]
fn a_fills_painted_effect_without_a_document_is_incomplete_only_when_it_fails() {
    let (id, before) = ("test.effects.fillnodoc", "test.effects.fillnodoc.before");
    let mut named = serde_json::to_value(Paint::solid(Color::BLACK)).unwrap();
    named["swatch"] = json!("Ink");
    let fill = |r: f32| serde_json::to_value(Paint::solid(Color::rgb(r, 0.0, 0.0))).unwrap();
    for (output, whole) in [(json!({"objects": [{"path": square_at(30.0), "fills": [named]}]}), true), (json!({"objects": "none"}), false)] {
        install_painting(id, &output);
        for fills in [vec![], vec![fill(1.0)], vec![fill(1.0), fill(0.5)]] {
            let mut n = Node::path(NodeId(2), square_at(0.0), green());
            let row = n.appearance.items.iter().position(|i| i.is_fill()).unwrap();
            if !fills.is_empty() {
                install_painting(before, &json!({"objects": [{"path": square_at(0.0), "fills": fills}]}));
                n.appearance.items[row].effects_mut().push(visible(&format!("plugin.{before}"), json!({})));
            }
            n.appearance.items[row].effects_mut().push(visible(&format!("plugin.{id}"), json!({})));
            let drawn = crate::try_whole_effects(|| reshape(None, &n, None).is_some());
            assert_eq!(drawn, if whole { Ok(true) } else { Err(crate::IncompleteEffect) }, "{output}, {} fills before", fills.len());
        }
    }
    vectorcraft_plugins::registry::remove(id);
    vectorcraft_plugins::registry::remove(before);
}

/// Without a document, a painting plug-in whose run takes more steps than are left for 3D geometry is not
/// run to find out whether its pieces name a swatch: on a group, on a fill, and on each of the two fills
/// of a piece that the effect before it returned.
#[test]
fn a_painted_effect_past_the_steps_left_is_not_run_for_its_swatches() {
    let (id, before) = ("test.effects.stepsnodoc", "test.effects.stepsnodoc.before");
    install_painting(id, &json!({"objects": "none"}));
    let fill = |r: f32| serde_json::to_value(Paint::solid(Color::rgb(r, 0.0, 0.0))).unwrap();
    install_painting(before, &json!({"objects": [{"path": square_at(0.0), "fills": [fill(1.0), fill(0.5)]}]}));
    let plugin = |id: &str| visible(&format!("plugin.{id}"), json!({}));
    let filled = |effects: Vec<Effect>| {
        let mut n = Node::path(NodeId(2), square_at(0.0), green());
        let row = n.appearance.items.iter().position(|i| i.is_fill()).unwrap();
        n.appearance.items[row].effects_mut().extend(effects);
        n
    };
    // The steps of the run of the effect before it are taken first.
    let one = vectorcraft_three_d::geometry_work();
    assert!(crate::spend_painted_run(&square_at(0.0)));
    let one = vectorcraft_three_d::geometry_work() - one;
    for (what, n, left) in [
        ("a group", grouped(vec![filled(vec![])], plugin(id)), 0),
        ("a fill", filled(vec![plugin(id)]), 0),
        ("two fills of a piece", filled(vec![plugin(before), plugin(id)]), one),
    ] {
        // A run that fails is listed by the document view it is made in.
        let runs = |left: u64| {
            let deferrals = vectorcraft_plugins::deferred::Deferrals::new();
            let evaluated = || match n.kind {
                NodeKind::Group { .. } => crate::evaluate_container(None, &n),
                _ => reshape(None, &n, None),
            };
            let drawn = || deferrals.view(|| crate::try_whole_effects(|| evaluated().is_some()));
            let drawn = vectorcraft_three_d::within_geometry_work(left, drawn);
            assert_eq!(drawn, Err(crate::IncompleteEffect), "{what} with {left} steps");
            deferrals.list().iter().any(|d| d.plugin.ends_with("stepsnodoc"))
        };
        assert!(runs(u64::MAX), "{what}");
        assert!(!runs(left), "{what} with {left} steps");
    }
    vectorcraft_plugins::registry::remove(id);
    vectorcraft_plugins::registry::remove(before);
}

/// In the art of a type object, the art that the effects of an inline graphic left nothing of stays one
/// of the type's shapes, so Crop to the type crops to its other shapes.
#[test]
fn an_emptied_shape_in_front_in_the_art_of_type_leaves_crop_the_other_shapes() {
    let source = vectorcraft_doc::ShapeSource { object: Some(7), stroke: false };
    let mut letter = Node::path(NodeId(3), square_at(10.0), green());
    letter.extras_mut().shape_source = Some(source);
    let mut emptied = Node::group(NodeId(4), vec![]);
    emptied.extras_mut().drawn_object = true;
    emptied.extras_mut().shape_source = Some(source);
    let square = Node::path(NodeId(1), square_at(0.0), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let art = Node::group(NodeId(2), vec![letter.into(), emptied.into()]);
    let made = crate::pathfinder_children(None, &grouped(vec![square, art], visible("pathfinder.crop", json!({}))), None).unwrap();
    let widths: Vec<f64> = made.iter().map(|n| n.geometric_bounds().unwrap().width().round()).collect();
    assert_eq!(widths, [10.0]);
}

/// A painting plug-in of a compound shape whose result is refused while a document is drawn is listed
/// at its place in the shape's effect list, after a Trap effect too.
#[test]
fn a_compound_shapes_refused_painted_effect_is_deferred_at_its_place() {
    let id = "test.effects.compounddeferred";
    install_painting(id, &json!({"objects": "none"}));
    let mut shape = compound_shape_of(2, vec![Node::path(NodeId(1), square_at(0.0), Appearance::default())]);
    shape.appearance.effects = vec![visible(crate::trap::TRAP, json!({})), visible(&format!("plugin.{id}"), json!({}))];
    let group = grouped(vec![shape.clone()], visible("distort.transform", json!({"moveH": 5})));
    for (what, n) in [("member", shape), ("in a group", group)] {
        let deferrals = vectorcraft_plugins::deferred::Deferrals::new();
        let leaves = deferrals.view(|| crate::member_leaves(None, &n, None));
        assert_eq!(leaves.len(), 1, "{what}");
        assert_eq!(leaves[0].appearance.fill_paint().color(), Some(Color::rgb(0.0, 1.0, 0.0)), "{what}");
        let mut stages: Vec<_> = deferrals.list().into_iter().map(|d| d.stage).collect();
        stages.dedup();
        assert_eq!(stages, [vectorcraft_plugins::deferred::Stage { object: 2, effect: 1, item: None }], "{what}");
    }
    vectorcraft_plugins::registry::remove(id);
}

/// A 3D effect on a group builds from the recolored colors of its members, and an effect after the color
/// adjustment of a member keeps its place in the list of that member.
#[test]
fn a_solid_of_an_adjusted_member_lists_a_deferred_effect_at_its_place() {
    let id = "test.effects.soliddeferred";
    install_painting(id, &json!({"objects": "none"}));
    let mut member = Node::path(NodeId(2), square_at(0.0), green());
    member.appearance.effects = vec![visible(crate::addons::color::INVERT, json!({})), visible(&format!("plugin.{id}"), json!({}))];
    let group = grouped(vec![member], visible(crate::EXTRUDE, json!({"depth": 10})));
    let deferrals = vectorcraft_plugins::deferred::Deferrals::new();
    assert!(deferrals.view(|| crate::solid_art(&group)).is_some());
    let mut stages: Vec<_> = deferrals.list().into_iter().map(|d| d.stage).collect();
    stages.dedup();
    assert_eq!(stages, [vectorcraft_plugins::deferred::Stage { object: 2, effect: 1, item: None }]);
    vectorcraft_plugins::registry::remove(id);
}

/// A group's painting plug-in leaves an image with an effect of its own, the frame it is drawn in and
/// the shape its fill paints as they are, and paints the paths beside it.
#[test]
fn a_groups_painted_effect_leaves_the_frame_of_an_image_with_its_own_effect() {
    let id = "test.effects.imageframe";
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
    let ink = serde_json::to_value(Paint::solid(Color::BLACK)).unwrap();
    install_painting(id, &json!({"objects": [{"path": square, "fills": [ink]}]}));
    let pixels = vectorcraft_doc::ImageObject {
        key: "k".into(),
        width: 10,
        height: 10,
        xf: craft_geom::Affine::IDENTITY,
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut image = Node::new(NodeId(1), NodeKind::Image(Box::new(pixels)));
    // A fill that paints a 30 pt rectangle around the image, which is not clipped.
    let mut filled = image.clone();
    let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK));
    fill.effects = vec![Effect { id: "convertToShape.rectangle".into(), params: json!({"extraW": 20, "extraH": 20}), visible: true }];
    filled.appearance.items = vec![vectorcraft_doc::AppearanceItem::Fill(fill)];
    image.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": -2}), visible: true });
    let path = Node::path(NodeId(2), shapes::rectangle(Rect::new(30.0, 0.0, 35.0, 5.0)), Appearance::default());
    let mut masked = image.clone();
    masked.extras_mut().mask =
        Some(Box::new(vectorcraft_doc::OpacityMask { art: path.clone().into(), clip: true, invert: false, linked: true, disabled: false }));
    // The path beside an image with a linked mask is painted as well.
    for (image, drawn) in [(image, (6.0, true)), (masked, (6.0, true)), (filled, (30.0, false))] {
        let mut g = Node::group(NodeId(10), vec![image.into(), path.clone().into()]);
        g.appearance.effects.push(Effect { id: format!("plugin.{id}"), params: json!({}), visible: true });
        let art = crate::group::evaluate_container(Some(&vectorcraft_doc::Document::new(100.0, 100.0)), &g).unwrap();
        // The width of every path, with whether it clips.
        let mut paths = vec![];
        art.walk(&mut |c| {
            if let NodeKind::Path { path, clipping, .. } = &c.kind {
                paths.push((path.bounds().unwrap().width().round(), *clipping));
            }
        });
        assert_eq!(paths, [drawn, (20.0, false)]);
    }
    vectorcraft_plugins::registry::remove(id);
}

/// A Transform effect after Rasterize places the image of an image object, and none of one that a
/// painting plug-in draws, its own or on a fill that paints. One on a hidden fill changes nothing.
#[test]
fn an_image_with_a_painted_effect_has_no_places_for_its_rasterize_image() {
    let id = "test.effects.imageplaces";
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
    let ink = serde_json::to_value(Paint::solid(Color::BLACK)).unwrap();
    install_painting(id, &json!({"objects": [{"path": square, "fills": [ink]}]}));
    let pixels = vectorcraft_doc::ImageObject {
        key: "k".into(),
        width: 10,
        height: 10,
        xf: craft_geom::Affine::IDENTITY,
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let effect = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
    let painting = || effect(&format!("plugin.{id}"), json!({}));
    let doc = vectorcraft_doc::Document::new(100.0, 100.0);
    let places = |own: Vec<Effect>, on_fill: Vec<Effect>, shown: bool| {
        let mut effects = own;
        effects.push(effect(crate::RASTERIZE, json!({})));
        effects.push(effect("distort.transform", json!({"moveH": 30.0})));
        let at = effects.len() - 1;
        let mut image = Node::new(NodeId(1), NodeKind::Image(Box::new(pixels.clone())));
        let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK));
        fill.effects = on_fill;
        fill.visible = shown;
        image.appearance.items = vec![vectorcraft_doc::AppearanceItem::Fill(fill)];
        image.appearance.effects = effects;
        crate::art_stage_maps(Some(&doc), &crate::staged(&image, &[at]), &image, &[at]).map(|maps| maps.len())
    };
    assert_eq!(places(vec![], vec![], true), Some(1));
    assert_eq!(places(vec![painting()], vec![], true), None, "its own");
    assert_eq!(places(vec![], vec![painting()], true), None, "on a fill");
    assert_eq!(places(vec![], vec![painting()], false), Some(1), "on a hidden fill");
    vectorcraft_plugins::registry::remove(id);
}

/// A group's painting plug-in paints the paths of a symbol instance with an effect of its own. It
/// leaves an instance with a linked mask as its own effect draws it, 25 pt wide, and still paints the
/// path beside it.
#[test]
fn a_groups_painted_effect_leaves_a_masked_symbol_instance_with_its_own_effect() {
    let id = "test.effects.instancemask";
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
    let ink = serde_json::to_value(Paint::solid(Color::BLACK)).unwrap();
    install_painting(id, &json!({"objects": [{"path": square, "fills": [ink]}]}));
    let path = Node::path(NodeId(2), shapes::rectangle(Rect::new(30.0, 0.0, 35.0, 5.0)), Appearance::default());
    let mut doc = vectorcraft_doc::Document::new(100.0, 100.0);
    doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "s".into(), art: path.clone().into() });
    let mut instance = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "s".into(), xf: craft_geom::Affine::IDENTITY });
    instance.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 10}), visible: true });
    let mut masked = instance.clone();
    masked.extras_mut().mask =
        Some(Box::new(vectorcraft_doc::OpacityMask { art: path.clone().into(), clip: true, invert: false, linked: true, disabled: false }));
    // The path of the symbol has no paint of its own.
    for (member, own) in [(instance, (20.0, true)), (masked, (25.0, false))] {
        let mut g = Node::group(NodeId(10), vec![member.into(), path.clone().into()]);
        g.appearance.effects.push(Effect { id: format!("plugin.{id}"), params: json!({}), visible: true });
        let art = crate::group::evaluate_container(Some(&doc), &g).unwrap();
        // The width of every path, with whether it is painted.
        let mut paths = vec![];
        art.walk(&mut |c| {
            if let NodeKind::Path { path, .. } = &c.kind {
                paths.push((path.bounds().unwrap().width().round(), c.appearance.has_drawn_fill()));
            }
        });
        assert_eq!(paths, [own, (20.0, true)]);
    }
    vectorcraft_plugins::registry::remove(id);
}

/// The shape of a piece that a plug-in on a group's own fill returns is given at the piece's opacity
/// times the fill's and in the piece's blending mode, as it is drawn.
#[test]
fn a_piece_of_a_groups_own_fill_is_given_with_its_own_look() {
    let id = "test.effects.look.groupfill";
    let piece = json!({"path": shapes::rectangle(Rect::new(120.0, 40.0, 140.0, 60.0)), "opacity": 0.5, "blend": "Multiply"});
    let manifest = format!(
        r#"{{"id":"{id}","name":"Test {id}","version":"1","kind":"effect","api":3,"paintOutput":true,"appearanceOutput":true,"params":{{}}}}"#
    );
    let module = wat::parse_str(tpl::returning(&manifest, &json!({ "objects": [piece] }).to_string())).unwrap();
    vectorcraft_plugins::registry::install_bytes(&module).unwrap();
    let member = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default());
    let mut group = Node::group(NodeId(9), vec![std::sync::Arc::new(member)]);
    let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK));
    fill.opacity = 0.8;
    fill.effects.push(Effect { id: format!("plugin.{id}"), params: json!({}), visible: true });
    group.appearance.items = vec![vectorcraft_doc::AppearanceItem::Fill(fill)];
    let painted = crate::image_paint(None, &group);
    vectorcraft_plugins::registry::remove(id);
    let [(path, _, item)] = painted.as_slice() else { panic!("one piece: {painted:?}") };
    assert_eq!(craft_geom::Shape::bounding_box(path), Rect::new(120.0, 40.0, 140.0, 60.0));
    assert!((item.opacity() - 0.4).abs() < 1e-6, "{}", item.opacity());
    assert_eq!(item.blend(), vectorcraft_color::BlendMode::Multiply);
}

/// An open path of `curves` tall curves, each drawn with about 5,200 lines.
fn tall_curves(curves: u32) -> PathData {
    let h = 3_000_000.0;
    let anchors = (0..=curves)
        .map(|i| {
            let x = 40.0 + f64::from(i);
            Anchor::with_handles(Point::new(x, 0.0), Point::new(x, -h), Point::new(x, h))
        })
        .collect();
    PathData::single(SubPath::new(anchors, false))
}

/// Installs live-effect plug-in `id`, which reshapes the path it is given: its effect returns
/// `output` whatever it is given.
fn install_reshaping(id: &str, output: &serde_json::Value) {
    let manifest = format!(r#"{{"id":"{id}","name":"Test {id}","version":"1","kind":"effect","params":{{}}}}"#);
    let module = wat::parse_str(tpl::returning(&manifest, &output.to_string())).unwrap();
    vectorcraft_plugins::registry::install_bytes(&module).unwrap();
}

/// `curves` curves from `x`, each `h` tall at its handles.
fn curves_at(x: f64, curves: u32, h: f64) -> SubPath {
    let anchors = (0..=curves)
        .map(|i| {
            let x = x + f64::from(i);
            Anchor::with_handles(Point::new(x, 0.0), Point::new(x, -h), Point::new(x, h))
        })
        .collect();
    SubPath::new(anchors, false)
}

/// An open path, `dx` to the right of 40, drawn with about `lines` lines: tall curves and one
/// curve that makes up the rest.
fn drawn_with(lines: usize, dx: f64) -> PathData {
    let h = 3_000_000.0;
    let per = Budget::of(&PathData::single(curves_at(0.0, 1, h))).lines;
    let tall = u32::try_from(lines / per).unwrap();
    let rest = lines % per;
    let mut subpaths = vec![curves_at(40.0 + dx, tall, h)];
    if rest > 0 {
        // A curve `h` tall at its handles is drawn with about √(9h) lines.
        let rest = rest as f64;
        subpaths.push(curves_at(40.0 + dx + f64::from(tall) + 2.0, 1, rest * rest / 9.0));
    }
    PathData::new(subpaths)
}

/// Stacks a painted effect that returns `first` on a path drawn with about `lines` lines with five
/// later effects on a square's fill, the `k`th returning that path `k` to the right (`later`
/// installs each). Each piece's share of the budget is counted once, so every effect fits, and the
/// art ends on the last effect's path, painted by `paints`.
fn later_effects_count_each_piece_once(name: &str, lines: usize, first: &serde_json::Value, later: fn(&str, &serde_json::Value), paints: &[Paint]) {
    let near = drawn_with(lines, 0.0);
    let drawn = Budget::of(&near).lines;
    assert!(drawn.abs_diff(lines) <= 2, "the path is drawn with {drawn} lines");
    let first_id = format!("test.effects.{name}.first");
    let mut first = first.clone();
    first["objects"][0]["path"] = serde_json::to_value(&near).unwrap();
    install_painting(&first_id, &first);
    let mut ids = vec![format!("plugin.{first_id}")];
    for k in 1..=5u8 {
        let id = format!("test.effects.{name}.later{k}");
        later(&id, &json!({"objects": [{"path": drawn_with(lines, f64::from(k))}]}));
        ids.push(format!("plugin.{id}"));
    }
    let mut n =
        Node::path(NodeId(9), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let fill = n.appearance.items.iter().position(|i| i.is_fill()).unwrap();
    for id in ids {
        n.appearance.items[fill].effects_mut().push(Effect { id, params: json!({}), visible: true });
    }
    let art = reshape(None, &n, None).unwrap();
    let mut paths = vec![];
    // The path is a compound path of two (the tall curves and the one that makes up the rest).
    art.walk(&mut |c| {
        let bounds = match &c.kind {
            NodeKind::Compound { children, .. } => children.iter().filter_map(|k| k.path_data().and_then(PathData::bounds)).reduce(|a, b| a.union(b)),
            _ => c.path_data().and_then(PathData::bounds),
        };
        let paints: Vec<Paint> = c.appearance.items.iter().map(|i| i.paint().clone()).filter(|p| !p.is_none()).collect();
        if bounds.is_some() && !paints.is_empty() {
            paths.push((bounds, paints));
        }
    });
    assert_eq!(paths, [(drawn_with(lines, 5.0).bounds(), paints.to_vec())]);
}

/// Later geometry effects on the two fills a painted effect returned run on each fill, and the
/// path they both stay on counts its piece's share of the budget once: each fill's result, drawn
/// with about 200 lines fewer than half the budget allows, fits at every stage.
#[test]
fn later_geometry_effects_on_two_fills_count_the_piece_once() {
    let colors = [Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 1.0, 0.0))];
    let fills: Vec<_> = colors.iter().map(|p| serde_json::to_value(p).unwrap()).collect();
    let lines = Budget::EFFECTS.lines / 2 - 200;
    later_effects_count_each_piece_once("twofills", lines, &json!({"objects": [{"fills": fills}]}), install_reshaping, &colors);
}

/// Later painted effects on a painted effect's piece count the piece's share of the budget once:
/// each run's pieces take the place of the piece they were made of, so a result drawn with about
/// 300 lines fewer than the budget allows fits at every stage.
#[test]
fn later_painted_effects_on_a_painted_piece_count_it_once() {
    let lines = Budget::EFFECTS.lines - 300;
    later_effects_count_each_piece_once("painted", lines, &json!({"objects": [{}]}), install_painting, &[Paint::solid(Color::BLACK)]);
}

/// A path's bounds and the paints of its fills and strokes.
type PaintedPath = (Option<Rect>, Vec<Paint>);

/// The paths of the art a painted effect `name` that returns `square` with eight fills makes, each
/// path with its paints, when a later effect returns `first` on the first fill and `rest` on the
/// others, painting what it returns when `paints`; and the eight paints. Checks that the plug-in
/// results kept from one fill to the next never cost more than the effects' budget together, and
/// that an evaluation of whole effects fails exactly when a fill stays on `square`.
fn eight_fills_then(name: &str, square: &PathData, paints: bool, results: (&PathData, &PathData)) -> (Vec<PaintedPath>, Vec<Paint>) {
    let (paths, colors, _) = fills_then(name, 8, square, paints, results);
    (paths, colors)
}

/// [`eight_fills_then`] with `n` fills, and how many times the later effect ran on a fill.
fn fills_then(name: &str, n: u8, square: &PathData, paints: bool, (first, rest): (&PathData, &PathData)) -> (Vec<PaintedPath>, Vec<Paint>, usize) {
    let colors: Vec<Paint> = (0..n).map(|i| Paint::solid(Color::rgb(f32::from(i) / f32::from(n), 0.0, 0.0))).collect();
    let fills: Vec<_> = colors.iter().map(|p| serde_json::to_value(p).unwrap()).collect();
    let fills_id = format!("test.effects.{name}.fills");
    install_painting(&fills_id, &json!({"objects": [{"path": square, "fills": fills}]}));
    let each_id = format!("test.effects.{name}.each");
    let declared = if paints { r#","api":2,"paintOutput":true"# } else { "" };
    let manifest = format!(r#"{{"id":"{each_id}","name":"Test {each_id}","version":"1","kind":"effect"{declared},"params":{{}}}}"#);
    let (on_first, on_rest) = (json!({"objects": [{"path": first}]}).to_string(), json!({"objects": [{"path": rest}]}).to_string());
    let module = wat::parse_str(tpl::when_given_else(&manifest, tpl::Given::Params, r#""item":{"fill":0}"#, &on_first, &on_rest)).unwrap();
    vectorcraft_plugins::registry::install_bytes(&module).unwrap();
    let mut n =
        Node::path(NodeId(9), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let fill = n.appearance.items.iter().position(|i| i.is_fill()).unwrap();
    for id in [fills_id, each_id] {
        n.appearance.items[fill].effects_mut().push(Effect { id: format!("plugin.{id}"), params: json!({}), visible: true });
    }
    HELD_PEAK.with(|p| p.set(Budget { anchors: 0, lines: 0 }));
    PLUGIN_RUNS.with(|r| r.set(0));
    let art = reshape(None, &n, None).unwrap();
    let runs = PLUGIN_RUNS.with(std::cell::Cell::get);
    let mut paths = vec![];
    art.walk(&mut |c| {
        if let Some(p) = c.path_data() {
            let paints: Vec<Paint> = c.appearance.items.iter().map(|i| i.paint().clone()).filter(|p| !p.is_none()).collect();
            if !paints.is_empty() {
                paths.push((p.bounds(), paints));
            }
        }
    });
    let peak = HELD_PEAK.with(std::cell::Cell::get);
    assert!(Budget::EFFECTS.fits(peak), "the results kept cost {peak:?}");
    let whole = crate::try_whole_effects(|| reshape(None, &n, None)).is_ok();
    let left = paths.iter().any(|(bounds, _)| *bounds == square.bounds());
    assert_eq!(whole, !left, "a fill left on the square is an effect left incomplete");
    (paths, colors, runs)
}

/// A later painted effect's results on eight fills, each costing more than half the effects'
/// budget and the first fill's on another path than the rest: only the first fill's result fits,
/// the other fills stay together on the square, and the results kept never cost more than the
/// budget together.
#[test]
fn painted_results_that_do_not_fit_are_not_kept() {
    let square = shapes::rectangle(Rect::new(40.0, 40.0, 60.0, 60.0));
    let (large, other) = (tall_curves(900), PathData::single(curves_at(3_000.0, 900, 3_000_000.0)));
    let (paths, colors) = eight_fills_then("held", &square, true, (&large, &other));
    assert_eq!(paths, [(large.bounds(), colors[..1].to_vec()), (square.bounds(), colors[1..].to_vec())]);
}

/// A later effect that reshapes each of eight painted fills to the same path, drawn with about a
/// fifth of the effects' budget: the fills share that one path, and the results that move onto it
/// are not kept as well, so what is kept never costs more than the budget.
#[test]
fn results_on_one_path_are_not_kept_for_each_fill() {
    let square = shapes::rectangle(Rect::new(40.0, 40.0, 60.0, 60.0));
    let same = tall_curves(300);
    let (paths, colors) = eight_fills_then("merged", &square, false, (&same, &same));
    assert_eq!(paths, [(same.bounds(), colors)]);
}

/// A later effect that reshapes each of eight painted fills to the same path, drawn with more than
/// half the effects' budget: the path costs the art once, so every fill moves onto it, although a
/// second copy of it would not fit.
#[test]
fn results_on_one_path_share_it_near_the_budget() {
    let square = shapes::rectangle(Rect::new(40.0, 40.0, 60.0, 60.0));
    let large = tall_curves(900);
    let (paths, colors) = eight_fills_then("shared", &square, false, (&large, &large));
    assert_eq!(paths, [(large.bounds(), colors)]);
}

/// An open path of tall curves `dx` to the right of 40, drawn with about `share` of the effects'
/// budget's lines.
fn drawn_share(share: f64, dx: f64) -> PathData {
    let h = 3_000_000.0;
    let per = Budget::of(&PathData::single(curves_at(0.0, 1, h))).lines as f64;
    let curves = (Budget::EFFECTS.lines as f64 * share / per) as u32;
    PathData::single(curves_at(40.0 + dx, curves, h))
}

/// A later painted effect runs once on each of three fills although the results are placed twice:
/// a result that fits both placings is kept between them, and one that did not fit in the first is
/// not run again when it does not fit the second either. The first fill's result (a tenth of the
/// budget) and the second's (half of it) fit, the third's (half of it) does not, and the square
/// (45%) left for the third fill then has no room; in the second placing the second fill's result
/// does not fit beside the square kept for the fills after it.
#[test]
fn a_later_plug_in_runs_once_on_each_fill_across_both_placings() {
    let (square, first, rest) = (drawn_share(0.45, 0.0), drawn_share(0.1, 2_000.0), drawn_share(0.5, 4_000.0));
    let (paths, colors, runs) = fills_then("once", 3, &square, true, (&first, &rest));
    assert_eq!(paths, [(first.bounds(), colors[..1].to_vec()), (square.bounds(), colors[1..].to_vec())]);
    assert_eq!(runs, 3, "the later effect ran {runs} times on three fills");
}

/// A built-in geometry effect on two strokes that a painted effect returned, which doubles the lines
/// of a path drawn with 30% of the budget: the second stroke's result does not fit beside the
/// first's, but it is the same path, so it is built again with all the room the art leaves and
/// both strokes are drawn on that one path.
#[test]
fn a_built_in_result_on_the_path_before_it_is_taken_near_the_budget() {
    let square = drawn_share(0.3, 0.0);
    let transform = json!({"scaleV": 400});
    let tall = crate::distort::transform_within(&square, square.bounds().unwrap(), &transform, 0, usize::MAX, false);
    let (s, t) = (Budget::of(&square).lines, Budget::of(&tall).lines);
    let lines = Budget::EFFECTS.lines;
    assert!(t > lines / 2 + lines / 20 && t < lines - lines / 20 && s + t < lines, "the paths are drawn with {s} and {t} lines");
    let colors = [Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 1.0, 0.0))];
    let strokes: Vec<_> = colors.iter().map(|p| json!({"paint": p, "width": 1})).collect();
    let id = "test.effects.builtin.strokes";
    install_painting(id, &json!({"objects": [{"path": square, "strokes": strokes}]}));
    let mut n =
        Node::path(NodeId(9), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
    let stroke = n.appearance.items.iter().position(|i| !i.is_fill()).unwrap();
    n.appearance.items[stroke].effects_mut().push(Effect { id: format!("plugin.{id}"), params: json!({}), visible: true });
    n.appearance.items[stroke].effects_mut().push(Effect { id: "distort.transform".into(), params: transform, visible: true });
    let art = reshape(None, &n, None).unwrap();
    let mut paths = vec![];
    art.walk(&mut |c| {
        if let Some(p) = c.path_data() {
            let paints: Vec<Paint> = c.appearance.items.iter().map(|i| i.paint().clone()).filter(|p| !p.is_none()).collect();
            if !paints.is_empty() {
                paths.push((p.bounds(), paints));
            }
        }
    });
    // One path, scaled about a reference point of the piece's own, painted by both strokes.
    assert_eq!(paths.len(), 1, "{paths:?}");
    assert!(crate::try_whole_effects(|| reshape(None, &n, None)).is_ok(), "the second stroke's first result, with no room, is not used");
    let (bounds, paints) = &paths[0];
    assert_eq!(paints, &colors.to_vec());
    let height = |b: Option<Rect>| b.map_or(0.0, |b| b.height());
    assert!((height(*bounds) - height(tall.bounds())).abs() < 1.0, "{bounds:?} is not {:?} tall", tall.bounds());
}

/// The host takes a built-in effect with parameters it has, of their type and in range, on a piece,
/// and a raster effect on a fill or stroke; it refuses a plug-in effect, a 3D effect, a Pathfinder
/// effect (a piece is one path, with nothing to combine), an unknown effect or parameter, a value
/// of another type or out of range, and a geometry effect on a fill or stroke.
#[test]
fn returned_effects_are_built_in_effects_with_their_own_parameters() {
    let e = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
    let check = crate::check_returned_effect;
    assert_eq!(check(&e("path.offsetPath", json!({"offset": 4.0})), false), Ok(()));
    assert_eq!(check(&e("path.offsetPath", serde_json::Value::Null), false), Ok(()));
    assert_eq!(check(&e("stylize.dropShadow", json!({"x": 2.0})), true), Ok(()));
    assert_eq!(check(&e("brushStrokes.accentedEdges", json!({"edgeWidth": 14.0})), false), Ok(()));
    assert_eq!(check(&e("distort.transform", json!({"copies": 1000})), false), Ok(()));
    // A parameter documented right after a comma has its range checked too.
    assert_eq!(check(&e("artistic.paintDaubs", json!({"sharpness": 25})), false), Ok(()));
    // Each documented choice and each end of a documented range passes.
    for (id, params) in [
        ("distort.roughen", json!({"points": "smooth"})),
        ("distort.roughen", json!({"points": "corner"})),
        ("distort.zigZag", json!({"points": "corner"})),
        ("distort.freeDistort", json!({"version": 0})),
        ("distort.freeDistort", json!({"version": 1})),
        ("distort.puckerBloat", json!({"amount": -200})),
        ("distort.puckerBloat", json!({"amount": 200})),
        ("adjust.temperatureTint", json!({"temperature": -100, "tint": 100})),
        ("stylize.dropShadow", json!({"mode": "color-burn"})),
        ("stylize.outerGlow", json!({"mode": "Normal"})),
        // A `color` is also taken as [r, g, b] 0..1 or a color object, as the effects draw it.
        ("stylize.dropShadow", json!({"color": [1.0, 0.0, 0.0]})),
        ("stylize.dropShadow", json!({"color": [1, 0, 0]})),
        ("stylize.outerGlow", json!({"color": {"model": "gray", "k": 0.5}})),
        ("stylize.innerGlow", json!({"color": {"model": "cmyk", "c": 0, "m": 1, "y": 0, "k": 0}})),
        ("stylize.innerGlow", json!({"color": {"model": "lab", "l": 100, "a": -128, "b": 127}})),
        // Curves' `points` is also taken as [[x, y], …], and a Transform's whole numbers as such.
        ("adjust.curves", json!({"points": [[0, 255], [255, 0]]})),
        ("adjust.curves", json!({"points": "0,0; 64,32  255,255"})),
        ("distort.transform", json!({"copies": 2, "reference": 0.0})),
        ("texture.mosaicTiles", json!({"_scaled": {"tileSize": 120, "groutWidth": 0.5}})),
    ] {
        assert_eq!(check(&e(id, params.clone()), false), Ok(()), "{id} {params}");
    }
    // A stored texture frame has an inverse.
    for id in crate::pixel::TEXTURE_BASIS_EFFECTS {
        assert_eq!(check(&e(id, json!({"_textureBasis": [0, 1, -1, 0]})), false), Ok(()), "{id}");
        for basis in [json!([1, 2, 2, 4]), json!([1, 0, 1]), json!(null)] {
            assert!(check(&e(id, json!({ "_textureBasis": basis })), false).is_err(), "{id} {basis}");
        }
    }
    // Every effect's own defaults pass the check, so each documented range holds its default.
    for info in crate::effect_catalog().into_iter().filter(|i| !crate::is_three_d(i.id) && !crate::is_pathfinder(i.id)) {
        assert_eq!(check(&e(info.id, info.defaults.clone()), false), Ok(()), "{}", info.id);
    }
    for (effect, row) in [
        (e("distort.transform", json!({"copies": 1001})), false),
        (e("path.offsetPath", json!({"offset": null})), false),
        (e("plugin.test.effects.self", json!({})), false),
        (e("threeD.extrude", json!({})), false),
        (e("pathfinder.add", serde_json::Value::Null), false),
        (e("pathfinder.divide", json!({"precision": 1.0})), false),
        (e("stylize.nope", json!({})), false),
        (e("path.offsetPath", json!({"inset": 4.0})), false),
        (e("path.offsetPath", json!({"offset": "4"})), false),
        (e("brushStrokes.accentedEdges", json!({"edgeWidth": 15.0})), false),
        (e("artistic.paintDaubs", json!({"sharpness": 41})), false),
        (e("path.offsetPath", json!([4.0])), false),
        (e("path.offsetPath", json!({"offset": 4.0})), true),
    ] {
        assert!(check(&effect, row).is_err(), "{effect:?} on a fill or stroke: {row}");
    }
    let why = check(&e("pathfinder.add", serde_json::Value::Null), false).unwrap_err();
    assert!(why.contains("Pathfinder effects are not allowed"), "{why}");
    // The values checked for one effect are refused with the parameter named.
    for (id, params, key) in [
        (crate::SVG_FILTER, json!({"axes": [1, 0, 0, 0]}), "axes"),
        (crate::SVG_FILTER, json!({"scale": 0.0}), "scale"),
        (crate::SVG_FILTER, json!({"origin": [1.0]}), "origin"),
        (crate::SVG_FILTER, json!({"name": "f"}), "name"),
        ("warp.arc", json!({"version": 99}), "version"),
        ("stylize.dropShadow", json!({"color": "#zz0000"}), "color"),
        ("stylize.dropShadow", json!({"color": [1.0, "0", 0.0]}), "color"),
        ("stylize.innerGlow", json!({"color": {"model": "rgb"}}), "color"),
        ("stylize.outerGlow", json!({"color": true}), "color"),
        // Color components are from 0 to 1, Lab's lightness from 0 to 100.
        ("stylize.dropShadow", json!({"color": [2, -1, 0]}), "color"),
        ("stylize.dropShadow", json!({"color": [0.5, 0.5, 1.01]}), "color"),
        ("stylize.outerGlow", json!({"color": {"model": "rgb", "r": 2.0, "g": 0.0, "b": 0.0}}), "color"),
        ("stylize.innerGlow", json!({"color": {"model": "gray", "k": -0.5}}), "color"),
        ("stylize.innerGlow", json!({"color": {"model": "lab", "l": 101, "a": 0, "b": 0}}), "color"),
        ("adjust.curves", json!({"points": [[0, 255], [255]]}), "points"),
        ("adjust.curves", json!({"points": ["0,0", "255,255"]}), "points"),
        // Curves' points are read as "x,y" or [x, y] pairs, each number from 0 to 255.
        ("adjust.curves", json!({"points": "not-points"}), "points"),
        ("adjust.curves", json!({"points": "0,0 255,-1"}), "points"),
        ("adjust.curves", json!({"points": [[0, 300], [255, 0]]}), "points"),
        ("distort.transform", json!({"copies": 1.5}), "copies"),
        ("distort.transform", json!({"reference": 4.5}), "reference"),
        ("adjust.levels", json!({"channel": "cyan"}), "channel"),
        ("blur.radial", json!({"centerX": 1.5}), "centerX"),
        ("blur.gaussian", json!({"linear": 1}), "linear"),
        ("path.outlineStroke", json!({"onArt": 1}), "onArt"),
        ("stylize.feather", json!({"wide": 1}), "wide"),
        ("pixelate.colorHalftone", json!({"channel1": 400.0}), "channel1"),
        ("distort.twist", json!({"angle": 4000.0}), "angle"),
        ("distort.freeDistort", json!({"version": 2}), "version"),
        ("distort.freeDistort", json!({"corners": []}), "corners"),
        ("distort.freeDistort", json!({"corners": [[0, 0], [1, 0], [1, 1], [0]]}), "corners"),
        ("distort.roughen", json!({"points": "invalid"}), "points"),
        ("distort.zigZag", json!({"points": "Corner"}), "points"),
        ("path.offsetPath", json!({"joins": "square"}), "joins"),
        (crate::RASTERIZE, json!({"colorModel": "cmyk"}), "colorModel"),
        (crate::CROP_MARKS, json!({"style": 1}), "style"),
        ("distort.puckerBloat", json!({"amount": -201}), "amount"),
        ("distort.puckerBloat", json!({"amount": 201}), "amount"),
        ("adjust.temperatureTint", json!({"temperature": 101}), "temperature"),
        ("adjust.temperatureTint", json!({"tint": -101}), "tint"),
        ("stylize.dropShadow", json!({"mode": "not-a-mode"}), "mode"),
        ("stylize.innerGlow", json!({"mode": "???"}), "mode"),
        ("texture.mosaicTiles", json!({"_scaled": 2}), "_scaled"),
        ("texture.patchwork", json!({"_scaled": {"tileSize": 120}}), "_scaled"),
    ] {
        let why = check(&e(id, params.clone()), false).expect_err(&format!("{id} {params}"));
        assert!(why.contains(key), "{id} {params}: {why}");
    }
}

/// A painted effect on a fill whose piece fits the budget, but whose piece's own Transform copy
/// would not fit beside the source: the fill is drawn on the source's path, and nothing is drawn
/// where the piece would be.
#[test]
fn a_piece_s_own_geometry_effects_keep_to_the_budget() {
    let id = "test.effects.look.budget";
    let source = drawn_share(0.45, 0.0);
    let piece = json!({"path": drawn_share(0.3, 2_000.0), "effects": [{"id": "distort.transform", "params": {"copies": 1, "moveH": 10.0}}]});
    let manifest = format!(
        r#"{{"id":"{id}","name":"Test {id}","version":"1","kind":"effect","api":3,"paintOutput":true,"appearanceOutput":true,"params":{{}}}}"#
    );
    let module = wat::parse_str(tpl::returning(&manifest, &json!({ "objects": [piece] }).to_string())).unwrap();
    vectorcraft_plugins::registry::install_bytes(&module).unwrap();
    let mut n = Node::path(NodeId(9), source.clone(), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let fill = n.appearance.items.iter().position(|i| i.is_fill()).unwrap();
    n.appearance.items[fill].effects_mut().push(Effect { id: format!("plugin.{id}"), params: json!({}), visible: true });
    let art = reshape(None, &n, None).unwrap();
    let mut bounds = vec![];
    art.walk(&mut |c| {
        if let Some(b) = c.path_data().and_then(PathData::bounds) {
            bounds.push(b);
        }
    });
    assert!(!bounds.is_empty() && bounds.iter().all(|b| b.x1 < 2_000.0), "{bounds:?}");
    vectorcraft_plugins::registry::remove(id);
}

/// Where [`many_heavy_pieces`] puts its effect.
#[derive(Clone, Copy, Debug)]
enum HeavyOn {
    /// The object's own effects.
    Object,
    /// The square's fill, as its only effect.
    Fill,
    /// The square's fill, after a painted effect that returns the square.
    LaterOnFill,
}

/// Ten painted pieces, each drawn with 4% of the effects' budget, each with a Transform effect that
/// makes 14 copies of it (60% of the budget per piece), from an effect on a square `on`: they would
/// pass the budget together, so the square is drawn as it was. The pieces' own geometry effects keep
/// to what the pieces before them left: the art reshaped for them costs less than the budget
/// together, and so does the art drawn.
fn many_heavy_pieces(on: HeavyOn) {
    let id = format!("test.effects.look.heavy{on:?}").to_lowercase();
    let pieces: Vec<_> = (0..10)
        .map(|k| json!({"path": drawn_share(0.04, 1_000.0 * f64::from(k)), "effects": [{"id": "distort.transform", "params": {"copies": 14, "moveH": 10.0}}]}))
        .collect();
    let manifest = format!(
        r#"{{"id":"{id}","name":"Test {id}","version":"1","kind":"effect","api":3,"paintOutput":true,"appearanceOutput":true,"params":{{}}}}"#
    );
    let module = wat::parse_str(tpl::returning(&manifest, &json!({ "objects": pieces }).to_string())).unwrap();
    vectorcraft_plugins::registry::install_bytes(&module).unwrap();
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
    let first = format!("{id}.first");
    install_painting(&first, &json!({"objects": [{"path": square}]}));
    let mut n = Node::path(NodeId(9), square.clone(), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let heavy = Effect { id: format!("plugin.{id}"), params: json!({}), visible: true };
    let fill = n.appearance.items.iter().position(|i| i.is_fill()).unwrap();
    match on {
        HeavyOn::Object => n.appearance.effects.push(heavy),
        HeavyOn::Fill => n.appearance.items[fill].effects_mut().push(heavy),
        HeavyOn::LaterOnFill => {
            n.appearance.items[fill].effects_mut().push(Effect { id: format!("plugin.{first}"), params: json!({}), visible: true });
            n.appearance.items[fill].effects_mut().push(heavy);
        }
    }
    DRESSED.with(|d| d.set(Budget { anchors: 0, lines: 0 }));
    let art = reshape(None, &n, None).unwrap();
    let dressed = DRESSED.with(std::cell::Cell::get);
    assert!(Budget::EFFECTS.fits(dressed), "{on:?}: the pieces' own effects made {dressed:?}");
    let (mut bounds, mut drawn) = (vec![], Budget { anchors: 0, lines: 0 });
    art.walk(&mut |c| {
        if let Some(p) = c.path_data() {
            bounds.push(p.bounds());
            drawn = drawn.plus(Budget::of(p));
        }
    });
    // On a fill, the fill and the stroke are paths of their own.
    assert!(!bounds.is_empty() && bounds.iter().all(|b| *b == square.bounds()), "{on:?}: {bounds:?}");
    assert!(Budget::EFFECTS.fits(drawn), "{on:?}: the art costs {drawn:?}");
    assert!(crate::try_whole_effects(|| reshape(None, &n, None)).is_err(), "{on:?}: the effect is left out");
    vectorcraft_plugins::registry::remove(&id);
    vectorcraft_plugins::registry::remove(&first);
}

/// [`many_heavy_pieces`] from the object's own effect.
#[test]
fn heavy_pieces_of_an_object_s_effect_stop_within_the_budget() {
    many_heavy_pieces(HeavyOn::Object);
}

/// [`many_heavy_pieces`] from an effect on a fill.
#[test]
fn heavy_pieces_of_a_fill_s_effect_stop_within_the_budget() {
    many_heavy_pieces(HeavyOn::Fill);
}

/// [`many_heavy_pieces`] from a later effect on a fill.
#[test]
fn heavy_pieces_of_a_later_effect_on_a_fill_stop_within_the_budget() {
    many_heavy_pieces(HeavyOn::LaterOnFill);
}

/// A piece's own geometry effect reshapes it before the source's later effects run, and those run
/// on it once: the square at 120, 40 grown by a 10 pt Offset Path, then moved 100 pt right by the
/// source's Transform effect. The piece's opacity and blending mode stay on the path it becomes.
#[test]
fn later_source_effects_run_after_generated_effects_once() {
    let id = "test.effects.look.offset";
    let piece = json!({"path": shapes::rectangle(Rect::new(120.0, 40.0, 140.0, 60.0)), "opacity": 0.5, "blend": "Multiply",
        "effects": [{"id": "path.offsetPath", "params": {"offset": 10.0}}]});
    let manifest = format!(
        r#"{{"id":"{id}","name":"Test {id}","version":"1","kind":"effect","api":3,"paintOutput":true,"appearanceOutput":true,"params":{{}}}}"#
    );
    let module = wat::parse_str(tpl::returning(&manifest, &json!({ "objects": [piece] }).to_string())).unwrap();
    vectorcraft_plugins::registry::install_bytes(&module).unwrap();
    let mut n =
        Node::path(NodeId(9), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    n.appearance.effects.push(Effect { id: format!("plugin.{id}"), params: json!({}), visible: true });
    n.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 100.0}), visible: true });
    let art = reshape(None, &n, None).unwrap();
    let (mut paths, mut looks) = (vec![], vec![]);
    art.walk(&mut |c| {
        if let Some(p) = c.path_data() {
            paths.push(p.bounds());
        }
        if c.opacity != 1.0 || c.blend != vectorcraft_doc::color::BlendMode::Normal {
            looks.push((c.opacity, c.blend));
        }
    });
    assert_eq!(paths.len(), 1, "{paths:?}");
    // Once, on the piece and what holds it.
    assert_eq!(looks, [(0.5, vectorcraft_doc::color::BlendMode::Multiply)]);
    let b = paths[0].unwrap();
    assert!((b.x0 - 210.0).abs() < 0.5 && (b.x1 - 250.0).abs() < 0.5 && (b.y0 - 30.0).abs() < 0.5, "{b:?}");
    vectorcraft_plugins::registry::remove(id);
}

/// A piece's look reshapes it by its own geometry effects alone: the Transform effect of the fill
/// it carries stays on the fill for its own stage and does not move the piece now.
#[test]
fn a_piece_s_look_runs_only_its_own_geometry_effects() {
    let mut n =
        Node::path(NodeId(9), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let fill = n.appearance.items.iter().position(|i| i.is_fill()).unwrap();
    n.appearance.items[fill].effects_mut().push(Effect { id: "distort.transform".into(), params: json!({"moveH": 100.0}), visible: true });
    let look = vectorcraft_plugins::painted::Look {
        effects: vec![Effect { id: "path.offsetPath".into(), params: json!({"offset": 10.0}), visible: true }],
        ..Default::default()
    };
    crate::reshape::dress_piece(&mut n, &look, Budget::EFFECTS, None).unwrap();
    let mut paths = vec![];
    n.walk(&mut |c| {
        if let Some(b) = c.path_data().and_then(PathData::bounds) {
            paths.push((b, c.appearance.items.iter().map(|i| i.effects().len()).sum::<usize>()));
        }
    });
    assert_eq!(paths.len(), 1, "{paths:?}");
    let (b, kept) = paths[0];
    assert!((b.x0 + 10.0).abs() < 0.5 && (b.x1 - 30.0).abs() < 0.5, "{b:?}");
    assert_eq!(kept, 1, "the fill keeps its Transform effect");
}

/// A piece's blending mode on an object that blends in the same mode keeps both: the object
/// becomes a group in its mode around the piece in the piece's.
#[test]
fn a_piece_s_blending_mode_nests_in_the_object_s_same_mode() {
    use vectorcraft_doc::color::BlendMode;
    let mut n =
        Node::path(NodeId(9), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    n.blend = BlendMode::Multiply;
    let look = vectorcraft_plugins::painted::Look { blend: Some(BlendMode::Multiply), ..Default::default() };
    crate::reshape::dress_piece(&mut n, &look, Budget::EFFECTS, None).unwrap();
    let mut blends = vec![];
    n.walk(&mut |c| blends.push(c.blend));
    assert_eq!(blends, [BlendMode::Multiply, BlendMode::Multiply]);
}

/// A piece with an opacity, a blending mode and a geometry effect draws them once: the group the
/// reshaped piece becomes carries them, and the path inside it draws at full opacity in Normal.
#[test]
fn a_reshaped_piece_s_opacity_and_blending_mode_apply_once() {
    use vectorcraft_doc::color::BlendMode;
    let mut n =
        Node::path(NodeId(9), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let look = vectorcraft_plugins::painted::Look {
        opacity: Some(0.5),
        blend: Some(BlendMode::Screen),
        effects: vec![Effect { id: "path.offsetPath".into(), params: json!({"offset": 10.0}), visible: true }],
    };
    crate::reshape::dress_piece(&mut n, &look, Budget::EFFECTS, None).unwrap();
    let (mut opacity, mut blends) = (1.0f32, vec![]);
    n.walk(&mut |c| {
        opacity *= c.opacity;
        if c.blend != BlendMode::Normal {
            blends.push(c.blend);
        }
    });
    assert!((opacity - 0.5).abs() < 1e-6, "{opacity}");
    assert_eq!(blends, [BlendMode::Screen]);
}

/// A piece's raster effect listed before its Transform effect follows the Transform, as an
/// object's does: a Drop Shadow before a scale of 200% keeps twice its offset. A hidden record
/// stays as it is.
#[test]
fn a_piece_s_raster_effects_follow_its_transform_effect() {
    let mut n =
        Node::path(NodeId(9), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let hidden = Effect { id: "path.offsetPath".into(), params: json!({"offset": 10.0}), visible: false };
    let look = vectorcraft_plugins::painted::Look {
        effects: vec![
            Effect { id: "stylize.dropShadow".into(), params: json!({"x": 3.0, "y": 4.0}), visible: true },
            hidden.clone(),
            Effect { id: "distort.transform".into(), params: json!({"scaleH": 200, "scaleV": 200}), visible: true },
        ],
        ..Default::default()
    };
    crate::reshape::dress_piece(&mut n, &look, Budget::EFFECTS, None).unwrap();
    let mut kept = vec![];
    n.walk(&mut |c| kept.extend(c.appearance.effects.iter().cloned()));
    let shadow = kept.iter().find(|e| e.id == "stylize.dropShadow").expect("the piece keeps its Drop Shadow");
    let at = |k: &str| shadow.params.get(k).and_then(serde_json::Value::as_f64).unwrap_or(f64::NAN);
    assert!((at("x") - 6.0).abs() < 1e-9 && (at("y") - 8.0).abs() < 1e-9, "{shadow:?}");
    assert_eq!(kept.iter().filter(|e| **e == hidden).count(), 1, "{kept:?}");
    assert!(kept.iter().all(|e| e.id != "distort.transform"), "{kept:?}");
}

/// A piece's raster effect listed before a Transform effect that makes copies goes on each copy,
/// as an object's does: every copy carries its own Drop Shadow, scaled with it, and the art around
/// the copies carries none.
#[test]
fn each_copy_of_a_piece_carries_its_own_raster_effects() {
    let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({"x": 3.0, "y": 4.0}), visible: true };
    let copying = Effect { id: "distort.transform".into(), params: json!({"scaleH": 200, "scaleV": 200, "copies": 1}), visible: true };
    let square =
        || Node::path(NodeId(9), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    // The offsets of the Drop Shadows the nodes under `art` carry, and how many `art` itself
    // carries.
    let shadows = |art: &Node| {
        let offsets = |c: &Node| {
            c.appearance
                .effects
                .iter()
                .filter(|e| e.id == "stylize.dropShadow")
                .map(|e| {
                    let at = |k: &str| e.params.get(k).and_then(serde_json::Value::as_f64).unwrap_or(f64::NAN);
                    ((at("x") * 1000.0).round() as i64, (at("y") * 1000.0).round() as i64)
                })
                .collect::<Vec<_>>()
        };
        let mut inside = vec![];
        for c in art.children().into_iter().flatten() {
            c.walk(&mut |d| inside.extend(offsets(d)));
        }
        inside.sort_unstable();
        (inside, offsets(art).len())
    };
    let mut object = square();
    object.appearance.effects = vec![shadow.clone(), copying.clone()];
    let expected = shadows(&crate::reshape::own_effects_art(None, &object).expect("the object's copies are drawn"));
    assert_eq!(expected.0.len(), 2, "{expected:?}");
    assert_eq!(expected.1, 0, "{expected:?}");
    let mut n = square();
    let look = vectorcraft_plugins::painted::Look { effects: vec![shadow, copying], ..Default::default() };
    crate::reshape::dress_piece(&mut n, &look, Budget::EFFECTS, None).expect("the piece is dressed");
    assert_eq!(shadows(&n), expected);
}

/// A piece whose copies, each with its own raster effects, would pass the room left to it is
/// refused rather than drawn with fewer copies than its Transform effect asks for.
#[test]
fn a_piece_s_copies_with_raster_effects_keep_to_its_room() {
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
    let mut n = Node::path(NodeId(9), square.clone(), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let look = vectorcraft_plugins::painted::Look {
        effects: vec![
            Effect { id: "stylize.dropShadow".into(), params: json!({"x": 3.0, "y": 4.0}), visible: true },
            Effect { id: "distort.transform".into(), params: json!({"moveH": 30.0, "copies": 5}), visible: true },
        ],
        ..Default::default()
    };
    // Room for one more square: not for five.
    assert!(crate::reshape::dress_piece(&mut n, &look, Budget::of(&square), None).is_none());
}

/// A piece's Transform effect with no copies and Scale Strokes & Effects on moves the piece: no
/// copies were asked for, so none are missing.
#[test]
fn a_piece_s_transform_without_copies_scaling_strokes_moves_it() {
    let mut n =
        Node::path(NodeId(9), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let look = vectorcraft_plugins::painted::Look {
        effects: vec![Effect { id: "distort.transform".into(), params: json!({"moveH": 30.0, "copies": 0, "strokes": true}), visible: true }],
        ..Default::default()
    };
    crate::reshape::dress_piece(&mut n, &look, Budget::EFFECTS, None).expect("the piece is dressed");
    let mut paths = vec![];
    n.walk(&mut |c| paths.extend(c.path_data().and_then(PathData::bounds)));
    assert_eq!(paths.len(), 1, "{paths:?}");
    assert!((paths[0].x0 - 30.0).abs() < 0.5 && (paths[0].x1 - 50.0).abs() < 0.5, "{paths:?}");
}

/// The same on a fill: the plug-in and the Transform effect after it are the fill's. The piece's
/// Offset Path runs on it alone, so the plug-in runs once and the square moves once.
#[test]
fn a_fill_s_later_effects_run_after_its_piece_s_effects_once() {
    let id = "test.effects.look.rowoffset";
    let piece = json!({"path": shapes::rectangle(Rect::new(120.0, 40.0, 140.0, 60.0)), "opacity": 0.5,
        "effects": [{"id": "path.offsetPath", "params": {"offset": 10.0}}]});
    let manifest = format!(
        r#"{{"id":"{id}","name":"Test {id}","version":"1","kind":"effect","api":3,"paintOutput":true,"appearanceOutput":true,"params":{{}}}}"#
    );
    let module = wat::parse_str(tpl::returning(&manifest, &json!({ "objects": [piece] }).to_string())).unwrap();
    vectorcraft_plugins::registry::install_bytes(&module).unwrap();
    let mut n =
        Node::path(NodeId(9), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let fill = n.appearance.items.iter().position(|i| i.is_fill()).unwrap();
    let fx = n.appearance.items[fill].effects_mut();
    fx.push(Effect { id: format!("plugin.{id}"), params: json!({}), visible: true });
    fx.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 100.0}), visible: true });
    let art = reshape(None, &n, None).unwrap();
    let mut paths = vec![];
    art.walk(&mut |c| {
        if let Some(b) = c.path_data().and_then(PathData::bounds)
            && c.appearance.items.iter().any(|i| i.is_fill() && crate::paints(i))
        {
            paths.push(b);
        }
    });
    assert_eq!(paths.len(), 1, "{paths:?}");
    let b = paths[0];
    assert!((b.x0 - 210.0).abs() < 0.5 && (b.x1 - 250.0).abs() < 0.5 && (b.y0 - 30.0).abs() < 0.5, "{b:?}");
    vectorcraft_plugins::registry::remove(id);
}
