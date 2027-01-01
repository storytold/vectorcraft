//! Revolve (Classic)'s side as one surface for each part of the profile between corner anchors.
use super::*;
use crate::{MAP_RUNS, MAX_RUN_SURFACES, SIDE_STAYS_WHOLE, split_side_map};

/// A horizontal line out from the axis, then a wall 80 pt high, 40 pt from it.
const FOOT_AND_WALL: &str = "M0 0 L40 0 L40 80";

fn path(data: &str) -> PathData {
    PathData::from_bezpath(&BezPath::from_svg(data).unwrap())
}

fn gray() -> Color {
    Color::rgb(0.5, 0.5, 0.5)
}

/// A gray outline of `data`, for a member of a group.
fn line(id: u64, data: &str) -> Arc<Node> {
    Arc::new(Node::path(NodeId(id), path(data), Appearance::basic(Paint::None, Paint::solid(gray()), 1.0)))
}

/// `n` with a Revolve (Classic) seen straight on with No Shading and `extra` parameters.
fn revolved(mut n: Node, extra: Value) -> Node {
    let mut p = json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0, "surface": "none"});
    p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    n.appearance.effects.push(crate::new_effect(CLASSIC_REVOLVE, &p).unwrap());
    n
}

fn outlined(data: &str, extra: Value) -> Node {
    revolved((*line(7, data)).clone(), extra)
}

/// A filled 40 × 80 rectangle that touches the axis.
fn block(extra: Value) -> Node {
    revolved(square(7, Rect::new(0.0, 0.0, 40.0, 80.0), gray()), extra)
}

/// Each surface's kind, width and height, the sizes to a hundredth of a point.
fn listed(n: &Node) -> Vec<(SurfaceKind, f64, f64)> {
    let round = |v: f64| (v * 100.0).round() / 100.0;
    surfaces(n).iter().map(|s| (s.kind, round(s.width), round(s.height))).collect()
}

fn walls(n: &Node) -> usize {
    surfaces(n).iter().filter(|s| s.kind == SurfaceKind::Wall).count()
}

fn drawn(n: &Node) -> Node {
    crate::revolve_art_in(Some(&document()), n).unwrap()
}

/// The bounds of the "Corner" symbol where `art` draws it.
fn corner_bounds(art: &Node) -> Rect {
    bounds_of(&[filled(art, RED), filled(art, BLUE), filled(art, GREEN)].concat())
}

fn on_runs(maps: Value) -> Value {
    json!({"mapArt": maps, "mapRuns": true})
}

fn with(mut p: Value, extra: Value) -> Value {
    p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    p
}

#[test]
fn a_profile_lists_a_surface_for_each_part_between_corners_and_each_cut_face() {
    let wall = SurfaceKind::Wall;
    assert_eq!(listed(&outlined(FOOT_AND_WALL, json!({}))), [(wall, 251.33, 40.0), (wall, 251.33, 80.0)]);
    // The side of the block that lies on the axis sweeps nothing.
    assert_eq!(walls(&block(json!({}))), 3);
    assert_eq!(walls(&block(json!({"offset": 50}))), 4);
    let half = listed(&block(json!({"angle": 180, "cap": true})));
    let (front, back) = (SurfaceKind::End(PlanarFace::Front), SurfaceKind::End(PlanarFace::Back));
    assert_eq!(half[3..], [(back, 40.0, 80.0), (front, 40.0, 80.0)]);
    assert_eq!(listed(&block(json!({"angle": 180, "cap": false}))), half[..3]);
    // A profile on the axis sweeps no surface.
    assert_eq!(listed(&outlined("M0 0 L0 80", json!({}))), []);
}

#[test]
fn the_numbers_run_on_through_a_group_and_a_compound_path() {
    let pair = "M20 0 L60 0 L60 80 L20 80 Z M20 100 L60 100 L60 120 L20 120 Z";
    assert_eq!(walls(&outlined(pair, json!({"offset": 10}))), 8);
    let group = |extra: Value| {
        let member = |id: u64, y: f64| Arc::new(square(id, Rect::new(20.0, y, 60.0, y + 40.0), gray()));
        revolved(Node::group(NodeId(7), vec![member(8, 0.0), member(9, 100.0)]), with(extra, json!({"offset": 10, "angle": 180, "cap": false})))
    };
    assert_eq!(walls(&group(json!({}))), 8);
    // The outer wall of a member is the one with the largest radius that is 40 pt high.
    let outer: Vec<usize> = {
        let list = surfaces(&group(json!({})));
        let widest = list.iter().map(|s| s.width).fold(0.0, f64::max);
        (0..list.len()).filter(|k| (list[*k].width - widest).abs() < 1e-6 && (list[*k].height - 40.0).abs() < 1e-6 && list[*k].visible).collect()
    };
    assert_eq!(outer.len(), 2);
    for (k, middle) in outer.iter().zip([20.0, 120.0]) {
        let art = drawn(&group(on_runs(corners_on(&[k + 1]))));
        let at = corner_bounds(&art).center();
        assert!((at.y - middle).abs() < 1.0, "surface {} is drawn at {at:?}", k + 1);
    }
}

#[test]
fn a_map_lies_on_its_own_part_the_right_way_round_whichever_way_the_path_runs() {
    let half = json!({"angle": 180, "cap": false});
    for (data, wall, foot) in [(FOOT_AND_WALL, 2, 1), ("M40 80 L40 0 L0 0", 1, 2)] {
        let art = drawn(&outlined(data, with(on_runs(corners_on(&[wall])), half.clone())));
        // Half a sweep has its middle in front: the art is at the middle of the wall.
        assert!(handedness(&art) > 0.0, "{data}");
        let at = corner_bounds(&art).center();
        assert!(at.distance(Point::new(0.0, 40.0)) < 1.0, "{data}: {at:?}");
        // The foot is seen edge on, so its map draws nothing.
        assert!(filled(&drawn(&outlined(data, with(on_runs(corners_on(&[foot])), half.clone()))), RED).is_empty(), "{data}");
    }
}

#[test]
fn the_two_cut_faces_take_art_that_reads_the_right_way_round() {
    let cut = |rotation: f64, surface: usize| {
        let p = with(on_runs(corners_on(&[surface])), json!({"angle": 180, "cap": true, "rotationY": rotation}));
        drawn(&block(p))
    };
    let at = [4, 5].map(|surface| {
        let art = cut(180.0, surface);
        assert!(handedness(&art) > 0.0, "surface {surface}");
        // From the front the cut faces show their insides.
        assert!(filled(&cut(0.0, surface), RED).is_empty(), "surface {surface}");
        corner_bounds(&art).center()
    });
    // They lie on either side of the axis.
    assert!(at[0].x * at[1].x < 0.0 && at.iter().all(|p| (p.x.abs() - 20.0).abs() < 1e-6 && (p.y - 40.0).abs() < 1e-6), "{at:?}");
}

#[test]
fn mapped_art_on_a_cut_face_counts_again_for_each_facet() {
    let profile = (0..26).fold(String::new(), |d, i| {
        let y = i * 4;
        format!("{d}M0 {y} L40 {y} L40 {} L0 {} Z ", y + 2, y + 2)
    });
    let mut n = revolved(
        Node::path(NodeId(7), path(&profile), Appearance::basic(Paint::solid(gray()), Paint::None, 0.0)),
        json!({"angle": 180, "rotationY": 180, "perspectiveAngle": 30}),
    );
    let surface = surfaces(&n).iter().position(|s| s.visible && matches!(s.kind, SurfaceKind::End(_))).unwrap() + 1;

    // Perspective divides each curve into eight pieces.
    let symbol = |curves| {
        let mut art = BezPath::new();
        art.move_to((0.0, 0.0));
        let step = 40.0 / f64::from(curves);
        for i in 0..curves {
            let x = f64::from(i) * step;
            art.curve_to((x, 0.25), (x + 0.01, -0.25), (x + step, 0.0));
        }
        art.line_to((40.0, 102.0));
        art.line_to((0.0, 102.0));
        art.close_path();
        let mut doc = document();
        let mark = doc.symbols.iter_mut().find(|s| s.name == "Mark").unwrap();
        mark.art = Arc::new(Node::path(NodeId(0), PathData::from_bezpath(&art), Appearance::basic(Paint::solid(RED), Paint::None, 0.0)));
        doc
    };
    let p = with(n.appearance.effects[0].params.clone(), on_runs(json!([{"surface": surface, "symbol": "Mark"}])));
    n.appearance.effects[0].params = p.clone();
    let check = |doc: &Document| validate_three_d_in(Some(doc), &n, CLASSIC_REVOLVE, &p);
    let count = |doc: &Document| filled(&crate::revolve_art_in(Some(doc), &n).unwrap(), RED).len();
    let within = symbol(1500);
    assert_eq!(check(&within), Ok(()));
    assert_eq!(count(&within), 26);
    let mut past = symbol(3000);
    assert!(check(&past).unwrap_err().contains("mapped art is too complex"));
    assert_eq!(count(&past), 0);
    assert!(crate::try_whole_effects(|| crate::expand_leaf(&mut past, &n, &mut |_, _, _, _| None)).is_err());

    let mut stored = n.appearance.effects.pop().unwrap();
    stored.params["mapArt"] = json!([]);
    let item = n.appearance.items.iter().position(crate::paints).unwrap();
    n.appearance.items[item].effects_mut().push(stored);
    let check_item = |doc: &Document, params: &Value| validate_three_d_at_in(Some(doc), &n, CLASSIC_REVOLVE, params, (Some(item), 0));
    assert_eq!(check_item(&within, &p), Ok(()));
    assert!(check_item(&past, &p).unwrap_err().contains("mapped art is too complex"));

    let mut legacy = p;
    legacy.as_object_mut().unwrap().remove("perspectiveAngle");
    legacy["perspective"] = json!(4.0 * 15.0_f64.to_radians().sin() / 3.0_f64.sqrt());
    assert!(check_item(&past, &legacy).unwrap_err().contains("mapped art is too complex"));
}

#[test]
fn turning_the_view_changes_what_is_seen_and_not_the_numbers() {
    let list = |x: f64| surfaces(&outlined(FOOT_AND_WALL, json!({"rotationX": x})));
    let (above, below) = (list(35.0), list(-35.0));
    let flat = |l: &[MapSurface]| l.iter().map(|s| (s.kind, s.width, s.height)).collect::<Vec<_>>();
    assert_eq!(flat(&above), flat(&below));
    assert_ne!(above[0].visible, below[0].visible, "the foot faces the viewer from one side only");
    assert!(above[1].visible && below[1].visible);
    assert!(above.iter().chain(&below).all(|s| s.visible != s.outline.is_empty()));
}

#[test]
fn the_outline_of_a_surface_leaves_out_the_edges_inside_it() {
    let list = surfaces(&outlined("M40 0 L40 80", json!({"angle": 180, "cap": false, "offset": 40})));
    assert_eq!(list.len(), 1);
    let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
    for [a, b] in &list[0].outline {
        let level = near(a.y, b.y) && (near(a.y, 0.0) || near(a.y, 80.0));
        let side = near(a.x, b.x) && near(a.x.abs(), 40.0);
        assert!(level || side, "{a:?} to {b:?} is inside the wall");
    }
    assert!(list[0].outline.len() > 4);
}

#[test]
fn the_outline_of_a_cut_face_goes_round_its_hole() {
    let frame = "M0 0 L40 0 L40 80 L0 80 Z M10 20 L10 60 L30 60 L30 20 Z";
    let n = revolved(
        Node::path(NodeId(7), path(frame), Appearance::basic(Paint::solid(gray()), Paint::None, 0.0)),
        json!({"angle": 180, "cap": true, "rotationY": 180}),
    );
    let cuts: Vec<MapSurface> = surfaces(&n).into_iter().filter(|s| matches!(s.kind, SurfaceKind::End(_))).collect();
    assert_eq!(cuts.len(), 2);
    for cut in &cuts {
        let of_hole = cut.outline.iter().filter(|[a, b]| [a, b].iter().all(|p| (19.0..61.0).contains(&p.y))).count();
        assert_eq!((cut.outline.len(), of_hole), (8, 4), "{:?}", cut.outline);
    }
}

/// A map saved before the side was split has no [`MAP_RUNS`]: it stays around the whole side. An
/// effect without a map lists its parts.
#[test]
fn a_map_without_the_mark_lies_around_the_whole_side() {
    let saved = outlined(FOOT_AND_WALL, json!({"mapArt": corners_on(&[1])}));
    let list = listed(&saved);
    assert_eq!(list.len(), 1);
    assert_eq!((list[0].0, list[0].2), (SurfaceKind::Side, 120.0));
    // The whole side's middle faces the viewer, 60 pt along the profile: 20 pt down the wall.
    let at = corner_bounds(&drawn(&saved)).center();
    assert!(at.distance(Point::new(0.0, 20.0)) < 1.0, "{at:?}");
    let unmapped = outlined(FOOT_AND_WALL, json!({"mapArt": [], "mapRuns": false}));
    assert_eq!(walls(&unmapped), 2);
    // A file can store the mark as a number: the maps then lie on the two parts.
    let marked = [json!(true), json!(1), json!(0)].map(|mark| walls(&outlined(FOOT_AND_WALL, json!({"mapArt": corners_on(&[1]), "mapRuns": mark}))));
    assert_eq!(marked, [2, 2, 0]);
}

#[test]
fn the_first_map_marks_the_parts_and_a_saved_map_keeps_its_side() {
    let map = |surface: usize| SurfaceMap::from_value(&json!({"surface": surface, "symbol": "Mark"})).unwrap();
    let new = crate::merged_params(CLASSIC_REVOLVE, &json!({}));
    let mapped = with_surface_map(&new, 2, Some(&map(2)));
    assert_eq!(mapped[MAP_RUNS], json!(true));
    let saved = crate::merged_params(CLASSIC_REVOLVE, &json!({"mapArt": [{"surface": 1, "symbol": "Corner"}]}));
    assert_eq!(with_surface_map(&saved, 1, Some(&map(1)))[MAP_RUNS], json!(false));
    // Extrude & Bevel has no such parameter.
    let solid = crate::merged_params(CLASSIC_EXTRUDE, &json!({}));
    assert!(with_surface_map(&solid, 1, Some(&map(1))).get(MAP_RUNS).is_none());
    let check = |id: &str, p: Value| validate_three_d_in(Some(&document()), &object(id, json!({})), id, &crate::merged_params(id, &p));
    assert!(check(CLASSIC_REVOLVE, json!({"mapRuns": 1})).is_err());
    assert_eq!(check(CLASSIC_REVOLVE, on_runs(corners_on(&[2]))), Ok(()));
}

/// An open zigzag of `parts` straight parts.
fn zigzag(parts: usize) -> String {
    (1..=parts).fold("M40 0".to_string(), |d, i| format!("{d} L{} {i}", 40 + i % 2))
}

#[test]
fn a_profile_past_the_most_parts_keeps_one_surface() {
    let list = |parts: usize| listed(&outlined(&zigzag(parts), json!({"angle": 90, "cap": false})));
    assert_eq!(list(MAX_RUN_SURFACES).len(), MAX_RUN_SURFACES);
    let past = list(MAX_RUN_SURFACES + 1);
    assert_eq!((past.len(), past[0].0), (1, SurfaceKind::Side));
    // Its map is drawn on that surface, and it cannot be split.
    let n = outlined(&zigzag(MAX_RUN_SURFACES + 1), with(on_runs(corners_on(&[1])), json!({"offset": 40})));
    assert!(!filled(&drawn(&n), RED).is_empty());
    let saved = outlined(&zigzag(MAX_RUN_SURFACES + 1), json!({"mapArt": corners_on(&[1])}));
    assert_eq!(split(&saved), Err(SIDE_STAYS_WHOLE.to_string()));
}

#[test]
fn a_whole_side_sweep_reports_its_face_limit() {
    // The full turn needs 2,561 straight segments times 64 steps, past 163,840 faces.
    let n = outlined(&zigzag(2561), json!({"angle": 360, "cap": false, "mapArt": corners_on(&[1])}));
    let why = map_surfaces_at_checked(Some(&document()), &n, None, 0).unwrap().unwrap_err();
    assert_eq!(why, "Revolve surface is too complex; reduce Segments or simplify the profile");
}

fn dense_nested_profile() -> Node {
    use craft_geom::{Anchor, AnchorKind, SubPath};

    // Subdivide the top edges of two nested rectangles without adding corners.
    let mut contours = Vec::new();
    for (near, far) in [(0.0, 4000.0), (100.0, 3900.0)] {
        let mut anchors = vec![Anchor::corner(Point::new(near, near))];
        for i in 1..3100 {
            let mut anchor = Anchor::corner(Point::new(near + (far - near) * f64::from(i) / 3100.0, near));
            anchor.kind = AnchorKind::Smooth;
            anchors.push(anchor);
        }
        anchors.extend([Anchor::corner(Point::new(far, near)), Anchor::corner(Point::new(far, far)), Anchor::corner(Point::new(near, far))]);
        contours.push(SubPath::new(anchors, true));
    }
    Node::path(NodeId(7), PathData::new(contours), Appearance::basic(Paint::solid(gray()), Paint::None, 1.0))
}

#[test]
fn a_numbered_sweep_reports_its_hole_search_limit() {
    let n = revolved(dense_nested_profile(), json!({"angle": 1, "cap": false}));
    let doc = document();
    assert!(crate::revolve_art_in(Some(&doc), &n).is_some());
    let why = map_surfaces_at_checked(Some(&doc), &n, None, 0).unwrap().unwrap_err();
    assert_eq!(why, "Revolve profile is too complex");
}

#[test]
fn a_numbered_sweep_past_its_hole_search_limit_draws_without_maps() {
    let profile = dense_nested_profile();
    let group = Node::group(NodeId(9), vec![line(8, "M100 4100 L100 4200"), Arc::new(profile.clone())]);
    let mut doc = document();
    for node in [profile, group] {
        let plain = revolved(node.clone(), json!({"angle": 1, "cap": false}));
        let mapped = revolved(node, with(on_runs(corners_on(&[1])), json!({"angle": 1, "cap": false})));
        let expected = filled(&drawn(&plain), gray());
        assert!(!expected.is_empty());
        let actual = drawn(&mapped);
        assert_eq!(filled(&actual, gray()).len(), expected.len());
        assert!([RED, BLUE, GREEN].into_iter().all(|color| filled(&actual, color).is_empty()));
        assert!(crate::try_whole_effects(|| crate::revolve_art_in(Some(&doc), &mapped)).is_err());
        let p = &mapped.appearance.effects[0].params;
        assert_eq!(validate_three_d_in(Some(&doc), &mapped, CLASSIC_REVOLVE, p).unwrap_err(), "Revolve profile is too complex");
        assert!(crate::three_d_meshes_to_export(&doc, [&mapped]).is_err());
        assert!(crate::try_whole_effects(|| crate::expand_leaf(&mut doc, &mapped, &mut |_, _, _, _| None)).is_err());
    }
}

fn crossing_bars(id: u64, count: u32) -> Arc<Node> {
    use craft_geom::{Anchor, AnchorKind, SubPath};

    let y = id as f64 * 100.0;
    let bar = |x0, y0, x1, y1| {
        let anchors =
            [(x0, y0), (x1, y0), (x1, y1), (x0, y1)].map(|(x, dy)| Anchor { kind: AnchorKind::Smooth, ..Anchor::corner(Point::new(x, y + dy)) });
        SubPath::new(anchors.to_vec(), true)
    };
    let contours = (0..count)
        .flat_map(|i| {
            let at = 2.0 + f64::from(i) * 2.0;
            [bar(at, 0.0, at + 1.0, 40.0), bar(0.0, at, 40.0, at + 1.0)]
        })
        .collect();
    Arc::new(Node::path(NodeId(id), PathData::new(contours), Appearance::basic(Paint::solid(gray()), Paint::None, 0.0)))
}

#[test]
fn crossing_profiles_share_the_numbered_sweep_limits() {
    let member = |id| crossing_bars(id, 18);
    let group = Node::group(NodeId(1), (2..9).map(member).collect());
    let p = json!({"angle": 1, "offset": 10, "cap": false, "rotationX": 23, "rotationY": 11});
    assert_eq!(walls(&revolved((*member(2)).clone(), p.clone())), 36);
    let plain = revolved(group.clone(), p.clone());
    let mapped = revolved(group.clone(), with(on_runs(corners_on(&[1])), p.clone()));
    let doc = document();
    let params = &mapped.appearance.effects[0].params;
    let why = "Revolve profile is too complex";
    assert_eq!(map_surfaces_at_checked(Some(&doc), &mapped, None, 0).unwrap().unwrap_err(), why);
    assert_eq!(validate_three_d_in(None, &mapped, CLASSIC_REVOLVE, params).unwrap_err(), why);
    assert_eq!(crate::revolve::revolve_face_paths(None, &mapped).err().as_deref(), Some(why));
    assert_eq!(crate::three_d_meshes_to_export(&doc, [&mapped]).err().as_deref(), Some(why));
    let mut hidden = mapped.clone();
    hidden.appearance.effects[0].params["mapInvisible"] = json!(true);
    assert_eq!(crate::three_d_meshes_to_export(&doc, [&hidden]).err().as_deref(), Some(why));

    let actual = drawn(&mapped);
    let expected = filled(&drawn(&plain), gray());
    assert!(!expected.is_empty());
    assert_eq!(filled(&actual, gray()).len(), expected.len());
    assert!([RED, BLUE, GREEN].into_iter().all(|color| filled(&actual, color).is_empty()));

    let mut mixed = mapped;
    for child in mixed.children_mut().unwrap().iter_mut().skip(1) {
        Arc::make_mut(child).appearance.items.clear();
    }
    let params = &mixed.appearance.effects[0].params;
    assert_eq!(validate_three_d_in(Some(&doc), &mixed, CLASSIC_REVOLVE, params), Ok(()));
    assert_eq!(walls(&mixed), 36);

    let longer = revolved(group, with(p, json!({"angle": 120, "segments": 48})));
    let why = map_surfaces_at_checked(Some(&doc), &longer, None, 0).unwrap().unwrap_err();
    assert_eq!(why, "Revolve surface is too complex; reduce Segments or simplify the profile");
}

fn with_axis_member(bars: u32, segments: u32) -> Node {
    let points: Vec<_> = (0..=segments).map(|i| Point::new(0.0, f64::from(i))).collect();
    let axis = PathData::new(vec![craft_geom::SubPath::polyline(&points, false)]);
    let axis = Arc::new(Node::path(NodeId(3), axis, Appearance::basic(Paint::None, Paint::solid(gray()), 1.0)));
    Node::group(NodeId(1), vec![crossing_bars(2, bars), axis])
}

#[test]
fn a_numbered_shadow_past_the_shared_face_limit_draws_without_maps() {
    // Crossings add kept faces. The axis member keeps faces without drawing any.
    let group = with_axis_member(4, 2480);
    let p = with(on_runs(corners_on(&[1])), json!({"angle": 360, "segments": 64, "cap": false, "shadow": true}));
    let mapped = revolved(group, p);
    let actual = drawn(&mapped);
    assert!(!filled(&actual, gray()).is_empty());
    assert!([RED, BLUE, GREEN].into_iter().all(|color| filled(&actual, color).is_empty()));
}

#[test]
fn surface_listing_counts_a_painted_member_on_the_axis() {
    // Crossings and axis points together exceed the sampled profile limit.
    let group = with_axis_member(8, 16000);
    let n = revolved(group, json!({"angle": 1, "cap": false}));
    let why = map_surfaces_at_checked(None, &n, None, 0).unwrap().unwrap_err();
    assert_eq!(why, "Revolve profile is too complex");
}

/// 1,200 nested squares have more parts than are listed, and finding the holes between them for a
/// surface for each part is past its limit. Their side takes a map as one surface, with no holes to
/// find.
#[test]
fn a_map_on_a_side_that_stays_whole_is_checked_as_it_is_drawn() {
    let nested = (0..1200).fold(String::new(), |d, i| {
        let (near, far) = (20.0 + f64::from(i) * 0.1, 400.0 - f64::from(i) * 0.1);
        format!("{d}M{near} {near} L{far} {near} L{far} {far} L{near} {far} Z ")
    });
    let n = line(7, &nested);
    let p = |maps: Value| crate::merged_params(CLASSIC_REVOLVE, &with(on_runs(maps), json!({"angle": 1, "cap": false})));
    let check = |p: &Value| validate_three_d_in(Some(&document()), &n, CLASSIC_REVOLVE, p);
    assert_eq!(check(&p(json!([]))), Ok(()));
    assert_eq!(check(&p(corners_on(&[1]))), Ok(()));
}

fn split(n: &Node) -> Result<Value, String> {
    split_side_map(Some(&document()), n, (None, Some(0)), &n.appearance.effects[0].params)
}

/// Splitting the whole side puts its map on the part under the art's center, where it was.
#[test]
fn a_split_side_keeps_its_art_in_place() {
    // 30 pt past the middle of the profile's 120 pt: 50 pt down the wall, 10 pt past its middle.
    let map = json!([{"surface": 1, "symbol": "Corner", "x": 12, "y": 30, "scaleX": 80, "rotation": 15}]);
    let saved = outlined(FOOT_AND_WALL, json!({"mapArt": map}));
    let p = split(&saved).unwrap();
    assert_eq!(p[MAP_RUNS], json!(true));
    let maps = surface_maps(&p);
    assert_eq!(maps.len(), 1);
    assert_eq!((maps[0].surface, maps[0].symbol.as_str(), maps[0].scale_x, maps[0].scale_y, maps[0].rotation), (2, "Corner", 80.0, 100.0, 15.0));
    assert!((maps[0].y - 10.0).abs() < 1e-3, "{:?}", maps[0]);
    let mut after = saved.clone();
    after.appearance.effects[0].params = p;
    let (before, after_art) = (corner_bounds(&drawn(&saved)), corner_bounds(&drawn(&after)));
    let moved = before.origin().distance(after_art.origin()).max((before.size() - after_art.size()).to_vec2().hypot());
    assert!(moved < 0.05, "{before:?} became {after_art:?}");
    assert!(split(&after).is_err(), "it is split already");
    assert!(split(&outlined(FOOT_AND_WALL, json!({}))).is_err(), "no art is mapped");
}

#[test]
fn a_split_side_refuses_an_offset_outside_the_map_range() {
    let map = json!({"surface": 1, "symbol": "Corner", "y": -500000});
    for (angle, coordinate) in [(360, "x"), (180, "y")] {
        let saved = outlined("M0 0 L4000000 0 L4000000 4000000", json!({"angle": angle, "cap": false, "mapArt": [map]}));
        let before = &saved.appearance.effects[0].params;
        assert_eq!(surface_maps(before).len(), 1);
        assert_eq!(split(&saved), Err(format!("`mapArt` {coordinate} must be a number from -1000000 to 1000000")));
        assert_eq!(before[MAP_ART], json!([map]));
        assert!(!crate::maps_runs(before));
    }
}

#[test]
fn a_split_side_requires_a_map_only_on_surface_one() {
    let saved = |surfaces: &[usize]| outlined(FOOT_AND_WALL, json!({"mapArt": corners_on(surfaces)}));
    let past = saved(&[2]);
    assert_eq!(split(&past), Err("The whole side has no mapped art".into()));
    assert_eq!(surface_maps(&past.appearance.effects[0].params)[0].surface, 2);
    let with_extra = saved(&[1, 2, 3]);
    assert_eq!(split(&with_extra), Err("Remove the maps past surface 1 before splitting the side".into()));
    assert_eq!(with_extra.appearance.effects[0].params[MAP_ART], corners_on(&[1, 2, 3]));
}

#[test]
fn a_split_side_of_a_group_counts_the_members_before_it() {
    let members = vec![line(8, "M20 0 L20 10 L25 10"), line(9, "M30 20 L30 120")];
    let saved = revolved(Node::group(NodeId(7), members), json!({"mapArt": corners_on(&[1]), "offset": 40}));
    // The whole side is that of the longest profile, the second member, after the two parts of the first.
    assert_eq!(surface_maps(&split(&saved).unwrap())[0].surface, 3);
}

#[test]
fn invisible_geometry_leaves_out_the_parts_of_every_member() {
    let group = |invisible: bool| {
        let members = vec![line(8, "M20 0 L20 40"), line(9, "M40 60 L40 100 L20 100")];
        let p = json!({"angle": 180, "cap": false, "mapInvisible": invisible, "offset": 40});
        drawn(&revolved(Node::group(NodeId(7), members), with(on_runs(corners_on(&[1])), p)))
    };
    let (shown, hidden) = (group(false), group(true));
    assert!(!filled(&shown, RED).is_empty() && !filled(&shown, gray()).is_empty());
    assert!(!filled(&hidden, RED).is_empty() && filled(&hidden, gray()).is_empty());
}

#[test]
fn each_mapped_part_and_cut_face_is_a_mesh_of_its_own() {
    assert_eq!(mapped_surfaces(&meshes(&outlined(FOOT_AND_WALL, on_runs(corners_on(&[1, 2]))))), [None, Some(1), Some(2)]);
    let half = block(with(on_runs(corners_on(&[2, 4, 5])), json!({"angle": 180, "cap": true})));
    let list = meshes(&half);
    assert_eq!(mapped_surfaces(&list), [None, Some(2), Some(4), Some(5)]);
    let faces: Vec<_> = list.iter().filter_map(|m| m.graphics.as_ref()).map(|g| g.face).collect();
    assert_eq!(faces[1..], [PlanarFace::Back, PlanarFace::Front]);
    for g in list[2..].iter().filter_map(|m| m.graphics.as_ref()) {
        assert!(close(g.art_bounds().unwrap(), Rect::new(0.0, 0.0, 40.0, 80.0)), "{:?}", g.art_bounds());
    }
}

/// The art on a part lies in the file where the canvas draws it.
#[test]
fn art_on_a_part_is_exported_where_the_canvas_draws_it() {
    let p = with(on_runs(corners_on(&[1, 2])), json!({"rotationX": 20, "rotationY": 30, "offset": 10}));
    let n = outlined("M20 0 L60 60 L30 100", p);
    let p = &n.appearance.effects[0].params;
    let path = n.path_data().unwrap();
    let facets = vectorcraft_three_d::revolve_facets(path, path.bounds().unwrap(), crate::revolve::options_of(CLASSIC_REVOLVE, p)).unwrap();
    assert!(strays(&meshes(&n), &facets) < 1e-6);
}
