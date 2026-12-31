//! How the Pathfinder effects take the clip groups and clipping layers among their members.

use super::*;
use craft_geom::SubPath;

const RED: Color = Color::Rgb { r: 1.0, g: 0.0, b: 0.0 };
const GREEN: Color = Color::Rgb { r: 0.0, g: 1.0, b: 0.0 };
const BLUE: Color = Color::Rgb { r: 0.0, g: 0.0, b: 1.0 };

/// A clip group of `members` with the clipping path `clip`.
fn clip_group(id: u64, clip: Arc<Node>, members: Vec<Arc<Node>>) -> Node {
    let children = std::iter::once(clip).chain(members).collect();
    Node::new(NodeId(id), NodeKind::Group { children, clip: true })
}

/// A clip group whose unpainted clipping path, 0 to 10, shows the part from 5 to 10 of a black square
/// from 5 to 15.
fn half_shown() -> Node {
    clip_group(11, bare_sq(4, 0.0), vec![sq(5, 5.0, Color::BLACK)])
}

/// [`half_shown`] as a clipping layer.
fn half_shown_layer() -> Node {
    let mut layer = Node::layer(NodeId(11), "Clipped", vectorcraft_doc::LayerColor::Preset(1));
    layer.children_mut().unwrap().clone_from(half_shown().children().unwrap());
    layer.set_clips(true);
    layer
}

/// The paths that `n` takes part in `op` as, back to front, and whether that spends a budget of `left`.
fn operands_of(n: &Node, op: PathfinderOp, left: u64) -> (Vec<Node>, bool) {
    let (nodes, mut out) = (SymbolNodes::default(), vec![]);
    nodes.restart_with(left);
    operand_leaves(None, n, None, &nodes, Some(&OwnPaint::for_op(op)), &mut out);
    (out, nodes.spent())
}

/// A nested Trim without room to cut its clip group takes part by the rules of the operation around it: Add
/// takes the clip group whole, which needs no room, and another Trim has no room for it either. Operations
/// get their room back a limited number of times.
#[test]
fn an_operation_without_room_to_cut_its_clip_group_leaves_the_room_to_the_one_around_it() {
    let group = Node::group(NodeId(12), vec![Arc::new(half_shown())]);
    let nested = with_effect(group.clone(), effect("pathfinder.trim", serde_json::json!({})));
    let taken = |n: &Node, op: PathfinderOp| {
        let (out, spent) = operands_of(n, op, 4);
        (out.iter().map(|l| l.id.0).collect::<Vec<_>>(), spent)
    };
    assert_eq!(taken(&nested, PathfinderOp::Unite), (vec![4, 5], false));
    assert_eq!(taken(&group, PathfinderOp::Unite), (vec![4, 5], false), "without the effect");
    assert!(taken(&nested, PathfinderOp::Trim).1, "no room in Trim");

    let nodes = SymbolNodes::default();
    let refused_again = || {
        nodes.spend();
        nodes.restore_refused(0);
        nodes.spent()
    };
    let spent: Vec<bool> = (0..=crate::reshape::MAX_GIVEN_BACK).map(|_| refused_again()).collect();
    assert_eq!(spent.iter().position(|spent| *spent), Some(crate::reshape::MAX_GIVEN_BACK as usize));

    // An operation refused before others took their turns is refused after them, and not the other way around.
    let (fresh, later) = (CountedArt::now(&SymbolNodes::default()), CountedArt { nodes: 0, ..CountedArt::now(&nodes) });
    assert!(fresh.refuses(later, true), "the room is not larger later");
    assert!(!later.refuses(fresh, true), "more operations get their room back");

    // One that starts without room has none to get back, and leaves the turns to the others.
    let nodes = SymbolNodes::default();
    nodes.spend();
    let start = nodes.count();
    nodes.restore_refused(start);
    assert_eq!((nodes.given_back(), nodes.spent()), (0, true));
}

/// The art that the effects of clipping pieces measure clips by the shapes its operation makes, and by the
/// overlap of its pieces when the operation is refused.
#[test]
fn measured_pieces_clip_by_their_overlap_only_without_an_operation() {
    let line = |count: usize| {
        let points: Vec<Point> = (0..count).map(|i| Point::new(100.0 * i as f64 / count as f64, 5.0 + (i % 2) as f64)).collect();
        let outline: Vec<Point> = [Point::new(100.0, 100.0), Point::new(0.0, 100.0)].into_iter().chain(points).collect();
        let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        Arc::new(Node::path(NodeId(4), PathData::single(SubPath::polyline(&outline, true)), black))
    };
    for (count, refused) in [(4, false), (PATHFINDER_MAX_SEGMENTS + 1, true)] {
        let pieces = Node::group(NodeId(3), vec![line(count), sq(5, 5.0, Color::BLACK)]);
        let mut whole = with_effect(pieces, effect("pathfinder.divide", serde_json::json!({})));
        whole.extras_mut().clip_intersect = true;
        let mut n = Node::group(NodeId(3), vec![]);
        n.extras_mut().measured_as = Some(Arc::new(whole));
        combine_measured_pieces(None, &mut n);
        let whole = n.extras().measured_as.clone().expect("the art stays");
        assert_eq!(whole.extras().clip_intersect, refused, "{count} segments");
        assert!(!has_pathfinder(&whole), "{count} segments: the operation runs once");
    }
}

/// The paths that `n` takes part in Trim as.
fn shown(n: &Node) -> Vec<Node> {
    operands_of(n, PathfinderOp::Trim, crate::SYMBOL_ART_MAX_NODES).0
}

fn rect_node(id: u64, r: Rect, fill: Paint) -> Arc<Node> {
    Arc::new(Node::path(NodeId(id), shapes::rectangle(r), Appearance::basic(fill, Paint::None, 0.0)))
}

/// What effect `op` leaves of a group that holds a blue rectangle, 125 to 250 across and 220 to 280 down,
/// in front of or behind a clip group: the fill, area and bounds of each piece. The clipping path covers
/// 100 to 150 of a red square from 100 to 200 across and 200 to 300 down.
fn blue_and_clipped_red(op: &str, blue_in_front: bool, clip_fill: Paint) -> Vec<(Option<Color>, f64, Rect)> {
    let clip = rect_node(1, Rect::new(100.0, 200.0, 150.0, 300.0), clip_fill);
    let red = rect_node(2, Rect::new(100.0, 200.0, 200.0, 300.0), Paint::solid(RED));
    let mut members = vec![Arc::new(clip_group(3, clip, vec![red]))];
    let blue = rect_node(4, Rect::new(125.0, 220.0, 250.0, 280.0), Paint::solid(BLUE));
    members.insert(usize::from(blue_in_front), blue);
    let g = with_effect(Node::group(NodeId(10), members), effect(op, serde_json::json!({})));
    let out = pathfinder_children(None, &g, None).unwrap();
    out.iter().map(|n| (top_painting_fill(&n.appearance).and_then(|i| i.paint().color()), area(n), n.geometric_bounds().unwrap())).collect()
}

fn near(a: Rect, b: Rect) -> bool {
    [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() < 0.05)
}

/// The shape modes take the members of a nested clip group whole, with its clipping path below them.
#[test]
fn a_shape_mode_takes_the_members_of_a_nested_clip_group_whole() {
    let right = Rect::new(200.0, 220.0, 250.0, 280.0);
    for (op, blue_in_front, want, fill, bounds) in [
        ("pathfinder.add", true, 13_000.0, BLUE, Rect::new(100.0, 200.0, 250.0, 300.0)),
        ("pathfinder.add", false, 13_000.0, RED, Rect::new(100.0, 200.0, 250.0, 300.0)),
        ("pathfinder.subtract", false, 3_000.0, BLUE, right),
        ("pathfinder.minusBack", true, 3_000.0, BLUE, right),
    ] {
        let got = blue_and_clipped_red(op, blue_in_front, Paint::None);
        assert_eq!(got.len(), 1, "{op}: {got:?}");
        assert!(got[0].0 == Some(fill) && (got[0].1 - want).abs() < 0.5 && near(got[0].2, bounds), "{op}: {got:?}");
    }
}

/// The operations that keep the pieces of the members apart take what a nested clip group shows, with no
/// piece of a clipping path that has no fill. The members hide a filled one here.
#[test]
fn the_other_operations_take_what_a_nested_clip_group_shows() {
    let cut_red = Rect::new(100.0, 200.0, 150.0, 300.0);
    let shared = Rect::new(125.0, 220.0, 150.0, 280.0);
    let past = Rect::new(150.0, 220.0, 250.0, 280.0);
    let blue = Rect::new(125.0, 220.0, 250.0, 280.0);
    let divided = |front: Color| vec![(front, 1_500.0, shared), (BLUE, 6_000.0, past), (RED, 3_500.0, cut_red)];
    for (op, blue_in_front, want) in [
        ("pathfinder.divide", true, divided(BLUE)),
        ("pathfinder.divide", false, divided(RED)),
        ("pathfinder.trim", true, vec![(BLUE, 7_500.0, blue), (RED, 3_500.0, cut_red)]),
        ("pathfinder.trim", false, vec![(RED, 5_000.0, cut_red), (BLUE, 6_000.0, past)]),
        ("pathfinder.merge", true, vec![(BLUE, 7_500.0, blue), (RED, 3_500.0, cut_red)]),
        ("pathfinder.crop", true, vec![(RED, 1_500.0, shared)]),
        // Crop crops to the clipping path of the clip group in front, and keeps the red that it shows.
        ("pathfinder.crop", false, vec![(RED, 5_000.0, cut_red)]),
    ] {
        for clip_fill in [Paint::None, Paint::solid(GREEN)] {
            let got = blue_and_clipped_red(op, blue_in_front, clip_fill.clone());
            assert_eq!(got.len(), want.len(), "{op}, blue in front {blue_in_front}, {clip_fill:?}: {got:?}");
            for (fill, area, bounds) in &want {
                let found = got.iter().any(|(f, a, b)| *f == Some(*fill) && (a - area).abs() < 0.5 && near(*b, *bounds));
                assert!(found, "{op}, blue in front {blue_in_front}, {clip_fill:?}: {fill:?} {area} in {got:?}");
            }
        }
    }
    // The mixes blend the fill of the shared piece.
    for op in ["pathfinder.hardMix", "pathfinder.softMix"] {
        let got = blue_and_clipped_red(op, true, Paint::None);
        assert_eq!(got.len(), 3, "{op}: {got:?}");
        for (area, bounds) in [(1_500.0, shared), (6_000.0, past), (3_500.0, cut_red)] {
            assert!(got.iter().any(|(_, a, b)| (a - area).abs() < 0.5 && near(*b, bounds)), "{op}: {area} in {got:?}");
        }
    }
}

/// Outline draws the edges of what a nested clip group shows, the edge that its clipping path cuts
/// included.
#[test]
fn outline_takes_the_edges_of_what_a_nested_clip_group_shows() {
    let clip = rect_node(1, Rect::new(100.0, 200.0, 150.0, 300.0), Paint::None);
    let red = rect_node(2, Rect::new(100.0, 200.0, 200.0, 300.0), Paint::solid(RED));
    let g = Node::group(NodeId(10), vec![Arc::new(clip_group(3, clip, vec![red]))]);
    let out = pathfinder_children(None, &with_effect(g, effect("pathfinder.outline", serde_json::json!({}))), None).unwrap();
    let bounds = out.iter().filter_map(|n| n.geometric_bounds()).reduce(|a, b| a.union(b)).unwrap();
    assert!(near(bounds, Rect::new(100.0, 200.0, 150.0, 300.0)), "{out:?}");
}

/// A clip group at any depth of plain groups and a clipping layer take part as what they show, and so
/// does the art of a symbol instance that clips.
#[test]
fn a_clipping_layer_and_a_deeper_clip_group_take_part_as_what_they_show() {
    let mut instance = half_shown();
    instance.extras_mut().instance_art = true;
    for member in [half_shown(), half_shown_layer(), Node::group(NodeId(12), vec![Arc::new(half_shown())]), instance] {
        let (got, bounds) = combined(vec![Arc::new(member)], "pathfinder.trim");
        assert!((got - 50.0).abs() < 0.01, "{got}");
        assert!(near(bounds.unwrap(), Rect::new(5.0, 0.0, 10.0, 10.0)), "{bounds:?}");
    }
}

/// The part of a member that a clip group in a clip group shows is where both clipping paths are.
#[test]
fn a_clip_group_in_a_nested_clip_group_takes_part_as_what_both_show() {
    // The inner clipping path covers 5 to 15 and the outer one 0 to 10. The square covers 8 to 18.
    let inner = clip_group(12, bare_sq(6, 5.0), vec![sq(5, 8.0, Color::BLACK)]);
    let (got, bounds) = combined(vec![Arc::new(clip_group(11, bare_sq(4, 0.0), vec![Arc::new(inner)]))], "pathfinder.divide");
    assert!((got - 20.0).abs() < 0.01, "{got}");
    assert!(near(bounds.unwrap(), Rect::new(8.0, 0.0, 10.0, 10.0)), "{bounds:?}");
}

/// Each of two nested effects takes the clip groups among its own members by its own operation.
#[test]
fn nested_operations_each_take_a_clip_group_their_own_way() {
    let inner = |op: &str| Arc::new(with_effect(Node::group(NodeId(12), vec![Arc::new(half_shown())]), effect(op, serde_json::json!({}))));
    // Add takes the clipping path, 0 to 10, and the whole square, 5 to 15.
    for (outer, inner_op, want) in [("pathfinder.divide", "pathfinder.add", 150.0), ("pathfinder.add", "pathfinder.divide", 50.0)] {
        let (got, _) = combined(vec![inner(inner_op)], outer);
        assert!((got - want).abs() < 0.01, "{inner_op} in {outer}: {got}");
    }
    // What the inner effect leaves is cut by a clip group around it.
    let around = clip_group(13, bare_sq(6, 0.0), vec![inner("pathfinder.add")]);
    let (got, _) = combined(vec![Arc::new(around)], "pathfinder.divide");
    assert!((got - 100.0).abs() < 0.01, "{got}");
}

/// A nested clipping layer with a Pathfinder effect of its own takes part as all the shapes that the
/// effect leaves, which do not clip each other. Trap leaves the members, which the layer still clips.
#[test]
fn a_nested_clipping_layers_own_pathfinder_result_takes_part_whole() {
    for (op, want) in [("pathfinder.add", 150.0), ("pathfinder.divide", 150.0), (crate::trap::TRAP, 50.0)] {
        let (got, _) = combined(vec![Arc::new(with_effect(half_shown_layer(), effect(op, serde_json::json!({}))))], "pathfinder.trim");
        assert!((got - want).abs() < 0.01, "{op}: {got}");
    }
}

/// A clip group that shows nothing takes no part: Crop then crops to the member behind it.
#[test]
fn a_nested_clip_group_that_shows_nothing_takes_no_part() {
    let hidden = Arc::new(clip_group(11, bare_sq(4, 0.0), vec![sq(5, 30.0, Color::BLACK)]));
    assert!(shown(&hidden).is_empty());
    let (got, _) = combined(vec![sq(1, 0.0, RED), sq(2, 5.0, BLUE), hidden], "pathfinder.crop");
    assert!((got - 50.0).abs() < 0.01, "{got}");
}

/// A clipping path that clips by nothing hides its members.
#[test]
fn an_empty_clipping_path_leaves_nothing_of_a_nested_clip_group() {
    let clip = Arc::new(Node::path(NodeId(4), PathData::default(), Appearance::default()));
    assert!(shown(&clip_group(11, clip, vec![sq(5, 5.0, Color::BLACK)])).is_empty());
}

/// Crop crops to the clipping path of a clip group only when nothing that shows is in front of it, also
/// in the same nested group.
#[test]
fn crop_takes_the_clipping_path_of_a_clip_group_in_front() {
    let clipped = || Arc::new(half_shown());
    let beside = |front: Arc<Node>| Arc::new(Node::group(NodeId(12), vec![clipped(), front]));
    let hidden = Arc::new(clip_group(13, bare_sq(6, 30.0), vec![sq(7, 50.0, BLUE)]));
    let around = Arc::new(clip_group(14, bare_sq(8, 7.0), vec![clipped()]));
    // The clipping path covers 0 to 10 and shows its square from 5. The red square behind covers 0 to 10.
    for (what, front, want) in [
        ("the clip group", clipped(), 100.0),
        ("a square in front", beside(sq(3, 8.0, BLUE)), 20.0),
        ("a hidden square in front", beside(hidden), 100.0),
        ("a clip group around it", around, 30.0),
    ] {
        let (got, _) = combined(vec![sq(1, 0.0, RED), front], "pathfinder.crop");
        assert!((got - want).abs() < 0.01, "{what}: {got}, not {want}");
    }
}

/// Crop does not crop to a clipping path whose art a clip group around it hides.
#[test]
fn crop_leaves_out_the_clipping_path_of_a_hidden_clip_group() {
    let hidden = clip_group(14, bare_sq(8, 90.0), vec![Arc::new(half_shown())]);
    let (got, _) = combined(vec![sq(1, 0.0, RED), sq(2, 6.0, BLUE), Arc::new(hidden)], "pathfinder.crop");
    // The blue square in front crops red to what is from 6 to 10.
    assert!((got - 40.0).abs() < 0.01, "{got}");
}

/// Crop leaves nothing when the only member of the front clip group is emptied by its own effect.
#[test]
fn crop_leaves_nothing_when_effects_empty_the_only_clipped_member() {
    let inset = effect("path.offsetPath", serde_json::json!({"offset": -10}));
    let empty = Arc::new(with_effect((*sq(5, 0.0, Color::BLACK)).clone(), inset));
    let clipped = Arc::new(clip_group(11, bare_sq(4, 0.0), vec![empty]));
    assert_eq!(combined(vec![sq(1, 0.0, RED), clipped], "pathfinder.crop"), (0.0, None));
}

/// The fills in a clipping path that is a group are not drawn, so they give no piece.
#[test]
fn the_fills_in_a_clipping_group_give_no_piece() {
    let grouped = |members| Arc::new(Node::group(NodeId(13), members));
    let filled = clip_group(11, grouped(vec![sq(4, 0.0, GREEN)]), vec![sq(5, 5.0, RED)]);
    let bare = clip_group(11, grouped(vec![bare_sq(4, 0.0)]), vec![sq(5, 5.0, RED)]);
    let areas = |n: &Node| shown(n).iter().map(area).collect::<Vec<_>>();
    assert_eq!(areas(&filled).len(), 1);
    assert_eq!(areas(&filled), areas(&bare));
}

/// The fill of the clipping path takes part behind the members, as the canvas draws it. Without a fill
/// the clipping path is no shape, with a stroke either.
#[test]
fn a_nested_clip_groups_clipping_path_takes_part_only_with_a_fill() {
    let stroked = Arc::new(with_black_stroke((*bare_sq(4, 0.0)).clone()));
    for (clip, ids) in [(sq(4, 0.0, GREEN), vec![4, 5]), (stroked, vec![5]), (bare_sq(4, 0.0), vec![5])] {
        let got = shown(&clip_group(11, clip, vec![sq(5, 5.0, RED)]));
        assert_eq!(got.iter().map(|l| l.id).collect::<Vec<_>>(), ids.into_iter().map(NodeId).collect::<Vec<_>>(), "{got:?}");
    }
}

/// The own fill of a nested clip group stays inside its clipping path when an effect of the fill draws
/// it larger.
#[test]
fn a_nested_clip_groups_own_fill_with_an_effect_is_cut_to_the_clip() {
    let mut clipped = with_green_fill(half_shown());
    clipped.appearance.items[0].effects_mut().push(offset_10());
    let (got, bounds) = combined(vec![Arc::new(clipped)], "pathfinder.trim");
    assert!((got - 100.0).abs() < 0.05, "{got}");
    assert!(near(bounds.unwrap(), Rect::new(0.0, 0.0, 10.0, 10.0)), "{bounds:?}");
}

/// The strokes of a clipping type are drawn beside its clip group once a geometry effect of the group is
/// applied. They add no shape there either.
#[test]
fn the_strokes_beside_a_nested_clip_group_of_type_add_no_shape() {
    if skip_without_craft_fonts() {
        return;
    }
    let mut text = type_h();
    let region = crate::clip::clip_outline(&text).unwrap();
    let NodeKind::Text(t) = &mut text.kind else { panic!("text fixture") };
    for r in &mut t.runs {
        (r.style.stroke, r.style.stroke_width) = (Paint::solid(Color::BLACK), 2.0);
    }
    let art = rect_node(3, Rect::new(0.0, 0.0, 200.0, 100.0), Paint::solid(RED));
    let clipped = with_effect(clip_group(5, Arc::new(text), vec![art]), effect("distort.transform", serde_json::json!({"moveH": 20})));
    let g = with_effect(Node::group(NodeId(10), vec![Arc::new(clipped)]), effect("pathfinder.trim", serde_json::json!({})));
    let out = pathfinder_children(None, &g, None).unwrap();
    assert!(!out.is_empty());
    assert!(out.iter().all(|n| top_painting_fill(&n.appearance).is_some()), "{out:?}");
    let red = out.iter().filter(|n| top_painting_fill(&n.appearance).and_then(|i| i.paint().color()) == Some(RED));
    let (got, want): (f64, f64) = (red.map(|n| area(n)).sum(), po::area(&PathData::from_bezpath(&region.0), region.1).abs());
    assert!(want > 1.0 && (got - want).abs() < 0.01 * want, "{got}, not {want}");
}

/// Divide cuts along the parts of an open contour that a nested clip group shows. The other operations
/// take the part that is shown of the area the contour fills.
#[test]
fn an_open_contour_in_a_nested_clip_group_is_cut_to_the_parts_its_clip_shows() {
    // Two lines across the clipping path, 0 to 10, joined to the right of it.
    let line = [(-5.0, 2.0), (15.0, 2.0), (15.0, 8.0), (-5.0, 8.0)].map(|(x, y)| Point::new(x, y));
    let clipped = clip_group(11, bare_sq(4, 0.0), vec![stroked_line(5, SubPath::polyline(&line, false))]);
    let (cut, _) = operands_of(&clipped, PathfinderOp::Divide, crate::SYMBOL_ART_MAX_NODES);
    assert_eq!(cut.len(), 1, "{cut:?}");
    let parts = &cut[0].path_data().unwrap().subpaths;
    assert_eq!(parts.len(), 2, "{parts:?}");
    for (part, y) in parts.iter().zip([2.0, 8.0]) {
        assert!(!part.closed, "{part:?}");
        assert!(near(PathData::single(part.clone()).bounds().unwrap(), Rect::new(0.0, y, 10.0, y)), "{part:?}");
    }
    let filled = shown(&clipped);
    assert_eq!(filled.len(), 1, "{filled:?}");
    assert!((area(&filled[0]) - 60.0).abs() < 0.01, "{filled:?}");
}

/// Divide takes the area that a fill gives an open contour in a nested clip group, cut to the clip.
#[test]
fn divide_takes_the_shown_area_of_a_filled_open_contour_in_a_nested_clip_group() {
    let line = [(-5.0, 2.0), (15.0, 2.0), (15.0, 8.0), (-5.0, 8.0)].map(|(x, y)| Point::new(x, y));
    let clipped = |closed: bool| {
        let member = Node::path(NodeId(5), PathData::single(SubPath::polyline(&line, closed)), black());
        clip_group(11, bare_sq(4, 0.0), vec![Arc::new(member)])
    };
    let (cut, _) = operands_of(&clipped(false), PathfinderOp::Divide, crate::SYMBOL_ART_MAX_NODES);
    assert_eq!(cut.len(), 1, "{cut:?}");
    let parts = &cut[0].path_data().unwrap().subpaths;
    assert!(parts.len() == 1 && parts[0].closed, "{parts:?}");
    assert!((area(&cut[0]) - 60.0).abs() < 0.01, "{parts:?}");

    // The edge that closes it counts in the budget, as the same edge of a closed contour does.
    let least = |closed: bool| (0..200).find(|&left| !operands_of(&clipped(closed), PathfinderOp::Divide, left).1);
    let open = least(false);
    assert!(open.is_some_and(|left| left > 0) && open == least(true), "{open:?}");
}

/// A filled open contour that goes back along itself has no area, and the part of it that a nested clip
/// group shows gets none in Divide either.
#[test]
fn divide_gives_no_area_to_the_shown_part_of_a_filled_contour_without_one() {
    // The part inside the clipping path, 0 to 10, has a corner, which would enclose a triangle once closed.
    let back = [(2.0, 2.0), (8.0, 2.0), (8.0, 15.0), (8.0, 2.0)].map(|(x, y)| Point::new(x, y));
    let fill = Appearance::basic(Paint::solid(super::BLUE), Paint::None, 0.0);
    let member = Node::path(NodeId(5), PathData::single(SubPath::polyline(&back, false)), fill);
    let clipped = clip_group(11, bare_sq(4, 0.0), vec![Arc::new(member)]);
    let members = vec![(*sq(1, 0.0, super::RED)).clone(), clipped];
    let (red, blue, _) = red_and_blue(&Document::new(100.0, 100.0), "pathfinder.divide", members);
    assert!((red - 100.0).abs() < 0.01 && blue == 0.0, "red {red}, blue {blue}");
}

fn stroked_line(id: u64, line: SubPath) -> Arc<Node> {
    Arc::new(Node::path(NodeId(id), PathData::single(line), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0)))
}

/// A straight line in a nested clip group is cut as a line, as it has no area. Divide cuts along the part
/// of an open one that is shown, and not along one that is closed back to its start, as in a plain group.
#[test]
fn a_straight_line_in_a_nested_clip_group_is_cut_as_a_line() {
    let line = |closed: bool| stroked_line(6, SubPath::polyline(&[Point::new(-5.0, 5.0), Point::new(15.0, 5.0)], closed));
    for (closed, pieces) in [(false, 2), (true, 1)] {
        let clipped = clip_group(11, bare_sq(4, 0.0), vec![line(closed)]);
        let got = shown(&clipped);
        assert_eq!(got.len(), 1, "closed {closed}: {got:?}");
        assert!(near(got[0].geometric_bounds().unwrap(), Rect::new(0.0, 5.0, 10.0, 5.0)), "closed {closed}: {got:?}");
        let members = vec![sq(1, 0.0, Color::BLACK), Arc::new(clipped)];
        let g = with_effect(Node::group(NodeId(10), members), effect("pathfinder.divide", serde_json::json!({})));
        let out = pathfinder_children(None, &g, None).unwrap();
        assert_eq!(out.len(), pieces, "closed {closed}: {out:?}");
    }
    // In clip groups inside each other a closed line stays one line.
    let inner = clip_group(11, bare_sq(4, 0.0), vec![line(true)]);
    let got = shown(&clip_group(12, bare_sq(5, 5.0), vec![Arc::new(inner)]));
    assert_eq!(got.len(), 1, "{got:?}");
    let parts = &got[0].path_data().unwrap().subpaths;
    assert!(parts.len() == 1 && parts[0].closed && parts[0].anchors.len() == 2, "{parts:?}");
    assert!(near(got[0].geometric_bounds().unwrap(), Rect::new(5.0, 5.0, 10.0, 5.0)), "{got:?}");
}

/// The closed contour through `points`.
fn contour(points: &[(f64, f64)]) -> SubPath {
    SubPath::polyline(&points.iter().map(|&(x, y)| Point::new(x, y)).collect::<Vec<_>>(), true)
}

/// A contour that fills nothing, as it goes twice around a square under the evenodd rule or goes
/// back along itself, still fills nothing in the parts of it that a nested clip group shows. A square
/// beside it in the same path keeps its area.
#[test]
fn a_contour_that_fills_nothing_fills_nothing_in_a_nested_clip_group() {
    let open = |points: &[(f64, f64)]| SubPath { closed: false, ..contour(points) };
    let twice = open(&[(-5.0, 2.0), (4.0, 2.0), (4.0, 8.0), (-5.0, 8.0)].repeat(2));
    let from_inside = open(&[(4.0, 2.0), (4.0, 8.0), (-5.0, 8.0), (-5.0, 2.0)].repeat(2));
    let back = open(&[(2.0, 2.0), (8.0, 2.0), (8.0, 15.0), (8.0, 2.0)]);
    let [a, b, c, d, e] = [(-5.0, 2.0), (2.0, 2.0), (8.0, 2.0), (8.0, 8.0), (2.0, 8.0)];
    let opposite = contour(&[a, b, c, d, e, b, a, b, e, d, c, b]);
    let beside = contour(&[(6.0, 2.0), (9.0, 2.0), (9.0, 8.0), (6.0, 8.0)]);
    for (subpaths, fill_rule, want) in [
        (vec![twice.clone()], FillRule::EvenOdd, 0.0),
        (vec![twice, beside], FillRule::EvenOdd, 18.0),
        (vec![from_inside], FillRule::EvenOdd, 0.0),
        (vec![back], FillRule::NonZero, 0.0),
        (vec![opposite], FillRule::NonZero, 0.0),
    ] {
        let mut member = Node::path(NodeId(5), PathData::new(subpaths), black());
        if let NodeKind::Path { rule, .. } = &mut member.kind {
            *rule = fill_rule;
        }
        let got = shown(&clip_group(11, bare_sq(4, 0.0), vec![Arc::new(member)]));
        assert_eq!(got.len(), 1, "{got:?}");
        let (path, rule) = geometry(&got[0]).unwrap();
        // An open contour is measured closed, as a fill closes it.
        let filled = po::area(&path, rule).abs();
        assert!((filled - want).abs() < 0.01, "{filled}, not {want}: {path:?}");
    }
}

/// The segment that closes an open member runs straight in a nested clip group too, whatever handles
/// the member's ends have, and the member is cut to that group's clip.
#[test]
fn the_closing_segment_of_an_open_member_is_straight_in_a_nested_clip() {
    // The clip shows x = -5 to 5 across the member's height. The straight closing edge is at x = 0.
    let mut member = SubPath::polyline(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)].map(|(x, y)| Point::new(x, y)), false);
    member.anchors[0].h_in = Point::new(-20.0, 0.0);
    member.anchors[3].h_out = Point::new(-20.0, 10.0);
    let member = Node::path(NodeId(5), PathData::single(member), black());
    let outline = contour(&[(5.0, -20.0), (5.0, 30.0), (-30.0, 30.0), (-30.0, 12.0), (-5.0, 12.0), (-5.0, -2.0), (-30.0, -2.0), (-30.0, -20.0)]);
    let clip = Node::path(NodeId(4), PathData::single(outline), Appearance::default());
    let got = shown(&clip_group(11, Arc::new(clip), vec![Arc::new(member)]));
    assert_eq!(got.len(), 1, "{got:?}");
    let b = got[0].geometric_bounds().unwrap();
    assert!(near(b, Rect::new(0.0, 0.0, 5.0, 10.0)), "{b:?}");
}

/// Each part of a line between two crossings with a clipping path counts in the budget of an operation,
/// as finding whether the clip shows it goes over the whole outline.
#[test]
fn the_parts_of_a_line_across_a_nested_clips_outline_count_in_the_budget() {
    // The clipping path has 100 notches, and the line goes through all of them.
    let mut outline: Vec<(f64, f64)> = (0..100).flat_map(|i| [(f64::from(i), 0.0), (f64::from(i) + 0.5, 8.0)]).collect();
    outline.extend([(100.0, 0.0), (100.0, 10.0), (0.0, 10.0)]);
    let clip = Arc::new(Node::path(NodeId(4), PathData::single(contour(&outline)), Appearance::default()));
    let line = SubPath::polyline(&[Point::new(-5.0, 4.0), Point::new(105.0, 4.0)], false);
    let clipped = clip_group(11, clip, vec![stroked_line(5, line)]);
    // The segments count for about 200 and the parts for more than 2,000.
    for (left, past, parts) in [(1_000, true, 1), (10_000, false, 101)] {
        let (out, spent) = operands_of(&clipped, PathfinderOp::Trim, left);
        assert_eq!(spent, past, "{left}");
        assert_eq!(out.len(), 1, "{left}");
        assert_eq!(out[0].path_data().unwrap().subpaths.len(), parts, "{left}");
    }
}

/// Twenty black squares, 0 to 10, in a clip group with the contours `outline` as its clipping path,
/// cut within a budget of `left`: the area each square takes part with, and whether the budget is spent.
fn twenty_clipped_squares(outline: Vec<SubPath>, left: u64) -> (Vec<f64>, bool) {
    let clip = Node::path(NodeId(4), PathData::new(outline), Appearance::default());
    let clipped = clip_group(11, Arc::new(clip), (0..20).map(|i| sq(20 + i, 0.0, Color::BLACK)).collect());
    let (out, spent) = operands_of(&clipped, PathfinderOp::Trim, left);
    let squares = out.iter().filter(|l| l.id != NodeId(4)).map(area).collect();
    (squares, spent)
}

/// All the segments of a clipping path that goes around a member count in the budget of an operation for
/// each member it cuts, not only the ones that cross the member.
#[test]
fn the_segments_of_a_nested_clip_around_its_members_count_in_the_budget() {
    // The clipping path shows the left half of each square. The 200 larger squares around it go one way
    // and the other in turn, so they add nothing to the region there.
    let mut outline = vec![contour(&[(-20.0, -20.0), (5.0, -20.0), (5.0, 30.0), (-20.0, 30.0)])];
    outline.extend((0..200).map(|i| {
        let r = 100.0 + f64::from(i);
        let mut corners = [(-r, -r), (r, -r), (r, r), (-r, r)];
        if i % 2 == 1 {
            corners.reverse();
        }
        contour(&corners)
    }));
    // Each square counts for a little over 800 segments, of which only one crosses it.
    let (_, spent) = twenty_clipped_squares(outline.clone(), 10_000);
    assert!(spent);
    let (areas, spent) = twenty_clipped_squares(outline, 30_000);
    assert!(!spent);
    assert_eq!(areas.len(), 20);
    assert!(areas.iter().all(|got| (got - 50.0).abs() < 0.01), "{areas:?}");
}

/// The parts of a clipping path that are all on one side of a member do not count as segments that the
/// member is cut with, and the member is cut to the same region: a jagged side of the contour that
/// crosses the member, and contours beside the member.
#[test]
fn the_parts_of_a_nested_clip_beside_its_members_do_not_fill_the_budget() {
    let mut jagged = vec![(-20.0, -20.0), (5.0, -20.0), (5.0, 30.0)];
    jagged.extend((0..4_000).map(|i| (-20.0 - f64::from(i % 2) * 5.0, 30.0 - f64::from(i) / 80.0)));
    let mut beside = vec![contour(&[(-20.0, -20.0), (5.0, -20.0), (5.0, 30.0), (-20.0, 30.0)])];
    beside.extend((0..2_000).map(|i| {
        let x = 100.0 + f64::from(i);
        contour(&[(x, 0.0), (x + 0.5, 0.0), (x + 0.5, 10.0), (x, 10.0)])
    }));
    for (name, outline) in [("a jagged side", vec![contour(&jagged)]), ("contours beside", beside)] {
        let (areas, spent) = twenty_clipped_squares(outline, 20_000);
        assert!(!spent, "{name}");
        assert_eq!(areas.len(), 20, "{name}");
        assert!(areas.iter().all(|got| (got - 50.0).abs() < 0.01), "{name}: {areas:?}");
    }
}

/// A clipping path of more segments than an operation takes in stops the operation, also when it goes
/// around the members without crossing them.
#[test]
fn a_nested_clip_of_too_many_segments_stops_the_operation() {
    for (count, past) in [(1_000, false), (PATHFINDER_MAX_SEGMENTS + 1, true)] {
        let turn = std::f64::consts::TAU / count as f64;
        let circle: Vec<(f64, f64)> = (0..count).map(|i| (100.0 * (turn * i as f64).cos(), 100.0 * (turn * i as f64).sin())).collect();
        let (areas, spent) = twenty_clipped_squares(vec![contour(&circle)], crate::SYMBOL_ART_MAX_NODES);
        assert_eq!(spent, past, "{count}");
        assert_eq!(areas.len(), 20, "{count}");
    }
}

/// An open contour of more segments than one search for crossings takes is cut to the clip of a nested
/// clip group, within the budget of the operation.
#[test]
fn a_long_open_contour_in_a_nested_clip_group_is_cut() {
    let points: Vec<Point> = (0..=12_000).map(|i| Point::new(-5.0 + 20.0 * f64::from(i) / 12_000.0, 5.0 + f64::from(i % 2))).collect();
    let clipped = clip_group(11, bare_sq(4, 0.0), vec![stroked_line(5, SubPath::polyline(&points, false))]);
    let (out, spent) = operands_of(&clipped, PathfinderOp::Divide, crate::SYMBOL_ART_MAX_NODES);
    assert!(!spent);
    assert_eq!(out.len(), 1);
    assert!(near(out[0].geometric_bounds().unwrap(), Rect::new(0.0, 5.0, 10.0, 6.0)), "{:?}", out[0].geometric_bounds());
}

/// A member that no part of a clipping path's outline is near takes part whole inside the path and not
/// at all outside it, and its segments do not count in the operation's budget. The clipping path here
/// has a notch at its upper right, which is outside it but within its bounds.
#[test]
fn a_member_clear_of_a_nested_clips_outline_is_not_cut() {
    let outline = contour(&[(0.0, 0.0), (50.0, 0.0), (50.0, 50.0), (100.0, 50.0), (100.0, 100.0), (0.0, 100.0)]);
    let clip = Arc::new(Node::path(NodeId(4), PathData::single(outline), Appearance::default()));
    for (x, want) in [(10.0, 100.0), (70.0, 0.0), (45.0, 50.0)] {
        let member = rect_node(5, Rect::new(x, 10.0, x + 10.0, 20.0), Paint::solid(Color::BLACK));
        // Only the member that the outline crosses counts, which a budget of one object has no room for.
        for (left, past) in [(crate::SYMBOL_ART_MAX_NODES, false), (1, want == 50.0)] {
            let (out, spent) = operands_of(&clip_group(11, clip.clone(), vec![member.clone()]), PathfinderOp::Trim, left);
            assert_eq!(spent, past, "{x}");
            let got: f64 = out.iter().map(area).sum();
            assert!(spent || (got - want).abs() < 0.01, "{x}: {got}");
        }
    }
}

/// A gradient fitted to a member of a nested clip group stays where the member has it when the clip
/// shows a part of the member.
#[test]
fn a_nested_clip_group_keeps_a_fitted_gradient_where_its_member_has_it() {
    let stops = vec![GradientStop::new(0.0, RED), GradientStop::new(1.0, BLUE)];
    let mut member = (*sq(5, 5.0, Color::BLACK)).clone();
    member.appearance.set_fill(Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops)))));
    let mut placed = member.clone();
    placed.pin_gradients();
    let got = shown(&clip_group(11, bare_sq(4, 0.0), vec![Arc::new(member)]));
    assert_eq!(got.len(), 1, "{got:?}");
    assert!((area(&got[0]) - 50.0).abs() < 0.01, "{got:?}");
    assert_eq!(got[0].appearance.fill_paint(), placed.appearance.fill_paint());
}

/// The effects that the painted fills of a member share reshape the member before a nested clip group
/// cuts it, as on the canvas.
#[test]
fn a_nested_clip_group_cuts_a_member_as_its_fills_effect_draws_it() {
    let moved = sq_with_fill_effect(5, -20.0, effect("distort.transform", serde_json::json!({"moveH": 25})));
    let (got, bounds) = combined(vec![Arc::new(clip_group(11, bare_sq(4, 0.0), vec![moved]))], "pathfinder.trim");
    assert!((got - 50.0).abs() < 0.01, "{got}");
    assert!(near(bounds.unwrap(), Rect::new(5.0, 0.0, 10.0, 10.0)), "{bounds:?}");
}
