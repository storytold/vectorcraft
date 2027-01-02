use craft_geom::shapes;
use serde_json::json;
use vectorcraft_doc::color::Color;
use vectorcraft_doc::{CharStyle, InlineArt, OpacityMask, StrokeLayer, Symbol, TextKind, TextObject, TextRun};

use super::super::{
    EXTRUDE, INFLATE, Profile, ROTATE, facet_copies, facets, graphic_frame, profile, solid_art_in, solid_paints, surfaces_with, three_d_params_as,
    validate_three_d_in, validate_three_d_params,
};
use super::*;

fn red() -> Color {
    Color::rgb(1.0, 0.0, 0.0)
}

/// [`pieces_in`] for `symbol` with boxes of its own, charging `work`.
fn pieces_of(d: &Document, symbol: &Symbol, work: &mut usize) -> Result<Vec<Piece>, String> {
    let boxes = d.symbol_boxes().quick();
    pieces_in(d, symbol, &mut Reading::new(work, &boxes, &d.inline_bounds(), &mut HashSet::new()))
}

fn square(id: u64, r: Rect, paint: Paint) -> Node {
    Node::path(NodeId(id), shapes::rectangle(r), Appearance::basic(paint, Paint::None, 0.0))
}

/// A document with symbol "Mark": a red 10 × 10 square.
fn document() -> Document {
    let mut d = Document::new(1000.0, 1000.0);
    d.symbols.push(Symbol {
        dynamic: false,
        name: "Mark".into(),
        art: Arc::new(square(0, Rect::new(500.0, 500.0, 510.0, 510.0), Paint::solid(red()))),
    });
    d
}

/// A gray 100 × 100 square at (0, 0) with effect `id`, its parameters `params` over a view
/// straight on.
fn object(id: &str, params: Value) -> Node {
    let mut p = json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0, "shade": false});
    if let (Some(p), Some(extra)) = (p.as_object_mut(), params.as_object()) {
        p.extend(extra.clone());
    }
    let mut n = square(7, Rect::new(0.0, 0.0, 100.0, 100.0), Paint::solid(Color::rgb(0.5, 0.5, 0.5)));
    n.appearance.effects.push(crate::new_effect(id, &p).unwrap());
    n
}

/// The graphics clip groups in `art`, in drawing order: each one's mapped paths.
fn graphics_in(art: &Node) -> Vec<Vec<(PathData, Paint)>> {
    let mut out = vec![];
    art.walk(&mut |n| {
        if let NodeKind::Group { children, clip: true } = &n.kind
            && let [_, inner] = children.as_slice()
            && let NodeKind::Group { children: paths, clip: false } = &inner.kind
        {
            let paths: Vec<(PathData, Paint)> = paths
                .iter()
                .filter_map(|p| {
                    let fill = p.appearance.items.iter().find_map(|i| match i {
                        AppearanceItem::Fill(f) => Some(f.paint.clone()),
                        AppearanceItem::Stroke(_) => None,
                    })?;
                    Some((p.path_data()?.clone(), fill))
                })
                .collect();
            if paths.iter().any(|(_, p)| p.color().is_some_and(|c| c.to_rgb()[1] < 0.1 && c.to_rgb()[0] > 0.3)) {
                out.push(paths);
            }
        }
    });
    out
}

fn bounds_of(paths: &[(PathData, Paint)]) -> Rect {
    paths.iter().filter_map(|(p, _)| p.bounds()).reduce(|a, b| a.union(b)).unwrap()
}

fn close(a: Rect, b: Rect) -> bool {
    [(a.x0, b.x0), (a.y0, b.y0), (a.x1, b.x1), (a.y1, b.y1)].iter().all(|(p, q)| (p - q).abs() < 1e-6)
}

#[test]
fn a_graphic_is_drawn_on_the_front_cap_at_its_offset_size_and_turn() {
    let d = document();
    let n = object(EXTRUDE, json!({"graphics": [{"symbol": "Mark", "x": 20.0, "y": -10.0, "scale": 200.0}]}));
    let art = solid_art_in(Some(&d), &n).unwrap();
    let found = graphics_in(&art);
    assert_eq!(found.len(), 1);
    // Straight on, the front cap is the art: a 20 × 20 square centered 20 right of and 10 above (50, 50).
    assert!(close(bounds_of(&found[0]), Rect::new(60.0, 30.0, 80.0, 50.0)), "{:?}", bounds_of(&found[0]));
    // Turned 45°, the square's corners reach out to its half diagonal.
    let n = object(EXTRUDE, json!({"graphics": [{"symbol": "Mark", "rotation": 45.0}]}));
    let b = bounds_of(&graphics_in(&solid_art_in(Some(&d), &n).unwrap())[0]);
    assert!((b.width() - 10.0 * 2f64.sqrt()).abs() < 1e-6);
}

/// A graphic drawn on a second opacity group costs another placement, even when both groups
/// refer to the same symbol on the same face.
#[test]
fn cap_only_graphics_count_each_opacity_group_in_validation() {
    let d = document();
    for id in [EXTRUDE, ROTATE] {
        let mut front = object(id, json!({"graphics": [{"symbol": "Mark"}]}));
        let effect = front.appearance.effects.pop().unwrap();
        let mut unpainted = front.clone();
        unpainted.appearance.items.clear();
        assert!(validate_three_d_in(Some(&d), &unpainted, id, &effect.params).is_ok(), "{id}: an unpainted profile needs no cap graphics");
        let mut back = front.clone();
        back.id = NodeId(8);
        let validate = |opacity| {
            let mut back = back.clone();
            back.opacity = opacity;
            let mut group = Node::group(NodeId(9), vec![Arc::new(front.clone()), Arc::new(back)]);
            group.appearance.effects.push(effect.clone());
            let before = graphics_work();
            validate_three_d_in(Some(&d), &group, id, &effect.params).unwrap();
            (graphics_work() - before, graphics_in(&solid_art_in(Some(&d), &group).unwrap()).len())
        };
        let (shared, shared_placements) = validate(1.0);
        let (split, split_placements) = validate(0.5);
        assert_eq!((shared_placements, split_placements), (1, 2), "{id}");
        assert!(split > shared, "{id}: one placement took {shared}, two took {split}");
    }
}

/// An oval of the size of [`object`]'s square with effect `id` and symbol "Mark" on its front.
fn marked_oval(id: &str) -> Node {
    let appearance = object(id, json!({"graphics": [{"symbol": "Mark"}]})).appearance.into_inner();
    Node::path(NodeId(7), shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0)), appearance)
}

/// The shape of `n`, as [`surfaces_with`] takes it.
fn profiles_of(n: &Node) -> Vec<Profile> {
    let (path, rule) = profile(n).unwrap();
    vec![Profile::new(path, rule, solid_paints(n))]
}

/// Whether the 3D effect of `n` builds surfaces from `shapes`, and whether it reports graphics
/// that are not drawn.
fn cap_build(n: &Node, shapes: &[Profile]) -> (bool, bool) {
    let d = document();
    let mut dropped = false;
    let built = surfaces_with(&mut SymbolArt::new(Some(&d)), n, &n.appearance.effects[0], shapes, false, false, &mut dropped);
    (built.is_some(), dropped)
}

/// A fill whose copies on the surfaces of `n` pass the allowance for paint copies: its color is
/// linked to a swatch with a very long name.
fn fill_past_the_allowance(n: &Node) -> AppearanceItem {
    let effect = &n.appearance.effects[0];
    let (path, rule) = profile(n).unwrap();
    let faces = facets(&effect.id, &path, rule, path.bounds().unwrap(), &crate::merged_params(&effect.id, &effect.params)).unwrap();
    let color = Color::rgb(0.5, 0.5, 0.5);
    let copies = facet_copies(&faces, &Paint::solid(color), false);
    let name = "s".repeat(crate::revolve::MAX_PAINT_COPIES / copies);
    AppearanceItem::Fill(FillLayer::new(Paint::Solid { color, swatch: Some(name), tint: 1.0 }))
}

/// Surfaces whose paint copies pass the allowance draw the source path, so the graphics on their
/// caps are reported as left out. A shape with nothing painted has no graphics to report.
#[test]
fn cap_graphics_are_reported_when_the_paint_copies_pass_the_allowance() {
    for id in [EXTRUDE, ROTATE] {
        let n = marked_oval(id);
        let mut shapes = profiles_of(&n);
        assert_eq!(cap_build(&n, &shapes), (true, false), "{id}: a plain fill");
        shapes[0].items = vec![fill_past_the_allowance(&n)];
        assert_eq!(cap_build(&n, &shapes), (false, true), "{id}: past the allowance");
        // With nothing painted, Extrude & Bevel has no solid, and Rotate draws an empty group.
        shapes[0].items.clear();
        assert_eq!(cap_build(&n, &shapes), (id == ROTATE, false), "{id}: nothing painted");
    }
}

/// Commands refuse graphics on a cap whose surface can't be drawn, and accept the same object
/// without graphics or without paint.
#[test]
fn validation_refuses_cap_graphics_when_the_paint_copies_pass_the_allowance() {
    let d = document();
    let mut n = marked_oval(EXTRUDE);
    let marked = n.appearance.effects[0].params.clone();
    let mut plain = marked.clone();
    plain["graphics"] = json!([]);
    let check = |n: &Node, p: &Value| validate_three_d_in(Some(&d), n, EXTRUDE, p);
    assert_eq!(check(&n, &marked), Ok(()));
    n.appearance.items = vec![fill_past_the_allowance(&n)];
    assert_eq!(check(&n, &plain), Ok(()), "no graphics to lose");
    assert_eq!(check(&n, &marked).unwrap_err(), vectorcraft_three_d::TOO_COMPLEX_SOLID);
    n.appearance.items.clear();
    assert_eq!(check(&n, &marked), Ok(()), "nothing painted");
}

/// Graphics are also reported as left out when the surface under them can't be built, or takes
/// more work than is left.
#[test]
fn cap_graphics_are_reported_when_their_surface_cannot_be_built() {
    for id in [EXTRUDE, ROTATE] {
        let n = marked_oval(id);
        // Past the 100 million points that 3D effects take.
        let far = square(7, Rect::new(0.0, 0.0, 3e8, 3e8), Paint::solid(red()));
        assert_eq!(cap_build(&n, &profiles_of(&far)), (false, true), "{id}");
    }
    let n = marked_oval(EXTRUDE);
    // The outline of a stroke around 40,000 corners takes more points than a solid takes, and there
    // is no fill whose solid still draws.
    let points: Vec<Point> = (0..40_000)
        .map(|k| {
            let (s, c) = (k as f64 * std::f64::consts::TAU / 40_000.0).sin_cos();
            let r = if k % 2 == 0 { 10_000.0 } else { 9_999.0 };
            Point::new(20_000.0 + r * c, 20_000.0 + r * s)
        })
        .collect();
    let star = PathData::single(SubPath::polyline(&points, true));
    let stroked = Node::path(NodeId(7), star, Appearance::basic(Paint::None, Paint::solid(red()), 2.0));
    assert_eq!(cap_build(&n, &profiles_of(&stroked)), (false, true), "a stroke past the limits");
    let shapes = profiles_of(&n);
    let before = vectorcraft_three_d::geometry_work();
    let effect = &n.appearance.effects[0];
    let p = crate::merged_params(EXTRUDE, &effect.params);
    let faces = facets(EXTRUDE, &shapes[0].path, shapes[0].rule, shapes[0].path.bounds().unwrap(), &p).unwrap();
    assert!(!faces.is_empty());
    let steps = vectorcraft_three_d::geometry_work() - before;
    // The solid fits the steps, and drawing its faces does not.
    let limited = vectorcraft_three_d::within_geometry_work(steps, || cap_build(&n, &shapes));
    assert_eq!(limited, (false, true));
}

/// Invert Colors on the object also inverts the red graphic on its meshes, on a cap and on Revolve's side.
#[test]
fn the_graphics_on_a_mesh_take_the_adjustments_of_the_object() {
    let d = document();
    let colors = |n: &Node| {
        let parts = super::super::three_d_meshes_in(Some(&d), n).unwrap();
        let mut out = vec![];
        for g in parts.iter().filter_map(|p| p.graphics.as_ref()) {
            let art = mesh_graphics_art(&mut SymbolArt::new(Some(&d)), NodeId(9), g).unwrap().expect("the graphic is drawn");
            art.walk(&mut |c| out.extend(c.appearance.items.iter().filter_map(|i| i.paint().color()).map(|c| c.to_hex())));
        }
        out.dedup();
        out
    };
    for id in [EXTRUDE, crate::REVOLVE] {
        let plain = object(id, json!({"graphics": [{"symbol": "Mark"}]}));
        let mut inverted = plain.clone();
        inverted.appearance.effects.push(crate::new_effect(crate::addons::color::INVERT, &json!({})).unwrap());
        assert_eq!([colors(&plain), colors(&inverted)], [["#ff0000"], ["#00ffff"]], "{id}");
    }
}

#[test]
fn a_mesh_carries_its_caps_graphics_flat_in_the_arts_plane() {
    let d = document();
    let graphics =
        json!([{"symbol": "Mark", "x": 20.0, "y": -10.0, "scale": 200.0}, {"symbol": "Mark", "face": "back", "x": 20.0, "y": -10.0, "scale": 200.0}]);
    // Turned, so the caps' corners in the mesh are not the art's.
    let n = object(EXTRUDE, json!({"rotationX": -20.0, "rotationY": 35.0, "rotationZ": 10.0, "graphics": graphics}));
    let parts = super::super::three_d_meshes_in(Some(&d), &n).unwrap();
    // The walls first, then the front cap and the back cap, each two triangles.
    assert_eq!(
        parts.iter().map(|p| p.graphics.as_ref().map(|g| g.face)).collect::<Vec<_>>(),
        [None, Some(PlanarFace::Front), Some(PlanarFace::Back)]
    );
    let total: usize = parts.iter().map(|p| p.mesh.triangles.len()).sum();
    let plain = super::super::three_d_meshes_in(Some(&d), &object(EXTRUDE, json!({"rotationX": -20.0, "rotationY": 35.0, "rotationZ": 10.0})));
    assert_eq!(total, plain.as_ref().map_or(0, |p| p.iter().map(|p| p.mesh.triangles.len()).sum()), "no triangle is lost or doubled");
    assert!(plain.unwrap().iter().all(|p| p.graphics.is_none()));
    // The art points of each cap's corners are the art's own square; the graphic is drawn flat at
    // its place, mirrored on the back so it reads from behind.
    for (part, drawn) in parts[1..].iter().zip([Rect::new(60.0, 30.0, 80.0, 50.0), Rect::new(20.0, 30.0, 40.0, 50.0)]) {
        let Some(g) = &part.graphics else { panic!("no graphics") };
        assert_eq!(g.art.len(), part.mesh.positions.len());
        assert!(close(g.art_bounds().unwrap(), Rect::new(0.0, 0.0, 100.0, 100.0)), "{:?}", g.art_bounds());
        assert_eq!(g.graphics.len(), 2, "each face carries the effect's whole list");
        let art = mesh_graphics_art(&mut SymbolArt::new(Some(&d)), NodeId(9), g).unwrap().unwrap();
        let paths: Vec<(PathData, Paint)> = art
            .children()
            .into_iter()
            .flatten()
            .filter_map(|c| Some((c.path_data()?.clone(), c.appearance.items.first()?.paint().clone())))
            .collect();
        assert!(close(bounds_of(&paths), drawn), "{:?}: {:?}", g.face, bounds_of(&paths));
        assert_eq!(paths[0].1, Paint::solid(red()), "unshaded");
    }
    // A plane is all one face; a graphic whose symbol is gone draws nothing.
    let n = object(ROTATE, json!({"rotationY": 35.0, "graphics": [{"symbol": "Gone"}]}));
    let parts = super::super::three_d_meshes_in(Some(&d), &n).unwrap();
    assert_eq!(parts.len(), 1);
    let Some(g) = &parts[0].graphics else { panic!("no graphics") };
    assert_eq!(mesh_graphics_art(&mut SymbolArt::new(Some(&d)), NodeId(9), g), Ok(None));
}

#[test]
fn without_the_document_or_its_symbol_nothing_is_drawn() {
    let n = object(EXTRUDE, json!({"graphics": [{"symbol": "Mark"}]}));
    let art = solid_art_in(None, &n).unwrap();
    assert!(graphics_in(&art).is_empty());
    let n = object(EXTRUDE, json!({"graphics": [{"symbol": "Gone"}]}));
    assert!(graphics_in(&solid_art_in(Some(&document()), &n).unwrap()).is_empty());
    // Without graphics, the art is the same as before they existed.
    let plain = object(EXTRUDE, json!({}));
    assert_eq!(solid_art_in(Some(&document()), &plain), solid_art_in(None, &plain));
}

#[test]
fn the_graphic_is_shaded_with_its_face() {
    let d = document();
    let n = object(EXTRUDE, json!({"shade": true, "lightIntensity": 0.0, "ambient": 50.0, "graphics": [{"symbol": "Mark"}]}));
    let found = graphics_in(&solid_art_in(Some(&d), &n).unwrap());
    let c = found[0][0].1.color().unwrap().to_rgb();
    assert!((c[0] - 0.5).abs() < 1e-3 && c[1].abs() < 1e-6 && c[2].abs() < 1e-6, "{c:?}");
}

#[test]
fn the_graphic_goes_right_after_its_cap_and_is_clipped_to_it() {
    let d = document();
    let n = object(EXTRUDE, json!({"rotationX": -20.0, "rotationY": 25.0, "graphics": [{"symbol": "Mark", "scale": 2000.0}]}));
    let art = solid_art_in(Some(&d), &n).unwrap();
    let NodeKind::Group { children, .. } = &art.kind else { panic!("a group") };
    let NodeKind::Group { children: faces, .. } = &children.last().unwrap().kind else { panic!("the ordered faces") };
    let last = faces.last().unwrap();
    assert!(matches!(&last.kind, NodeKind::Group { clip: true, .. }), "the graphic is drawn last, over the front cap");
    let NodeKind::Group { children: parts, .. } = &last.kind else { panic!() };
    let clip = parts[0].path_data().unwrap().bounds().unwrap();
    let cap = faces[faces.len() - 2].path_data().unwrap().bounds().unwrap();
    assert!(close(clip, cap), "clipped to the cap: {clip:?} against {cap:?}");
}

#[test]
fn the_back_cap_reads_the_right_way_round_from_behind() {
    let d = document();
    let behind = json!({"rotationY": 180.0, "graphics": [{"symbol": "Mark", "face": "back", "x": 20.0}]});
    let n = object(EXTRUDE, behind);
    let found = graphics_in(&solid_art_in(Some(&d), &n).unwrap());
    assert_eq!(found.len(), 1);
    let b = bounds_of(&found[0]);
    // Seen from behind, x runs to the right on the page too.
    assert!((b.center().x - 70.0).abs() < 1e-6, "{b:?}");
    let frame = graphic_frame(Some(&d), &n, None).unwrap();
    let g = MappedGraphic::from_value(&json!({"symbol": "Mark", "face": "back", "x": 20.0})).unwrap();
    let (at, visible) = frame.handle(&g).unwrap();
    assert!(visible && (at.x - 70.0).abs() < 1e-6);
    let (x, y) = frame.offset_at(PlanarFace::Back, Point::new(40.0, 55.0)).unwrap();
    assert!((x + 10.0).abs() < 1e-6 && (y - 5.0).abs() < 1e-6);
    // From the front the back cap is hidden, and so is its graphic.
    let front = object(EXTRUDE, json!({"graphics": [{"symbol": "Mark", "face": "back"}]}));
    assert!(graphics_in(&solid_art_in(Some(&d), &front).unwrap()).is_empty());
}

#[test]
fn a_perspective_foreshortens_the_graphic_with_its_face() {
    let d = document();
    let params = json!({"rotationX": -30.0, "rotationY": 35.0, "perspectiveAngle": 100.0, "graphics": [{"symbol": "Mark", "scale": 400.0}]});
    let n = object(EXTRUDE, params);
    let found = graphics_in(&solid_art_in(Some(&d), &n).unwrap());
    let frame = graphic_frame(Some(&d), &n, None).unwrap();
    let map = frame.map(PlanarFace::Front).unwrap();
    // The corners of the 40 × 40 square centered on the object land where the face's map takes them.
    let path = &found[0][0].0;
    let corners: Vec<Point> = [(30.0, 30.0), (70.0, 30.0), (70.0, 70.0), (30.0, 70.0)].map(|(x, y)| map.to_page(Point::new(x, y)).unwrap()).into();
    for c in corners {
        let near = path.subpaths.iter().flat_map(|s| &s.anchors).map(|a| a.p.distance(c)).fold(f64::INFINITY, f64::min);
        assert!(near < 1e-6, "{c:?} is {near} from the drawn graphic");
    }
}

/// How far below or above the center of the front of an object with `view` a point of the front's plane
/// is at or behind the eye.
fn offset_behind_the_eye(d: &Document, view: &Value) -> f64 {
    let frame = graphic_frame(Some(d), &object(EXTRUDE, view.clone()), None).unwrap();
    let map = frame.map(PlanarFace::Front).unwrap();
    let c = frame.bounds.center();
    [1.0, -1.0]
        .into_iter()
        .flat_map(|s| (1..60).map(move |k| s * 10f64.powf(f64::from(k) / 10.0)))
        .find(|y| map.local_affine(Point::new(c.x, c.y + y)).is_none())
        .expect("an offset behind the eye")
}

/// 1,100 bars across and 1,100 down over a 550 pt square: 4,840,000 pairs of their edges cross, more
/// than the path operations combine.
fn crossing_bars() -> PathData {
    let bars = (0..1100).flat_map(|i| {
        let at = f64::from(i) * 0.5;
        [Rect::new(0.0, at, 550.0, at + 0.25), Rect::new(at, 0.0, at + 0.25, 550.0)]
    });
    PathData::new(bars.flat_map(|r| shapes::rectangle(r).subpaths).collect())
}

/// Each contour of art is cut to a window wound either way.
#[test]
fn contours_that_cross_are_cut_to_a_window_one_by_one() {
    let bars = crossing_bars();
    let mut window = vec![Point::new(-10.0, -10.0), Point::new(274.9, -10.0), Point::new(274.9, 560.0), Point::new(-10.0, 560.0)];
    for turned in ["one way", "the other way"] {
        let cut = cut_straight(&bars, window.clone()).unwrap();
        // Every bar across is cut at 274.9, and the first 550 bars down are whole.
        assert_eq!(cut.subpaths.len(), 1100 + 550, "{turned}");
        let covered: f64 = cut.subpaths.iter().map(|s| lap::turn(&s.anchors.iter().map(|a| a.p).collect::<Vec<_>>()).abs() / 2.0).sum();
        assert!((covered - 0.25 * (1100.0 * 274.9 + 550.0 * 550.0)).abs() < 1e-3, "{turned}: {covered}");
        window.reverse();
    }
}

/// A graphic that reaches behind the eye and crosses itself too often to combine draws the part in
/// front, with its own fill rule. An edit that requires whole effects stops, and a path with no room for
/// its straight pieces is left out alone.
#[test]
fn a_graphic_too_complex_to_combine_draws_its_part_in_front_of_the_eye() {
    let mut d = document();
    let bars = Node::path(NodeId(0), crossing_bars(), Appearance::basic(Paint::solid(red()), Paint::None, 0.0));
    d.symbols.push(Symbol { dynamic: false, name: "Bars".into(), art: Arc::new(bars) });
    let mut params = json!({"rotationX": -60.0, "rotationY": 0.0, "perspectiveAngle": 160.0});
    let y = offset_behind_the_eye(&d, &params);
    let frame = graphic_frame(Some(&d), &object(EXTRUDE, params.clone()), None).unwrap();
    let map = frame.map(PlanarFace::Front).unwrap();
    let place = Affine::translate(frame.bounds.center().to_vec2() + Vec2::new(-275.0, y - 275.0));
    let (path, room) = (crossing_bars().transformed(place), MAX_ELEMENTS);
    let (cut, rule) = map_front(&path, FillRule::EvenOdd, map, None, room).unwrap();
    assert!(!cut.elements().is_empty() && rule == FillRule::EvenOdd, "{rule:?}");
    assert_eq!(crate::try_whole_effects(|| map_front(&path, rule, map, None, room).is_ok()), Err(crate::IncompleteEffect));
    assert_eq!(map_front(&path, rule, map, None, 100), Err(NotMapped::Behind));

    params["graphics"] = json!([{"symbol": "Bars", "y": y, "scale": (0.4 * (y.abs() + 50.0)).clamp(1.0, 10_000.0)}]);
    let found = graphics_in(&solid_art_in(Some(&d), &object(EXTRUDE, params)).unwrap());
    let [paths] = found.as_slice() else { panic!("one graphic: {}", found.len()) };
    let [(path, _)] = paths.as_slice() else { panic!("one path: {}", paths.len()) };
    assert!(!path.is_empty(), "the part in front is drawn (offset {y})");
}

#[test]
fn a_graphic_behind_the_eye_leaves_the_others_drawn() {
    let d = document();
    let view = json!({"rotationX": -60.0, "rotationY": 0.0, "perspectiveAngle": 160.0});
    let y = offset_behind_the_eye(&d, &view);
    let mut params = view;
    params["graphics"] = json!([{"symbol": "Mark"}, {"symbol": "Mark", "y": y}]);
    let found = graphics_in(&solid_art_in(Some(&d), &object(EXTRUDE, params)).unwrap());
    assert_eq!(found.len(), 1, "the graphic that projects is still drawn");
    // A graphic centered there but large enough to reach over the cap draws the part in front.
    let mut params = json!({"rotationX": -60.0, "rotationY": 0.0, "perspectiveAngle": 160.0});
    params["graphics"] = json!([{"symbol": "Mark", "y": y, "scale": (20.0 * (y.abs() + 50.0)).clamp(1.0, 10_000.0)}]);
    let found = graphics_in(&solid_art_in(Some(&d), &object(EXTRUDE, params)).unwrap());
    assert_eq!(found.len(), 1, "the part in front is drawn (offset {y})");
    assert!(!found[0].is_empty());
}

#[test]
fn the_graphic_takes_the_opacity_of_its_fill() {
    let d = document();
    for id in [EXTRUDE, ROTATE] {
        let mut n = object(id, json!({"graphics": [{"symbol": "Mark"}]}));
        if let Some(AppearanceItem::Fill(f)) = n.appearance.items.first_mut() {
            f.opacity = 0.25;
        }
        let art = solid_art_in(Some(&d), &n).unwrap();
        let mut opacities = vec![];
        art.walk(&mut |c| {
            if matches!(c.kind, NodeKind::Group { clip: true, .. }) {
                opacities.push(c.opacity);
            }
        });
        assert_eq!(opacities, vec![0.25], "{id}");
    }
}

#[test]
fn the_graphic_takes_the_blending_mode_of_its_fill() {
    let d = document();
    for id in [EXTRUDE, ROTATE] {
        let mut n = object(id, json!({"graphics": [{"symbol": "Mark"}]}));
        if let Some(AppearanceItem::Fill(f)) = n.appearance.items.first_mut() {
            f.blend = BlendMode::Multiply;
        }
        let art = solid_art_in(Some(&d), &n).unwrap();
        let mut blends = vec![];
        art.walk(&mut |c| {
            if matches!(c.kind, NodeKind::Group { clip: true, .. }) {
                blends.push(c.blend);
            }
        });
        assert_eq!(blends, vec![BlendMode::Multiply], "{id}");
    }
}

#[test]
fn each_fill_of_a_plane_gives_its_graphic_its_own_opacity() {
    let d = document();
    let mut n = object(ROTATE, json!({"graphics": [{"symbol": "Mark"}]}));
    if let Some(AppearanceItem::Fill(f)) = n.appearance.items.first_mut() {
        f.opacity = 0.25;
    }
    let mut second = FillLayer::new(Paint::solid(Color::rgb(0.2, 0.2, 0.2)));
    second.opacity = 0.75;
    n.appearance.items.push(AppearanceItem::Fill(second));
    let art = solid_art_in(Some(&d), &n).unwrap();
    let mut opacities = vec![];
    art.walk(&mut |c| {
        if matches!(c.kind, NodeKind::Group { clip: true, .. }) {
            opacities.push(c.opacity);
        }
    });
    opacities.sort_by(f32::total_cmp);
    assert_eq!(opacities, vec![0.25, 0.75]);
}

#[test]
fn a_symbols_gradient_takes_the_size_of_its_art() {
    use vectorcraft_doc::color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
    let mut d = document();
    // Symbol art kept in its 20 × 20 square, drawn 40 × 20.
    let mut g = GradientPaint::new(Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, red()), GradientStop::new(1.0, Color::BLACK)]));
    g.geom = Some(GradientGeom { start: Point::new(-10.0, 0.0), end: Point::new(10.0, 0.0), aspect: 1.0, focal: None });
    let art = square(0, Rect::new(-10.0, -10.0, 10.0, 10.0), Paint::Gradient(Box::new(g)));
    d.symbols.push(Symbol { dynamic: false, name: "Ramp".into(), art: Arc::new(art) });
    d.unknown.insert(vectorcraft_doc::SYMBOL_SIZES.into(), json!({"Ramp": [40.0, 20.0]}));
    let n = object(EXTRUDE, json!({"graphics": [{"symbol": "Ramp"}]}));
    let out = solid_art_in(Some(&d), &n).unwrap();
    let mut found = None;
    out.walk(&mut |c| {
        if let (Some(p), Some(AppearanceItem::Fill(f))) = (c.path_data(), c.appearance.items.first())
            && let Paint::Gradient(g) = &f.paint
        {
            found = Some((p.bounds().unwrap(), g.geom.unwrap()));
        }
    });
    let (bounds, geom) = found.unwrap();
    assert!(close(bounds, Rect::new(30.0, 40.0, 70.0, 60.0)), "{bounds:?}");
    assert!(geom.start.distance(Point::new(30.0, 50.0)) < 1e-6 && geom.end.distance(Point::new(70.0, 50.0)) < 1e-6, "{geom:?}");
}

#[test]
fn a_symbols_pattern_follows_the_graphic() {
    let mut d = document();
    let tiles = Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY };
    d.symbols.push(Symbol { dynamic: false, name: "Tiles".into(), art: Arc::new(square(0, Rect::new(-10.0, -10.0, 10.0, 10.0), tiles)) });
    let n = object(EXTRUDE, json!({"graphics": [{"symbol": "Tiles", "scale": 200.0}]}));
    let out = solid_art_in(Some(&d), &n).unwrap();
    let mut found = None;
    out.walk(&mut |c| {
        if let Some(AppearanceItem::Fill(f)) = c.appearance.items.first()
            && let Paint::Pattern { xf, .. } = &f.paint
        {
            found = Some((c.path_data().unwrap().bounds().unwrap(), *xf));
        }
    });
    let (bounds, xf) = found.unwrap();
    // The 20 × 20 art drawn 40 × 40 on the middle of the front: its tiles go with it.
    assert!(close(bounds, Rect::new(30.0, 30.0, 70.0, 70.0)), "{bounds:?}");
    assert!((xf * Point::new(-10.0, -10.0)).distance(Point::new(30.0, 30.0)) < 1e-6, "{xf:?}");
    assert!((xf * Point::new(10.0, 10.0)).distance(Point::new(70.0, 70.0)) < 1e-6, "{xf:?}");
}

#[test]
fn a_curve_in_front_of_the_eye_maps_though_its_control_points_do_not() {
    let bounds = Rect::new(10.0, 20.0, 70.0, 60.0);
    let view = vectorcraft_three_d::View { rotation_x: -89.0, rotation_y: 40.0, rotation_z: 10.0, perspective: 160.0, ..Default::default() };
    let map = vectorcraft_three_d::plane_face_map(bounds, view).unwrap();
    // Where the page map stops along the line x = `x`, between the center and a point it does not map.
    let edge = |x: f64| {
        let inside = Point::new(x, bounds.center().y);
        let far = [Point::new(x, -1e6), Point::new(x, 1e6)].into_iter().find(|p| map.to_page(*p).is_none()).unwrap();
        let (mut a, mut b) = (inside, far);
        for _ in 0..200 {
            let m = a.midpoint(b);
            if map.to_page(m).is_some() { a = m } else { b = m }
        }
        a
    };
    let (b1, b2) = (edge(40.0), edge(60.0));
    let u = (b2 - b1).normalize();
    let mut n = craft_geom::Vec2::new(-u.y, u.x);
    if map.to_page(b1 + n * 10.0).is_none() {
        n = -n;
    }
    // Ends 219.17 in front of that line and control points 100 and 42 past it: the curve stays
    // about 1 in front, while a control point of one of the pieces it is cut into falls behind.
    let at = |s: f64, t: f64| b1 + n * s + u * t;
    let mut curve = BezPath::new();
    curve.move_to(at(219.17, 0.0));
    curve.curve_to(at(-100.0, 5.0), at(-42.0, 15.0), at(219.17, 20.0));
    let c = CubicBez::new(at(219.17, 0.0), at(-100.0, 5.0), at(-42.0, 15.0), at(219.17, 20.0));
    assert!((0..=1000).all(|k| map.to_page(c.eval(k as f64 / 1000.0)).is_some()), "the curve itself is in front");
    let pieces = (0..PERSPECTIVE_PIECES).map(|k| c.subsegment(k as f64 / 8.0..(k + 1) as f64 / 8.0));
    assert!(pieces.flat_map(|s| [s.p1, s.p2]).any(|p| map.to_page(p).is_none()), "a piece's control point is behind");
    let mapped = map_path(&PathData::from_bezpath(&curve), &map, None, usize::MAX).expect("the curve maps");
    // The split pieces count toward the room the path is given: without room, the path is full,
    // not behind the eye, so it is not clipped.
    assert!(mapped.elements().len() > 1 + PERSPECTIVE_PIECES);
    assert_eq!(map_path(&PathData::from_bezpath(&curve), &map, None, PERSPECTIVE_PIECES + 1).err(), Some(NotMapped::Full));
    assert!(mapped.elements().iter().all(|e| e.end_point().is_none_or(|p| p.x.is_finite() && p.y.is_finite())));
    // That piece is split until its halves' control points map, so it stays a curve.
    assert!(mapped.elements().iter().all(|e| !matches!(e, PathEl::LineTo(_))), "{mapped:?}");
    // With its ends at 214.25 instead, the curve dips about 0.24 behind the line between the ends
    // of two pieces, which still map: it has no page point there, and is left to the clipping.
    let c = CubicBez::new(at(214.25, 0.0), at(-100.0, 5.0), at(-42.0, 15.0), at(214.25, 20.0));
    assert!((0..=PERSPECTIVE_PIECES).all(|k| map.to_page(c.eval(k as f64 / 8.0)).is_some()));
    assert!((0..=1000).any(|k| map.to_page(c.eval(k as f64 / 1000.0)).is_none()));
    let mut dips = BezPath::new();
    dips.move_to(c.p0);
    dips.curve_to(c.p1, c.p2, c.p3);
    assert_eq!(map_path(&PathData::from_bezpath(&dips), &map, None, usize::MAX).err(), Some(NotMapped::Behind));
}

#[test]
fn members_with_their_own_blending_get_graphics_of_their_own() {
    let d = document();
    let a = square(1, Rect::new(0.0, 0.0, 50.0, 100.0), Paint::solid(Color::rgb(0.5, 0.5, 0.5)));
    let mut b = square(2, Rect::new(50.0, 0.0, 100.0, 100.0), Paint::solid(Color::rgb(0.5, 0.5, 0.5)));
    b.blend = BlendMode::Multiply;
    let mut group = Node::group(NodeId(3), vec![Arc::new(a), Arc::new(b)]);
    let p = json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0, "shade": false, "graphics": [{"symbol": "Mark", "scale": 1000.0}]});
    group.appearance.effects.push(crate::new_effect(EXTRUDE, &p).unwrap());
    let art = solid_art_in(Some(&d), &group).unwrap();
    let found = graphics_in(&art);
    // One graphic clipped to each member's cap: the second stays inside the member's Multiply group.
    assert_eq!(found.len(), 2);
    let mut blended = 0;
    art.walk(&mut |c| {
        if c.blend == BlendMode::Multiply {
            blended += graphics_in(c).len();
        }
    });
    assert_eq!(blended, 1);
}

#[test]
fn a_graphic_stays_under_a_solid_painted_after_its_own() {
    let d = document();
    let member = |id: u64, r: Rect, color: Color, opacity: f32| {
        let mut n = square(id, r, Paint::solid(color));
        if let Some(AppearanceItem::Fill(f)) = n.appearance.items.first_mut() {
            f.opacity = opacity;
        }
        Arc::new(n)
    };
    let gray = Color::rgb(0.5, 0.5, 0.5);
    // A and C share their fill's opacity; B, painted between them, has its own and covers part of A.
    let a = member(1, Rect::new(0.0, 0.0, 60.0, 100.0), gray, 1.0);
    let b = member(2, Rect::new(40.0, 0.0, 100.0, 100.0), Color::rgb(0.0, 0.0, 1.0), 0.5);
    let c = member(4, Rect::new(200.0, 0.0, 260.0, 100.0), gray, 1.0);
    let mut group = Node::group(NodeId(3), vec![a, b, c]);
    let p = json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0, "shade": false, "graphics": [{"symbol": "Mark", "scale": 3000.0}]});
    group.appearance.effects.push(crate::new_effect(EXTRUDE, &p).unwrap());
    let art = solid_art_in(Some(&d), &group).unwrap();
    // In drawing order: 'G' for a graphic, 'B' for a face of B's solid.
    let mut order = String::new();
    art.walk(&mut |n| {
        if matches!(n.kind, NodeKind::Group { clip: true, .. }) && !graphics_in(n).is_empty() {
            order.push('G');
        } else if let Some(AppearanceItem::Fill(f)) = n.appearance.items.first()
            && f.paint.color().is_some_and(|c| c.to_rgb()[2] > 0.9 && c.to_rgb()[0] < 0.1)
        {
            order.push('B');
        }
    });
    // A's graphic is drawn right after A, under B; C's is drawn after B.
    assert_eq!(graphics_in(&art).len(), 3, "{order}");
    assert!(order.starts_with('G'), "{order}");
}

/// [`document`] with symbol "Dense" too: a red polygon of 30,000 sides, straight or `curved`.
fn dense_document(curved: bool) -> Document {
    let mut d = document();
    let mut poly = BezPath::new();
    let mut last = Point::ZERO;
    for k in 0..30_000 {
        let a = k as f64 / 30_000.0 * std::f64::consts::TAU;
        let p = Point::new(5.0 + 5.0 * a.cos(), 5.0 + 5.0 * a.sin());
        if k == 0 {
            poly.move_to(p);
        } else if curved {
            poly.curve_to(last.lerp(p, 1.0 / 3.0), last.lerp(p, 2.0 / 3.0), p);
        } else {
            poly.line_to(p);
        }
        last = p;
    }
    poly.close_path();
    let art = Node::path(NodeId(0), PathData::from_bezpath(&poly), Appearance::basic(Paint::solid(red()), Paint::None, 0.0));
    d.symbols.push(Symbol { dynamic: false, name: "Dense".into(), art: Arc::new(art) });
    d
}

/// The graphics drawn on a group of two members, each with its own graphic of symbol "Dense"
/// ([`dense_document`]), seen under a perspective.
fn dense_graphics_drawn(curved: bool) -> usize {
    let d = dense_document(curved);
    let a = square(1, Rect::new(0.0, 0.0, 50.0, 100.0), Paint::solid(Color::rgb(0.5, 0.5, 0.5)));
    let mut b = square(2, Rect::new(50.0, 0.0, 100.0, 100.0), Paint::solid(Color::rgb(0.5, 0.5, 0.5)));
    b.blend = BlendMode::Multiply;
    let mut group = Node::group(NodeId(3), vec![Arc::new(a), Arc::new(b)]);
    let p = json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0, "perspectiveAngle": 60.0, "shade": false, "graphics": [{"symbol": "Dense", "scale": 1000.0}]});
    group.appearance.effects.push(crate::new_effect(EXTRUDE, &p).unwrap());
    graphics_in(&solid_art_in(Some(&d), &group).unwrap()).len()
}

#[test]
fn members_with_graphics_of_their_own_share_one_element_limit() {
    // A perspective cuts each of the 30,000 curves into 8: one copy fits the limit, two do not.
    // The first member's graphic is drawn; the second would pass the limit, so it draws none.
    assert_eq!(dense_graphics_drawn(true), 1);
}

#[test]
fn straight_sides_count_once_under_a_perspective() {
    // A perspective keeps each of the 30,000 straight sides one element: both copies fit the limit.
    assert_eq!(dense_graphics_drawn(false), 2);
}

#[test]
fn the_symbol_check_counts_what_the_view_draws() {
    // Two graphics of the 30,000-sided polygon under a perspective: straight, they fit the limit;
    // curved, they do not.
    let two = json!({"perspectiveAngle": 60.0, "graphics": [{"symbol": "Dense"}, {"symbol": "Dense", "face": "back"}]});
    let n = object(EXTRUDE, two.clone());
    assert!(validate_three_d_in(Some(&dense_document(false)), &n, EXTRUDE, &two).is_ok());
    let e = validate_three_d_in(Some(&dense_document(true)), &n, EXTRUDE, &two).unwrap_err();
    assert!(e.contains("too complex"), "{e}");
    // Without a perspective each curve draws once: curved, they fit too.
    let flat = json!({"perspectiveAngle": 0.0, "graphics": two["graphics"].clone()});
    assert!(validate_three_d_in(Some(&dense_document(true)), &n, EXTRUDE, &flat).is_ok());
}

#[test]
fn a_wireframe_is_not_refused_for_graphics_it_does_not_draw() {
    let check = |d: &Document, id: &str, mut p: Value, wire: bool| {
        if wire {
            p["render"] = json!({"mode": "wireframe"});
        }
        validate_three_d_in(Some(d), &object(id, p.clone()), id, &p)
    };
    // The straight 30,000-sided polygon at 1000% fits the symbol limit, but cut into pieces on
    // Inflate's puffed front it is too complex.
    let straight = dense_document(false);
    let big = json!({"perspectiveAngle": 0.0, "graphics": [{"symbol": "Dense", "scale": 1000.0}]});
    assert!(validate_symbols(&mut SymbolArt::new(Some(&straight)), &big).is_ok());
    let e = check(&straight, INFLATE, big.clone(), false).unwrap_err();
    assert!(e.contains("too complex"), "{e}");
    // Two copies of the curved one under a perspective are past the symbol limit on Extrude & Bevel.
    let curved = dense_document(true);
    let two = json!({"perspectiveAngle": 60.0, "graphics": [{"symbol": "Dense"}, {"symbol": "Dense", "face": "back"}]});
    let e = check(&curved, EXTRUDE, two.clone(), false).unwrap_err();
    assert!(e.contains("too complex"), "{e}");
    // A wireframe draws the faces' edges and no graphics, so neither is checked.
    assert_eq!(check(&straight, INFLATE, big, true), Ok(()));
    assert_eq!(check(&curved, EXTRUDE, two, true), Ok(()));
}

#[test]
fn a_plane_and_a_hollow_solid() {
    let d = document();
    let plane = object(ROTATE, json!({"rotationY": 30.0, "graphics": [{"symbol": "Mark"}]}));
    assert_eq!(graphics_in(&solid_art_in(Some(&d), &plane).unwrap()).len(), 1);
    let hollow = object(EXTRUDE, json!({"cap": false, "graphics": [{"symbol": "Mark"}]}));
    assert!(graphics_in(&solid_art_in(Some(&d), &hollow).unwrap()).is_empty());
}

#[test]
fn a_stroked_graphic_draws_its_stroke_as_an_outline() {
    let mut d = document();
    let mut ring = square(0, Rect::new(0.0, 0.0, 10.0, 10.0), Paint::None);
    ring.appearance = Appearance { items: vec![AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(red()), 2.0))], ..Default::default() }.into();
    d.symbols.push(Symbol { dynamic: false, name: "Ring".into(), art: Arc::new(ring) });
    let n = object(EXTRUDE, json!({"graphics": [{"symbol": "Ring"}]}));
    let found = graphics_in(&solid_art_in(Some(&d), &n).unwrap());
    // The 10 × 10 square's 2 pt stroke reaches 1 pt outside it.
    assert!(close(bounds_of(&found[0]), Rect::new(44.0, 44.0, 56.0, 56.0)), "{:?}", bounds_of(&found[0]));
}

#[test]
fn a_mapped_graphic_keeps_the_fill_contours_of_overlapping_type() {
    let style = vectorcraft_doc::CharStyle {
        size: 100.0,
        fill: Paint::solid(Color::BLACK),
        stroke: Paint::solid(red()),
        stroke_width: 4.0,
        stroke_join: vectorcraft_doc::LineJoin::Round,
        ..Default::default()
    };
    let t = vectorcraft_text::test_fonts::crossed_type(Point::ZERO, false, style).unwrap();
    let mut d = document();
    d.symbols[0].art = Arc::new(Node::new(NodeId(7), NodeKind::Text(Box::new(t))));
    let pieces = pieces_of(&d, &d.symbols[0], &mut 0).unwrap();
    let fill = pieces.iter().find(|p| p.paint == Paint::solid(Color::BLACK)).unwrap();
    assert_eq!(fill.path.subpaths.len(), 4);
}

#[test]
fn graphics_are_checked() {
    let n = object(EXTRUDE, json!({}));
    let check = |id: &str, graphics: Value| validate_three_d_in(None, &n, id, &json!({"graphics": graphics}));
    assert!(check(EXTRUDE, json!([{"symbol": "Mark", "face": "back", "x": 3.0, "scale": 50.0, "rotation": -90.0}])).is_ok());
    assert!(check(EXTRUDE, json!([{"symbol": "Mark", "face": "side", "x": -40.0, "y": 5.0}])).is_ok());
    assert!(check(EXTRUDE, json!([])).is_ok());
    for bad in [
        json!("Mark"),
        json!([{"face": "front"}]),
        json!([{"symbol": ""}]),
        json!([{"symbol": "Mark", "face": "top"}]),
        json!([{"symbol": "Mark", "scale": 0.0}]),
        json!([{"symbol": "Mark", "rotation": 400.0}]),
        json!([{"symbol": "Mark", "x": "1"}]),
        json!([{"symbol": "Mark", "repeat": true}]),
        json!(vec![json!({"symbol": "Mark"}); MAX_GRAPHICS + 1]),
    ] {
        assert!(check(EXTRUDE, bad.clone()).is_err(), "{bad}");
    }
    assert!(check(ROTATE, json!([{"symbol": "Mark", "face": "back"}])).is_err());
    assert!(check(ROTATE, json!([{"symbol": "Mark", "face": "side"}])).is_err());
    // Inflate takes graphics on its front and its puffed back, and none on a side.
    assert!(check(INFLATE, json!([{"symbol": "Mark"}, {"symbol": "Mark", "face": "back"}])).is_ok());
    assert!(check(INFLATE, json!([{"symbol": "Mark", "face": "side"}])).is_err());
    // Revolve takes graphics on its side, named the front; Revolve (Classic) takes none.
    assert!(validate_three_d_params(crate::REVOLVE, &json!({"graphics": [{"symbol": "Mark"}]})).is_ok());
    assert!(validate_three_d_params(crate::REVOLVE, &json!({"graphics": [{"symbol": "Mark", "face": "back"}]})).is_err());
    assert!(validate_three_d_params(crate::REVOLVE, &json!({"graphics": [{"symbol": "Mark", "face": "side"}]})).is_err());
    assert!(validate_three_d_params(crate::CLASSIC_REVOLVE, &json!({"graphics": [{"symbol": "Mark"}]})).is_err());
    // A loaded file's invalid entries are left out when drawn.
    assert_eq!(mapped_graphics(&json!({"graphics": [{"symbol": "Mark"}, {"face": "back"}, 3]})).len(), 1);
}

#[test]
fn the_frame_at_an_index_is_that_effects() {
    let d = document();
    let mut n = object(EXTRUDE, json!({}));
    n.appearance.effects.push(crate::new_effect(ROTATE, &json!({})).unwrap());
    // The first 3D effect is the Extrude & Bevel, with a back cap; the second is a plane, without.
    assert!(graphic_frame(Some(&d), &n, None).unwrap().map(PlanarFace::Back).is_some());
    assert!(super::super::graphic_frame_at(Some(&d), &n, None, 0).unwrap().map(PlanarFace::Back).is_some());
    assert!(super::super::graphic_frame_at(Some(&d), &n, None, 1).unwrap().map(PlanarFace::Back).is_none());
    assert!(super::super::graphic_frame_at(Some(&d), &n, None, 2).is_none());
}

#[test]
fn a_change_to_a_plane_drops_the_back_caps_graphics() {
    let p = json!({"graphics": [{"symbol": "Mark", "face": "front"}, {"symbol": "Mark", "face": "back"}, {"symbol": "Mark", "face": "side"}]});
    let plane = three_d_params_as(EXTRUDE, &p, ROTATE);
    assert_eq!(plane["graphics"], json!([{"symbol": "Mark", "face": "front"}]));
    assert!(validate_three_d_params(ROTATE, &plane).is_ok());
    // Revolve drops the side's graphics too; Extrude & Bevel keeps every face's.
    assert_eq!(three_d_params_as(EXTRUDE, &p, crate::REVOLVE)["graphics"], json!([{"symbol": "Mark", "face": "front"}]));
    assert_eq!(three_d_params_as(EXTRUDE, &p, EXTRUDE)["graphics"], p["graphics"]);
    // Inflate keeps the front's and the back's graphics and drops the side's.
    let inflated = three_d_params_as(EXTRUDE, &p, INFLATE);
    assert_eq!(inflated["graphics"], json!([{"symbol": "Mark", "face": "front"}, {"symbol": "Mark", "face": "back"}]));
    assert!(validate_three_d_params(INFLATE, &inflated).is_ok());
    // Back to Extrude & Bevel, the front's graphic stays.
    assert_eq!(three_d_params_as(ROTATE, &plane, EXTRUDE)["graphics"], plane["graphics"]);
}

/// A Revolve's rotation past 180° is wrapped for the other 3D effects, also when a file stores it as text.
#[test]
fn a_change_from_revolve_wraps_a_rotation_stored_as_text() {
    let turned = [json!(200.0), json!("200"), json!("200 deg")].map(|angle| {
        let plane = three_d_params_as(crate::REVOLVE, &json!({ "rotationX": angle }), ROTATE);
        plane["rotationX"].as_f64()
    });
    assert_eq!(turned, [Some(-160.0); 3]);
}

#[test]
fn a_stroked_solid_carries_its_graphic_too() {
    let d = document();
    let mut n = Node::path(
        NodeId(7),
        shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)),
        Appearance::basic(Paint::None, Paint::solid(Color::rgb(0.5, 0.5, 0.5)), 20.0),
    );
    let p = json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0, "shade": false, "graphics": [{"symbol": "Mark", "scale": 2000.0}]});
    n.appearance.effects.push(crate::new_effect(EXTRUDE, &p).unwrap());
    assert_eq!(graphics_in(&solid_art_in(Some(&d), &n).unwrap()).len(), 1);
}

#[test]
fn art_nested_too_deep_is_refused_and_not_drawn() {
    let mut d = document();
    let mut art = square(0, Rect::new(0.0, 0.0, 10.0, 10.0), Paint::solid(red()));
    for k in 0..=MAX_LEVELS {
        art = Node::group(NodeId(k as u64 + 1), vec![Arc::new(art)]);
    }
    d.symbols.push(Symbol { dynamic: false, name: "Deep".into(), art: Arc::new(art) });
    let n = object(EXTRUDE, json!({"graphics": [{"symbol": "Deep"}]}));
    let e = validate_three_d_in(Some(&d), &n, EXTRUDE, &json!({"graphics": [{"symbol": "Deep"}]})).unwrap_err();
    assert!(e.contains("nested"), "{e}");
    assert!(graphics_in(&solid_art_in(Some(&d), &n).unwrap()).is_empty());
    // A loaded file draws its other graphics.
    let both = object(EXTRUDE, json!({"graphics": [{"symbol": "Deep"}, {"symbol": "Mark"}]}));
    assert_eq!(graphics_in(&solid_art_in(Some(&d), &both).unwrap()).len(), 1);
    // A mesh's graphics leave it out as well and draw the others.
    let parts = super::super::three_d_meshes_in(Some(&d), &both).unwrap();
    let Some(g) = parts.iter().find_map(|p| p.graphics.as_ref()) else { panic!("no graphics") };
    let art = mesh_graphics_art(&mut SymbolArt::new(Some(&d)), NodeId(9), g).unwrap().unwrap();
    assert_eq!(art.children().map_or(0, |c| c.len()), 1);
    let deep = object(EXTRUDE, json!({"graphics": [{"symbol": "Deep"}]}));
    let parts = super::super::three_d_meshes_in(Some(&d), &deep).unwrap();
    let Some(g) = parts.iter().find_map(|p| p.graphics.as_ref()) else { panic!("no graphics") };
    assert_eq!(mesh_graphics_art(&mut SymbolArt::new(Some(&d)), NodeId(9), g), Ok(None));
}

#[test]
fn symbols_nested_too_deep_are_refused_and_not_drawn() {
    let mut d = document();
    // Symbol `N{k}` holds an instance of `N{k-1}`, and `N0` is a square.
    d.symbols.push(Symbol { dynamic: false, name: "N0".into(), art: Arc::new(square(0, Rect::new(0.0, 0.0, 10.0, 10.0), Paint::solid(red()))) });
    for k in 1..=MAX_NESTING + 1 {
        let instance = Node::new(NodeId(k as u64), NodeKind::SymbolInstance { symbol: format!("N{}", k - 1), xf: Affine::IDENTITY });
        d.symbols.push(Symbol { dynamic: false, name: format!("N{k}"), art: Arc::new(instance) });
    }
    let deepest = format!("N{MAX_NESTING}");
    let p = json!({"graphics": [{"symbol": deepest}]});
    assert!(validate_three_d_in(Some(&d), &object(EXTRUDE, p.clone()), EXTRUDE, &p).is_ok());
    assert_eq!(graphics_in(&solid_art_in(Some(&d), &object(EXTRUDE, p)).unwrap()).len(), 1);
    let past = format!("N{}", MAX_NESTING + 1);
    let p = json!({"graphics": [{"symbol": past}]});
    let e = validate_three_d_in(Some(&d), &object(EXTRUDE, p.clone()), EXTRUDE, &p).unwrap_err();
    assert!(e.contains("nest"), "{e}");
    assert!(graphics_in(&solid_art_in(Some(&d), &object(EXTRUDE, p)).unwrap()).is_empty());
}

/// [`document`] with symbols `F0` to `F{levels}`: `F0` is a square with no fill or stroke, and each
/// `F{k}` is a group of `fan` instances of `F{k-1}`. `F{levels}` repeats `F0` `fan` to the power
/// `levels` times and paints nothing.
fn fan_out_document(fan: usize, levels: usize) -> Document {
    let mut d = document();
    d.symbols.push(Symbol { dynamic: false, name: "F0".into(), art: Arc::new(square(0, Rect::new(0.0, 0.0, 10.0, 10.0), Paint::None)) });
    for k in 1..=levels {
        let instances = (0..fan)
            .map(|i| Arc::new(Node::new(NodeId(i as u64 + 1), NodeKind::SymbolInstance { symbol: format!("F{}", k - 1), xf: Affine::IDENTITY })))
            .collect();
        d.symbols.push(Symbol { dynamic: false, name: format!("F{k}"), art: Arc::new(Node::group(NodeId(fan as u64 + 1), instances)) });
    }
    d
}

#[test]
fn unpainted_symbols_that_fan_out_are_refused_and_not_drawn() {
    // Five instances at each of the most levels symbols may nest: 390,625 squares, none painted.
    let d = fan_out_document(5, MAX_NESTING);
    let top = format!("F{MAX_NESTING}");
    let symbol = d.symbols.iter().find(|s| s.name == top).unwrap();
    let mut work = 0;
    let Err(e) = pieces_of(&d, symbol, &mut work) else { panic!("the fan-out was read in full") };
    assert!(e.contains("too many objects"), "{e}");
    // The count stops at the limit instead of reading the rest.
    assert_eq!(work, MAX_WORK);
    let p = json!({"graphics": [{"symbol": top}]});
    let e = validate_three_d_in(Some(&d), &object(EXTRUDE, p.clone()), EXTRUDE, &p).unwrap_err();
    assert!(e.contains("too many objects"), "{e}");
    // The oversized symbol exhausts the budget, so the later graphic is left out too.
    let both = object(EXTRUDE, json!({"graphics": [{"symbol": top}, {"symbol": "Mark"}]}));
    assert!(graphics_in(&solid_art_in(Some(&d), &both).unwrap()).is_empty());
    let parts = super::super::three_d_meshes_in(Some(&d), &both).unwrap();
    let Some(g) = parts.iter().find_map(|p| p.graphics.as_ref()) else { panic!("no graphics") };
    assert_eq!(mesh_graphics_art(&mut SymbolArt::new(Some(&d)), NodeId(9), g), Ok(None));
}

#[test]
fn a_symbol_read_that_exhausts_the_budget_refuses_later_uncached_reads() {
    let d = fan_out_document(5, MAX_NESTING);
    let mut symbols = SymbolArt::new(Some(&d));
    let top = format!("F{MAX_NESTING}");
    for name in [top.as_str(), "Mark"] {
        let Err(error) = symbols.pieces(name).unwrap() else { panic!("{name} fit in the remaining budget") };
        assert_eq!(error, TOO_MANY_OBJECTS);
        assert_eq!(symbols.work, MAX_WORK);
    }
    assert!(!SymbolArt::new(Some(&d)).pieces("Mark").unwrap().unwrap().is_empty());
}

#[test]
fn the_hidden_objects_of_each_placed_symbol_count_too() {
    // "Hidden" holds a quarter of the limit's squares in a hidden group, which draws nothing and
    // is not visited. Each instance still counts every object of the art it copies.
    let mut d = document();
    let squares = (0..MAX_WORK / 4).map(|i| Arc::new(square(i as u64 + 10, Rect::new(0.0, 0.0, 1.0, 1.0), Paint::solid(red())))).collect();
    let mut hidden = Node::group(NodeId(1), squares);
    hidden.visible = false;
    let shown = square(2, Rect::new(0.0, 0.0, 10.0, 10.0), Paint::solid(red()));
    d.symbols.push(Symbol { dynamic: false, name: "Hidden".into(), art: Arc::new(Node::group(NodeId(3), vec![Arc::new(hidden), Arc::new(shown)])) });
    let instances = |n: usize| {
        let list =
            (0..n).map(|i| Arc::new(Node::new(NodeId(i as u64 + 4), NodeKind::SymbolInstance { symbol: "Hidden".into(), xf: Affine::IDENTITY })));
        Symbol { dynamic: false, name: format!("Hidden{n}"), art: Arc::new(Node::group(NodeId(99), list.collect())) }
    };
    // Three copies fit the limit and draw their shown squares; five do not.
    let three = instances(3);
    assert_eq!(pieces_of(&d, &three, &mut 0).map(|p| p.len()), Ok(3));
    let Err(e) = pieces_of(&d, &instances(5), &mut 0) else { panic!("the copies were read in full") };
    assert!(e.contains("too many objects"), "{e}");
}

#[test]
fn copying_symbol_art_charges_for_ruler_guides() {
    let mut d = document();
    let guide = Arc::new(Node::new(NodeId(10), NodeKind::RulerGuide { vertical: true, pos: 0.0, angle: 0.0, artboard: None }));
    let mut hidden = Node::group(NodeId(11), vec![guide]);
    hidden.visible = false;
    d.symbols.push(Symbol { dynamic: false, name: "Guides".into(), art: Arc::new(hidden) });
    let instance = Symbol {
        dynamic: false,
        name: "PlacedGuides".into(),
        art: Arc::new(Node::new(NodeId(12), NodeKind::SymbolInstance { symbol: "Guides".into(), xf: Affine::IDENTITY })),
    };

    // The walk visits the instance, the art's root, which draws though it is hidden, and its
    // guide. The copy count also visits the root and the guide.
    assert!(pieces_of(&d, &instance, &mut (MAX_WORK - 5)).unwrap().is_empty());
    let Err(e) = pieces_of(&d, &instance, &mut (MAX_WORK - 4)) else { panic!("the guide was not charged") };
    assert!(e.contains("too many objects"), "{e}");
}

/// A mapped symbol whose art's root is hidden draws, directly and through an instance in another
/// symbol, and the hidden objects inside its art stay out.
#[test]
fn a_mapped_symbol_whose_root_is_hidden_draws() {
    let mut d = document();
    let mut inside = square(11, Rect::new(20.0, 0.0, 30.0, 10.0), Paint::solid(red()));
    inside.visible = false;
    let shown = square(12, Rect::new(0.0, 0.0, 10.0, 10.0), Paint::solid(red()));
    let mut root = Node::group(NodeId(13), vec![Arc::new(inside), Arc::new(shown)]);
    root.visible = false;
    let hidden = Symbol { dynamic: false, name: "Hidden".into(), art: Arc::new(root) };
    d.symbols.push(hidden.clone());
    let instance = Node::new(NodeId(14), NodeKind::SymbolInstance { symbol: "Hidden".into(), xf: Affine::IDENTITY });
    let holder = Symbol { dynamic: false, name: "Holder".into(), art: Arc::new(Node::group(NodeId(15), vec![Arc::new(instance)])) };
    for symbol in [&hidden, &holder] {
        assert_eq!(pieces_of(&d, symbol, &mut 0).map(|p| p.len()), Ok(1), "{}", symbol.name);
    }
}

#[test]
fn each_member_of_a_compound_path_counts() {
    let compound = |members: usize| {
        let children = (0..members).map(|i| Arc::new(square(i as u64 + 2, Rect::new(0.0, 0.0, 1.0, 1.0), Paint::None))).collect();
        let mut c = Node::new(NodeId(1), NodeKind::Compound { children, rule: FillRule::EvenOdd });
        c.appearance = Appearance::basic(Paint::solid(red()), Paint::None, 0.0).into();
        Symbol { dynamic: false, name: format!("Compound{members}"), art: Arc::new(c) }
    };
    // A compound path paints once, with every member's subpaths.
    assert_eq!(pieces_of(&document(), &compound(3), &mut 0).map(|p| p.len()), Ok(1));
    let Err(e) = pieces_of(&document(), &compound(MAX_WORK), &mut 0) else { panic!("the members were read in full") };
    assert!(e.contains("too many objects"), "{e}");
}

#[test]
fn symbol_reads_are_cached_by_name() {
    let d = document();
    let mut symbols = SymbolArt::new(Some(&d));
    let mark = symbols.pieces("Mark").unwrap().unwrap();
    let work = symbols.work;
    assert!(work > 0 && !mark.is_empty());
    let again = symbols.pieces("Mark").unwrap().unwrap();
    assert!(Arc::ptr_eq(&mark, &again));
    assert_eq!(symbols.work, work);
    assert!(symbols.pieces("Missing").is_none());
    assert_eq!(symbols.work, work);
}

#[test]
fn distinct_graphic_symbols_share_one_work_limit() {
    let mut d = document();
    let square = Arc::new(square(10, Rect::new(0.0, 0.0, 1.0, 1.0), Paint::None));
    let make_symbol =
        |i: usize| Symbol { dynamic: false, name: format!("Blank{i}"), art: Arc::new(Node::group(NodeId(11), vec![square.clone(); MAX_WORK / 3])) };
    let first = make_symbol(0);
    let mut work = 0;
    assert!(pieces_of(&d, &first, &mut work).unwrap().is_empty());
    let fit = MAX_WORK / work;
    assert!(fit > 0 && fit < MAX_GRAPHICS);
    d.symbols.push(first);
    d.symbols.extend((1..=fit).map(make_symbol));

    let check = |graphics: Vec<Value>| validate_symbols(&mut SymbolArt::new(Some(&d)), &json!({"graphics": graphics}));
    let distinct = |count| (0..count).map(|i| json!({"symbol": format!("Blank{i}")})).collect();
    assert_eq!(check(distinct(fit)), Ok(()));
    let e = check(distinct(fit + 1)).unwrap_err();
    assert!(e.contains("too many objects"), "{e}");
    assert_eq!(check(vec![json!({"symbol": "Blank0"}); MAX_GRAPHICS]), Ok(()));
}

/// A document whose unpainted symbol and Mark together fill the symbol-read budget.
fn document_with_expensive_unpainted_art() -> Document {
    let mut d = document();
    let room = {
        let mut symbols = SymbolArt::new(Some(&d));
        assert!(symbols.pieces("Mark").unwrap().is_ok());
        MAX_WORK - symbols.work
    };
    // The group itself takes one step and each unpainted square takes one.
    let square = Arc::new(square(10, Rect::new(0.0, 0.0, 1.0, 1.0), Paint::None));
    d.symbols.push(Symbol { dynamic: false, name: "Blank".into(), art: Arc::new(Node::group(NodeId(11), vec![square; room - 1])) });
    d
}

#[test]
fn planar_graphics_reuse_symbol_art_across_members() {
    let d = document_with_expensive_unpainted_art();
    let count = 2;
    let step = 80.0 / count as f64;
    // Each member's blend gives it its own placement. The second placement can only draw
    // Mark if it reuses the first placement's symbol art.
    let members = (0..count)
        .map(|i| {
            let x = i as f64 * step;
            let mut member = square(i as u64 + 2, Rect::new(x, 0.0, x + step / 2.0, 10.0), Paint::solid(Color::rgb(0.5, 0.5, 0.5)));
            member.blend = BlendMode::Multiply;
            Arc::new(member)
        })
        .collect();
    let mut group = Node::group(NodeId(1), members);
    let p = json!({
        "rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0, "shade": false,
        "graphics": [{"symbol": "Blank"}, {"symbol": "Mark", "scale": 1000.0}]
    });
    group.appearance.effects.push(crate::new_effect(EXTRUDE, &p).unwrap());
    let drawn = graphics_in(&solid_art_in(Some(&d), &group).unwrap()).len();
    assert_eq!(drawn, count, "one graphic for each member");
}

#[test]
fn inflate_graphics_reuse_symbol_art_across_members() {
    let d = document_with_expensive_unpainted_art();
    let count = 2;
    let step = 8.0 / count as f64;
    // The members are disjoint and all fit under the same centered 10 × 10 Mark.
    let bounds = |i: usize| {
        let x = i as f64 * step;
        Rect::new(x, 0.0, x + step / 2.0, step / 2.0)
    };
    let members = (0..count).map(|i| Arc::new(square(i as u64 + 2, bounds(i), Paint::solid(Color::rgb(0.5, 0.5, 0.5))))).collect();
    let group = Node::group(NodeId(1), members);
    let marked_members = |graphics: Value| {
        let p = json!({
            "rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0, "perspectiveAngle": 0.0, "volume": 0.0, "shade": false,
            "graphics": graphics
        });
        let mut group = group.clone();
        group.appearance.effects.push(crate::new_effect(INFLATE, &p).unwrap());
        let art = solid_art_in(Some(&d), &group).unwrap();
        let marks: Vec<Rect> = red_parts(&art).iter().filter_map(PathData::bounds).collect();
        (0..count).filter(|i| marks.iter().any(|mark| bounds(*i).contains(mark.center()))).count()
    };
    assert_eq!(marked_members(json!([{"symbol": "Mark"}])), count);
    let drawn = marked_members(json!([{"symbol": "Blank"}, {"symbol": "Mark"}]));
    assert_eq!(drawn, count, "every member draws Mark");
}

#[test]
fn a_solid_in_a_transparent_gradient_keeps_its_graphic() {
    use vectorcraft_doc::color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let d = document();
    let mut stop = GradientStop::new(1.0, red());
    stop.opacity = 0.25;
    let gradient = GradientPaint::new(Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, red()), stop]));
    // Under a colored light the faces are drawn opaque and masked by the gradient's transparency.
    let mut n = object(EXTRUDE, json!({"shade": true, "lights": [{"color": "#ff8080"}], "graphics": [{"symbol": "Mark"}]}));
    if let Some(AppearanceItem::Fill(f)) = n.appearance.items.first_mut() {
        f.paint = Paint::Gradient(Box::new(gradient));
    }
    let art = solid_art_in(Some(&d), &n).unwrap();
    let mut masked = false;
    art.walk(&mut |c| masked |= c.extras().mask.is_some());
    assert!(masked);
    assert_eq!(graphics_in(&art).len(), 1);
    // Each graphic clip group in `art`, in drawing order: whether it carries an opacity mask.
    let masks = |art: &Node| {
        let mut out = vec![];
        art.walk(&mut |c| {
            if let NodeKind::Group { children, clip: true } = &c.kind
                && let [_, inner] = children.as_slice()
                && matches!(inner.kind, NodeKind::Group { clip: false, .. })
            {
                out.push(c.extras().mask.is_some());
            }
        });
        out
    };
    // The graphic carries the cap's mask, so it is hidden where the gradient is transparent.
    assert_eq!(masks(&art), vec![true]);
    // With an opaque stroke drawn after the fill, the fill and the stroke share one graphic, drawn
    // after the stroke's cap as for a fill without a mask, and it takes the stroke's surface,
    // which carries no mask.
    n.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 4.0)));
    assert_eq!(masks(&solid_art_in(Some(&d), &n).unwrap()), vec![false]);
}

/// The paths of `art`'s faces in drawing order (a face lit by a colored light is a clip group: its
/// clipping path), leaving out the graphics (clip groups of solid-color paths).
fn face_paths(art: &Node) -> Vec<PathData> {
    fn walk(n: &Node, out: &mut Vec<PathData>) {
        match &n.kind {
            NodeKind::Group { children, clip: true } => {
                let graphic = children.get(1).is_some_and(|inner| match &inner.kind {
                    NodeKind::Group { children: paths, clip: false } => paths.iter().all(|p| {
                        p.path_data().is_some()
                            && p.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Fill(f) if f.paint.color().is_some()))
                    }),
                    _ => false,
                });
                if !graphic {
                    out.extend(children.first().and_then(|c| c.path_data()).cloned());
                }
            }
            NodeKind::Group { children, .. } => children.iter().for_each(|c| walk(c, out)),
            _ => out.extend(n.path_data().cloned()),
        }
    }
    let mut out = vec![];
    walk(art, &mut out);
    out
}

/// The graphics in `art` (clip groups of solid-color paths), in drawing order: for each, how many
/// faces ([`face_paths`]) are drawn before it, whether it carries an opacity mask, its opacity and
/// its blending mode.
fn graphic_places(art: &Node) -> Vec<(usize, bool, f32, BlendMode)> {
    fn walk(n: &Node, faces: &mut usize, out: &mut Vec<(usize, bool, f32, BlendMode)>) {
        match &n.kind {
            NodeKind::Group { children, clip: true } => {
                let graphic = children.get(1).is_some_and(|inner| match &inner.kind {
                    NodeKind::Group { children: paths, clip: false } => paths.iter().all(|p| {
                        p.path_data().is_some()
                            && p.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Fill(f) if f.paint.color().is_some()))
                    }),
                    _ => false,
                });
                if graphic {
                    out.push((*faces, n.extras().mask.is_some(), n.opacity, n.blend));
                } else if children.first().and_then(|c| c.path_data()).is_some() {
                    *faces += 1;
                }
            }
            NodeKind::Group { children, .. } => children.iter().for_each(|c| walk(c, faces, out)),
            _ => *faces += usize::from(n.path_data().is_some()),
        }
    }
    let mut out = vec![];
    walk(art, &mut 0, &mut out);
    out
}

/// A turned solid in a gradient with transparent stops under a colored light, with a dashed stroke
/// and a graphic, draws its fill's and its stroke's faces in the one order it draws them in without
/// the graphic, and draws the graphic once, where it goes in a gradient without transparent stops:
/// after the stroke's cap, without a mask.
#[test]
fn a_transparent_gradient_with_a_graphic_keeps_the_shared_face_order() {
    use vectorcraft_doc::color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let d = document();
    // A red gradient whose last stop has opacity `last`.
    let gradient = |last: f32| {
        let mut stop = GradientStop::new(1.0, red());
        stop.opacity = last;
        GradientPaint::new(Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, red()), stop]))
    };
    let solid = |fill: &GradientPaint, graphics: Value| {
        let mut n = object(
            EXTRUDE,
            json!({"rotationX": -20.0, "rotationY": -40.0, "depth": 60.0, "shade": true, "lights": [{"color": "#ff8080"}], "graphics": graphics}),
        );
        if let Some(AppearanceItem::Fill(f)) = n.appearance.items.first_mut() {
            f.paint = Paint::Gradient(Box::new(fill.clone()));
        }
        // A gradient stroke: a solid color under the colored light would be one composite.
        let blues = Gradient::new(
            GradientKind::Linear,
            vec![GradientStop::new(0.0, Color::rgb(0.0, 0.0, 1.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 0.5))],
        );
        let mut stroke = StrokeLayer::new(Paint::Gradient(Box::new(GradientPaint::new(blues))), 6.0);
        stroke.dash = Some(vectorcraft_doc::Dash { pattern: vec![12.0, 12.0], offset: 0.0, align_corners: false });
        n.appearance.items.push(AppearanceItem::Stroke(stroke));
        solid_art_in(Some(&d), &n).unwrap()
    };
    let masked = gradient(0.25);
    let with = solid(&masked, json!([{"symbol": "Mark"}]));
    let without = solid(&masked, json!([]));
    assert!(face_paths(&without).len() > 20, "the faces are found");
    assert_eq!(face_paths(&with), face_paths(&without), "the faces in one order");
    let mut mask = false;
    with.walk(&mut |c| mask |= c.extras().mask.is_some());
    assert!(mask, "the fill's faces carry the gradient's mask");
    let opaque = solid(&gradient(1.0), json!([{"symbol": "Mark"}]));
    assert_eq!(face_paths(&opaque), face_paths(&with));
    let places = graphic_places(&with);
    assert_eq!(places.iter().map(|(_, mask, opacity, blend)| (*mask, *opacity, *blend)).collect::<Vec<_>>(), [(false, 1.0, BlendMode::Normal)]);
    assert_eq!(places, graphic_places(&opaque), "drawn where a fill without a mask draws it");
}

/// A plane in a gradient with transparent stops under a colored light draws its graphic with the
/// fill's mask, and with a dashed stroke draws it once, after the stroke, without a mask.
#[test]
fn a_plane_in_a_transparent_gradient_with_a_stroke_draws_its_graphic_once() {
    use vectorcraft_doc::color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let d = document();
    let mut stop = GradientStop::new(1.0, red());
    stop.opacity = 0.25;
    let gradient = GradientPaint::new(Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, red()), stop]));
    let mut n = object(ROTATE, json!({"shade": true, "lights": [{"color": "#ff8080"}], "graphics": [{"symbol": "Mark"}]}));
    if let Some(AppearanceItem::Fill(f)) = n.appearance.items.first_mut() {
        f.paint = Paint::Gradient(Box::new(gradient));
    }
    let places = graphic_places(&solid_art_in(Some(&d), &n).unwrap());
    assert_eq!(places.iter().map(|(_, mask, ..)| *mask).collect::<Vec<_>>(), [true]);
    let mut stroke = StrokeLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 6.0);
    stroke.dash = Some(vectorcraft_doc::Dash { pattern: vec![12.0, 12.0], offset: 0.0, align_corners: false });
    n.appearance.items.push(AppearanceItem::Stroke(stroke));
    let art = solid_art_in(Some(&d), &n).unwrap();
    let places = graphic_places(&art);
    assert_eq!(places, [(face_paths(&art).len(), false, 1.0, BlendMode::Normal)], "one graphic, drawn after every face");
}

/// Members of a group share a graphic only when neither surface carries an opacity mask, while
/// one member's fill and stroke share theirs.
#[test]
fn members_in_transparent_gradients_keep_graphics_of_their_own() {
    use vectorcraft_doc::color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let d = document();
    let mut stop = GradientStop::new(1.0, red());
    stop.opacity = 0.25;
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, red()), stop]))));
    let gray = Paint::solid(Color::rgb(0.5, 0.5, 0.5));
    let (left, right) = (Rect::new(0.0, 0.0, 50.0, 100.0), Rect::new(50.0, 0.0, 100.0, 100.0));
    // Whether each graphic drawn on the group of `members` carries an opacity mask, in order.
    let masks = |members: Vec<Node>| {
        let mut group = Node::group(NodeId(3), members.into_iter().map(Arc::new).collect());
        let p = json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0, "shade": true, "lights": [{"color": "#ff8080"}], "graphics": [{"symbol": "Mark", "scale": 1000.0}]});
        group.appearance.effects.push(crate::new_effect(EXTRUDE, &p).unwrap());
        let mut masks: Vec<bool> = graphic_places(&solid_art_in(Some(&d), &group).unwrap()).iter().map(|(_, mask, ..)| *mask).collect();
        masks.sort_unstable();
        masks
    };
    assert_eq!(masks(vec![square(1, left, gradient.clone()), square(2, right, gradient.clone())]), [true, true]);
    // With a dashed stroke, the first member's fill and stroke share one graphic, without a mask.
    let mut stroked = square(1, left, gradient.clone());
    let mut stroke = StrokeLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 6.0);
    stroke.dash = Some(vectorcraft_doc::Dash { pattern: vec![12.0, 12.0], offset: 0.0, align_corners: false });
    stroked.appearance.items.push(AppearanceItem::Stroke(stroke));
    assert_eq!(masks(vec![stroked, square(2, right, gradient.clone())]), [false, true]);
    // A member with a gray stroke listed before its fill in the gradient does not share its
    // graphic with the gray member after it.
    let mut layered = square(1, left, gradient);
    layered.appearance.items.insert(0, AppearanceItem::Stroke(StrokeLayer::new(gray.clone(), 6.0)));
    assert_eq!(masks(vec![layered, square(2, right, gray)]), [false, true]);
}

#[test]
fn a_cap_with_a_hole_keeps_the_hole_out_of_the_graphic() {
    let d = document();
    let outer = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)).to_bezpath();
    let hole = shapes::rectangle(Rect::new(30.0, 30.0, 70.0, 70.0)).to_bezpath().reverse_subpaths();
    let mut ring = outer;
    ring.extend(hole.iter());
    for flip in [false, true] {
        let ring = if flip { ring.reverse_subpaths() } else { ring.clone() };
        let mut n =
            Node::path(NodeId(7), PathData::from_bezpath(&ring), Appearance::basic(Paint::solid(Color::rgb(0.5, 0.5, 0.5)), Paint::None, 0.0));
        let p = json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0, "shade": false, "graphics": [{"symbol": "Mark", "scale": 2000.0}]});
        n.appearance.effects.push(crate::new_effect(EXTRUDE, &p).unwrap());
        let art = solid_art_in(Some(&d), &n).unwrap();
        let mut clips = vec![];
        art.walk(&mut |c| {
            if let NodeKind::Group { children, clip: true } = &c.kind {
                clips.push(children[0].path_data().unwrap().to_bezpath());
            }
        });
        assert_eq!(clips.len(), 1, "flip {flip}");
        assert_ne!(clips[0].winding(Point::new(10.0, 10.0)), 0, "flip {flip}: the ring is inside the clip");
        assert_eq!(clips[0].winding(Point::new(50.0, 50.0)), 0, "flip {flip}: the hole is outside it");
    }
}

#[test]
fn a_graphic_starts_inside_its_object() {
    let d = document();
    let frame = graphic_frame(Some(&d), &object(EXTRUDE, json!({})), None).unwrap();
    assert_eq!(frame.fitting_scale(Rect::new(0.0, 0.0, 10.0, 10.0)), 100.0);
    assert!((frame.fitting_scale(Rect::new(0.0, 0.0, 400.0, 200.0)) - 25.0).abs() < 1e-9);
    assert_eq!(super::super::graphic_bounds(&d, "Mark"), Some(Rect::new(500.0, 500.0, 510.0, 510.0)));
}

#[test]
fn a_symbol_instance_in_a_graphic_draws_as_the_canvas_shows_it() {
    let mut d = document();
    let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    // A dynamic symbol whose instance in "Changed" fills its square blue instead of red.
    d.symbols.push(Symbol { dynamic: true, name: "Dynamic".into(), art: Arc::new(square(0, Rect::new(0.0, 0.0, 10.0, 10.0), Paint::solid(red()))) });
    let mut changed = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "Dynamic".into(), xf: Affine::IDENTITY });
    changed.extras_mut().symbol_overrides =
        vec![vectorcraft_doc::symbol_overrides::SymbolOverride { fill: Some(blue.clone()), ..Default::default() }];
    d.symbols.push(Symbol { dynamic: false, name: "Changed".into(), art: Arc::new(changed) });
    let pieces = pieces_of(&d, d.symbols.iter().find(|s| s.name == "Changed").unwrap(), &mut 0).unwrap();
    assert_eq!(pieces.iter().map(|p| p.paint.clone()).collect::<Vec<_>>(), [blue]);
    // A symbol with 9-slice guides, a 100 × 100 square with a 10 × 10 one in its corner, placed
    // three times as wide: the corner keeps its width while the rest stretches.
    let corner = square(2, Rect::new(0.0, 0.0, 10.0, 10.0), Paint::solid(red()));
    let whole = square(3, Rect::new(0.0, 0.0, 100.0, 100.0), Paint::solid(red()));
    d.symbols.push(Symbol { dynamic: false, name: "Sliced".into(), art: Arc::new(Node::group(NodeId(4), vec![Arc::new(whole), Arc::new(corner)])) });
    d.set_symbol_nine_slice("Sliced", Some(vectorcraft_doc::SymbolNineSlice::default()));
    let wide = Node::new(NodeId(5), NodeKind::SymbolInstance { symbol: "Sliced".into(), xf: Affine::scale_non_uniform(3.0, 1.0) });
    d.symbols.push(Symbol { dynamic: false, name: "Wide".into(), art: Arc::new(wide) });
    let pieces = pieces_of(&d, d.symbols.iter().find(|s| s.name == "Wide").unwrap(), &mut 0).unwrap();
    let widths: Vec<f64> = pieces.iter().map(|p| p.path.bounds().unwrap().width()).collect();
    assert_eq!(widths.len(), 2);
    assert!((widths[1] / widths[0] - 1.0 / 30.0).abs() < 1e-6, "{widths:?}");
    // With a gradient, the square crossing the guides is cut at them: its pieces cover the
    // placed 300 × 100 once, not one whole copy for each cell.
    use vectorcraft_doc::color::{Gradient, GradientPaint};
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let shaded = square(6, Rect::new(0.0, 0.0, 100.0, 100.0), gradient);
    d.symbols.push(Symbol { dynamic: false, name: "Shaded".into(), art: Arc::new(Node::group(NodeId(7), vec![Arc::new(shaded)])) });
    d.set_symbol_nine_slice("Shaded", Some(vectorcraft_doc::SymbolNineSlice::default()));
    let wide = Node::new(NodeId(8), NodeKind::SymbolInstance { symbol: "Shaded".into(), xf: Affine::scale_non_uniform(3.0, 1.0) });
    d.symbols.push(Symbol { dynamic: false, name: "WideShaded".into(), art: Arc::new(wide) });
    let pieces = pieces_of(&d, d.symbols.iter().find(|s| s.name == "WideShaded").unwrap(), &mut 0).unwrap();
    let area: f64 = pieces.iter().map(|p| p.path.to_bezpath().area().abs()).sum();
    assert!((area - 30_000.0).abs() < 1e-3, "{area}");
}

fn document_with_stretched_sliced_symbol() -> Document {
    let mut d = document();
    let mut art = square(1, Rect::new(0.0, 0.0, 100.0, 100.0), Paint::solid(red()));
    let mask = square(2, Rect::new(0.0, 0.0, 100.0, 100.0), Paint::solid(red()));
    art.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
    let name = "Sliced";
    d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
    d.set_symbol_nine_slice(name, Some(vectorcraft_doc::SymbolNineSlice::default()));
    let xf = Affine::scale_non_uniform(3.0, 1.0);
    let wide = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: name.into(), xf });
    d.symbols.push(Symbol { dynamic: false, name: "Wide".into(), art: Arc::new(wide) });
    d
}

#[test]
fn a_sliced_symbol_instance_checks_the_placement_budget_before_placing() {
    let d = document_with_stretched_sliced_symbol();
    let instance = d.symbols.iter().find(|s| s.name == "Wide").unwrap();
    let NodeKind::SymbolInstance { symbol, xf } = &instance.art.kind else { panic!("expected a symbol instance") };
    let art = &d.symbols.iter().find(|s| s.name == *symbol).unwrap().art;
    // The art is counted once to copy it and once for the boxes its guides are measured from.
    let before_placement = instance.art.count() + 2 * art.count_with_masks();
    let estimate = d.symbol_slice_map(symbol, *xf).unwrap().most_placed_unclipped(art, &d);
    let estimate = usize::try_from(estimate).unwrap();
    let placed = d.place_symbol_art_unclipped(symbol, art, *xf).unwrap();

    // The placement estimate includes the opacity mask. The walk of the placed art skips it.
    let mut charged = 0;
    assert!(!pieces_of(&d, instance, &mut charged).unwrap().is_empty());
    assert_eq!(charged, before_placement + estimate + placed.count());

    let mut work = MAX_WORK - (before_placement + estimate - 1);
    let Err(error) = pieces_of(&d, instance, &mut work) else { panic!("the placement estimate exceeded the remaining budget") };
    assert_eq!(error, TOO_MANY_OBJECTS);
    assert_eq!(work, MAX_WORK);
}

#[test]
fn successful_symbol_reads_charge_the_same_work_in_either_order() {
    let d = document_with_stretched_sliced_symbol();
    let work_for = |name: &str| {
        let mut symbols = SymbolArt::new(Some(&d));
        assert!(symbols.pieces(name).unwrap().is_ok());
        symbols.work
    };
    // Leave exactly enough room for the charges measured from the two individual reads.
    let start = MAX_WORK - work_for("Wide") - work_for("Mark");
    for order in [["Wide", "Mark"], ["Mark", "Wide"]] {
        let mut symbols = SymbolArt::new(Some(&d));
        symbols.work = start;
        for name in order {
            assert!(symbols.pieces(name).unwrap().is_ok(), "{name} should fit when reading {order:?}");
        }
        assert_eq!(symbols.work, MAX_WORK);
    }
}

#[test]
fn a_graphic_leaves_out_the_original_shapes_of_a_shaper_group_in_its_symbol() {
    let mut d = document();
    let shown = Rect::new(500.0, 500.0, 510.0, 510.0);
    let mut sources = Node::group(NodeId(10), vec![Arc::new(square(11, Rect::new(480.0, 480.0, 560.0, 560.0), Paint::solid(Color::BLACK)))]);
    sources.name = Some(vectorcraft_doc::shaper::SOURCES.into());
    sources.opacity = 0.0;
    let mut art = Node::group(NodeId(12), vec![Arc::new(sources), Arc::new(square(13, shown, Paint::solid(red())))]);
    d.symbols.push(Symbol { dynamic: false, name: "Unmarked".into(), art: Arc::new(art.clone()) });
    art.extras_mut().shaper = Some(Box::default());
    d.symbols.push(Symbol { dynamic: false, name: "Shaped".into(), art: Arc::new(art) });
    let mut symbols = SymbolArt::new(Some(&d));
    let pieces = symbols.pieces("Shaped").unwrap().unwrap();
    assert_eq!(pieces.iter().map(|p| p.paint.clone()).collect::<Vec<_>>(), [Paint::solid(red())]);
    // The graphic is centered on and sized by the shapes the group shows.
    let natural = d.symbol_natural_xf("Shaped").transform_rect_bbox(shown);
    assert!(close(art_bounds(&d, "Shaped").unwrap(), natural), "{:?} {natural:?}", art_bounds(&d, "Shaped"));
    // The first member of a group that is no Shaper group is drawn.
    assert_eq!(symbols.pieces("Unmarked").unwrap().map(|p| p.len()), Ok(2));
}

/// Black type "H", 24 pt, at (20, 40), followed by an inline graphic of `symbol`.
fn type_showing(symbol: &str) -> Node {
    let style = CharStyle { size: 24.0, fill: Paint::solid(Color::BLACK), ..CharStyle::default() };
    let mut text = TextObject::point(Point::new(20.0, 40.0), "H", style.clone());
    text.runs.push(TextRun::inline(InlineArt::new(symbol), style));
    Node::new(NodeId(30), NodeKind::Text(Box::new(text)))
}

/// The bounds of the pieces of symbol `name` that `paint` fills.
fn painted(d: &Document, name: &str, paint: &Paint) -> Vec<Rect> {
    let symbol = d.symbols.iter().find(|s| s.name == name).unwrap();
    pieces_of(d, symbol, &mut 0).unwrap().iter().filter(|p| p.paint == *paint).filter_map(|p| p.path.bounds()).collect()
}

/// Type in a mapped symbol draws its inline graphics after its letters, at the size the type gives
/// them, directly and through an instance in another symbol.
#[test]
fn type_in_a_mapped_symbol_draws_its_inline_graphics() {
    let mut d = document();
    d.symbols.push(Symbol { dynamic: false, name: "Label".into(), art: Arc::new(type_showing("Mark")) });
    let instance = Node::new(NodeId(31), NodeKind::SymbolInstance { symbol: "Label".into(), xf: Affine::IDENTITY });
    d.symbols.push(Symbol { dynamic: false, name: "Holder".into(), art: Arc::new(instance) });
    for name in ["Label", "Holder"] {
        let (letters, marks) = (painted(&d, name, &Paint::solid(Color::BLACK)), painted(&d, name, &Paint::solid(red())));
        let ([letter], [mark]) = (&letters[..], &marks[..]) else { panic!("{name}: {letters:?} {marks:?}") };
        assert!(mark.x0 >= letter.x1, "{name}: {mark:?} after {letter:?}");
        assert!((mark.height() - 24.0).abs() < 1e-3 && (mark.width() - 24.0).abs() < 1e-3, "{name}: {mark:?}");
    }
    let n = object(EXTRUDE, json!({"graphics": [{"symbol": "Label"}]}));
    let found = graphics_in(&solid_art_in(Some(&d), &n).unwrap());
    assert_eq!(found.iter().map(Vec::len).collect::<Vec<_>>(), [2], "the letter and its graphic are on the cap");
}

/// The strokes of type's characters and of its inline graphics scale with the symbol, as they do in
/// type of that size.
#[test]
fn the_strokes_of_type_in_a_mapped_symbol_scale_with_it() {
    let mut d = document();
    let mut ring = square(0, Rect::new(0.0, 0.0, 10.0, 10.0), Paint::None);
    ring.appearance = Appearance { items: vec![AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(red()), 2.0))], ..Default::default() }.into();
    d.symbols.push(Symbol { dynamic: false, name: "Ring".into(), art: Arc::new(ring) });
    let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    let mut small = type_showing("Ring");
    let NodeKind::Text(text) = &mut small.kind else { panic!("type") };
    (text.runs[0].style.stroke, text.runs[0].style.stroke_width) = (blue.clone(), 1.0);
    let mut large = small.clone();
    large.transform(Affine::scale(5.0), false);
    d.symbols.push(Symbol { dynamic: false, name: "Sized".into(), art: Arc::new(small) });
    d.symbols.push(Symbol { dynamic: false, name: "Large".into(), art: Arc::new(large) });
    // The art of "Sized" is kept in a 20 × 20 square and drawn five times as large.
    d.unknown.insert(vectorcraft_doc::SYMBOL_SIZES.into(), json!({"Sized": [100.0, 100.0]}));
    for paint in [blue, Paint::solid(red())] {
        let (sized, large) = (painted(&d, "Sized", &paint), painted(&d, "Large", &paint));
        let ([sized], [large]) = (&sized[..], &large[..]) else { panic!("one stroke each: {sized:?} {large:?}") };
        assert!(close(*sized, *large), "{sized:?} {large:?}");
    }
}

/// The pattern in an inline graphic's art is placed with the art.
#[test]
fn the_pattern_of_an_inline_graphic_in_a_mapped_symbol_is_placed_with_it() {
    let mut d = document();
    let tiles = |xf| Paint::Pattern { pattern: "Dots".into(), xf };
    let square_at_origin = Rect::new(0.0, 0.0, 10.0, 10.0);
    let art = square(0, square_at_origin, tiles(Affine::IDENTITY));
    d.symbols.push(Symbol { dynamic: false, name: "Tiled".into(), art: Arc::new(art) });
    let label = Symbol { dynamic: false, name: "Label".into(), art: Arc::new(type_showing("Tiled")) };
    d.unknown.insert(vectorcraft_doc::SYMBOL_SIZES.into(), json!({"Label": [100.0, 100.0]}));
    let pieces = pieces_of(&d, &label, &mut 0).unwrap();
    let tiled: Vec<_> =
        pieces.iter().filter_map(|p| if let Paint::Pattern { xf, .. } = &p.paint { Some((*xf, p.path.bounds()?)) } else { None }).collect();
    let [(xf, drawn)] = tiled[..] else { panic!("{tiled:?}") };
    assert!((drawn.width() - 120.0).abs() < 1e-3, "{drawn:?}");
    assert!(close(xf.transform_rect_bbox(square_at_origin), drawn), "{xf:?} {drawn:?}");
}

/// The inline graphics of a clipping path of type are drawn only when the type has a fill or stroke,
/// whether the type or a group of it clips and whether or not its frame is painted.
#[test]
fn type_that_only_clips_in_a_mapped_symbol_leaves_its_inline_graphics_out() {
    let mut d = document();
    let clip_group = |clip: Node| {
        let blue = square(50, Rect::new(0.0, 0.0, 80.0, 80.0), Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
        Node::new(NodeId(51), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(blue)], clip: true })
    };
    let painted_type = type_showing("Mark");
    let mut bare = painted_type.clone();
    let NodeKind::Text(text) = &mut bare.kind else { panic!("type") };
    text.runs.iter_mut().for_each(|r| r.style.fill = Paint::None);
    // The same type in a frame filled green.
    let mut framed = bare.clone();
    let NodeKind::Text(text) = &mut framed.kind else { panic!("type") };
    text.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 60.0)) };
    text.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), Paint::None, 0.0)));
    let grouped = Node::group(NodeId(52), vec![Arc::new(bare.clone())]);
    // Each type draws its graphic when it is not a clipping path. The square is a piece of each clip group.
    let cases = [
        ("Bare", bare.clone(), 1, 1),
        ("Bare clipping", clip_group(bare), 1, 0),
        ("Grouped clipping", clip_group(grouped), 1, 0),
        ("Framed", framed.clone(), 2, 1),
        ("Framed clipping", clip_group(framed), 2, 0),
        ("Painted clipping", clip_group(painted_type), 3, 1),
    ];
    for (name, art, pieces, marks) in cases {
        let symbol = Symbol { dynamic: false, name: name.into(), art: Arc::new(art) };
        assert_eq!(pieces_of(&d, &symbol, &mut 0).map(|p| p.len()), Ok(pieces), "{name}");
        d.symbols.push(symbol);
        assert_eq!(painted(&d, name, &Paint::solid(red())).len(), marks, "{name}");
    }
}

/// Inline graphics nested in one another are drawn as deep as type draws them, and type that shows
/// its own symbol draws only its letters.
#[test]
fn nested_and_cyclic_inline_graphics_in_a_mapped_symbol() {
    let mut d = document();
    let most = vectorcraft_doc::MAX_INLINE_DEPTH;
    // The type of "T1" shows "Mark", and that of each "T{k}" shows "T{k-1}".
    for k in 1..=most + 1 {
        let shown = if k == 1 { "Mark".to_owned() } else { format!("T{}", k - 1) };
        d.symbols.push(Symbol { dynamic: false, name: format!("T{k}"), art: Arc::new(type_showing(&shown)) });
    }
    for (k, marks) in [(most, 1), (most + 1, 0)] {
        let name = format!("T{k}");
        let (letters, drawn) = (painted(&d, &name, &Paint::solid(Color::BLACK)), painted(&d, &name, &Paint::solid(red())));
        assert_eq!((letters.len(), drawn.len()), (k as usize, marks), "{name}");
        // The same type on the canvas draws as many paths.
        let mut paths = 0;
        let outlined = crate::outline_text_with_graphics(&d, &type_showing(&format!("T{}", k - 1))).unwrap();
        outlined.walk(&mut |n| paths += usize::from(matches!(n.kind, NodeKind::Path { .. })));
        assert_eq!(paths, letters.len() + drawn.len(), "{name}");
    }
    d.symbols.push(Symbol { dynamic: false, name: "Loop".into(), art: Arc::new(type_showing("Loop")) });
    assert_eq!(painted(&d, "Loop", &Paint::solid(Color::BLACK)).len(), 1);
    assert_eq!(painted(&d, "T1", &Paint::solid(red())).len(), 1, "a cycle leaves the other symbols as they are");
}

/// The hidden objects in the art of an inline graphic count, as those of a symbol instance do, in
/// the art itself and in a symbol it places. The art of a graphic whose symbol holds the type does
/// not count: the type neither measures nor draws it.
#[test]
fn copying_the_art_of_an_inline_graphic_charges_for_all_of_it() {
    let hidden = 100;
    let mut d = document();
    let blank = Arc::new(square(40, Rect::new(0.0, 0.0, 1.0, 1.0), Paint::None));
    let mut bulk = Node::group(NodeId(41), vec![blank; hidden]);
    bulk.visible = false;
    let shown = square(42, Rect::new(0.0, 0.0, 10.0, 10.0), Paint::solid(red()));
    let bulk = Arc::new(bulk);
    let bulky = Node::group(NodeId(43), vec![bulk.clone(), Arc::new(shown)]);
    d.symbols.push(Symbol { dynamic: false, name: "Bulky".into(), art: Arc::new(bulky) });
    let placed = Node::new(NodeId(44), NodeKind::SymbolInstance { symbol: "Bulky".into(), xf: Affine::IDENTITY });
    d.symbols.push(Symbol { dynamic: false, name: "Placing".into(), art: Arc::new(placed) });
    for shown in ["Bulky", "Placing"] {
        let label = Symbol { dynamic: false, name: "Label".into(), art: Arc::new(type_showing(shown)) };
        assert_eq!(pieces_of(&d, &label, &mut 0).map(|p| p.len()), Ok(2), "{shown}");
        let mut work = MAX_WORK - hidden;
        let Err(e) = pieces_of(&d, &label, &mut work) else { panic!("the hidden objects of {shown} were not charged") };
        assert_eq!((e.as_str(), work), (TOO_MANY_OBJECTS, MAX_WORK), "{shown}");
    }
    // Type leaves out a graphic of the symbol that holds the type.
    let own = Node::group(NodeId(45), vec![bulk, Arc::new(type_showing("Own"))]);
    d.symbols.push(Symbol { dynamic: false, name: "Own".into(), art: Arc::new(own) });
    let own = d.symbols.iter().find(|s| s.name == "Own").unwrap();
    assert_eq!(pieces_of(&d, own, &mut (MAX_WORK - hidden)).map(|p| p.len()), Ok(1));
}

/// Placing the art of an inline graphic copies its anchors, those of hidden objects and linked
/// opacity masks included, and each copy counts in the work that the checks of a plug-in's 3D effects
/// share. The art of an unlinked mask stays where it is and is not copied.
#[test]
fn placing_an_inline_graphic_counts_the_anchors_it_copies() {
    let work = |anchors: usize, mask: Option<bool>| {
        let mut d = document();
        let points: Vec<Point> = (0..anchors).map(|i| Point::new(i as f64, 0.0)).collect();
        let mut line = Node::path(NodeId(40), PathData::single(SubPath::polyline(&points, false)), Appearance::default());
        line.visible = false;
        let mut shown = square(41, Rect::new(0.0, 0.0, 10.0, 10.0), Paint::solid(red()));
        let mut members = vec![];
        match mask {
            Some(linked) => shown.extras_mut().mask = Some(Box::new(OpacityMask { linked, ..OpacityMask::new(line, true) })),
            None => members.push(Arc::new(line)),
        }
        members.push(Arc::new(shown));
        let art = Node::group(NodeId(42), members);
        d.symbols.push(Symbol { dynamic: false, name: "Dense".into(), art: Arc::new(art) });
        let mut label = type_showing("Dense");
        let NodeKind::Text(text) = &mut label.kind else { panic!("type") };
        let graphic = text.runs[1].clone();
        text.runs.push(graphic);
        let label = Symbol { dynamic: false, name: "Label".into(), art: Arc::new(label) };
        let before = graphics_work();
        assert_eq!(pieces_of(&d, &label, &mut 0).map(|p| p.len()), Ok(3), "the letter and two graphics");
        graphics_work() - before
    };
    let more = 2 * 1000 * ANCHOR_WORK as u64;
    assert_eq!(work(1010, None), work(10, None) + more, "1000 more hidden anchors, copied for each of the two graphics");
    assert_eq!(work(1010, Some(true)), work(10, Some(true)) + more, "1000 more anchors in a linked mask");
    assert_eq!(work(1010, Some(false)), work(10, Some(false)), "1000 more anchors in an unlinked mask");
}

/// Symbol `name`, whose art is a blue square clipped by unpainted type with `graphics` inline
/// graphics of `shown`. The type measures the graphics and draws none of them.
fn clipped_by_type(name: &str, shown: &str, graphics: usize) -> Symbol {
    let mut clip = type_showing(shown);
    let NodeKind::Text(text) = &mut clip.kind else { panic!("type") };
    let graphic = text.runs[1].clone();
    text.runs.resize(1 + graphics, graphic);
    text.runs.iter_mut().for_each(|r| r.style.fill = Paint::None);
    let blue = square(50, Rect::new(0.0, 0.0, 80.0, 80.0), Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
    let art = Node::new(NodeId(51), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(blue)], clip: true });
    Symbol { dynamic: false, name: name.into(), art: Arc::new(art) }
}

/// An inline graphic that is not drawn still charges for the art that measuring it copies, once for
/// all the type and reads that show it.
#[test]
fn measuring_an_inline_graphic_charges_for_the_art_it_copies() {
    let hidden = 100;
    let mut d = document();
    let blank = Arc::new(square(40, Rect::new(0.0, 0.0, 1.0, 1.0), Paint::None));
    let mut bulk = Node::group(NodeId(41), vec![blank; hidden]);
    bulk.visible = false;
    let shown = square(42, Rect::new(0.0, 0.0, 10.0, 10.0), Paint::solid(red()));
    let bulky = Node::group(NodeId(43), vec![Arc::new(bulk), Arc::new(shown)]);
    let copies = 3 * bulky.count();
    let instance = Arc::new(Node::new(NodeId(44), NodeKind::SymbolInstance { symbol: "Bulky".into(), xf: Affine::scale(2.0) }));
    let placing = Node::group(NodeId(45), vec![instance; 3]);
    d.symbols.push(Symbol { dynamic: false, name: "Bulky".into(), art: Arc::new(bulky) });
    d.symbols.push(Symbol { dynamic: false, name: "Placing".into(), art: Arc::new(placing) });
    d.symbols.extend([clipped_by_type("One", "Placing", 1), clipped_by_type("Two", "Placing", 2)]);
    let work_for = |names: &[&str]| {
        let mut symbols = SymbolArt::new(Some(&d));
        for name in names {
            assert_eq!(symbols.pieces(name).unwrap().map(|p| p.len()), Ok(1), "{name}");
        }
        symbols.work
    };
    let one = work_for(&["One"]);
    assert_eq!(work_for(&["Two"]), one, "a second graphic of the same symbol is not measured again");
    // The second read charges only what it draws.
    let measured = 2 * one - work_for(&["One", "Two"]);
    assert!(measured >= copies, "{measured} charged for {copies} copied objects");
    let mut symbols = SymbolArt::new(Some(&d));
    symbols.work = MAX_WORK - (measured - 1);
    let Err(error) = symbols.pieces("One").unwrap() else { panic!("the measured art was not charged") };
    assert_eq!((error.as_str(), symbols.work), (TOO_MANY_OBJECTS, MAX_WORK));
}

/// A document whose symbol "Frame", with 9-slice guides, holds a hidden instance of "Bulk"
/// (`bulk` unpainted squares) beside a red square, and whose symbol "Frames" places `copies`
/// instances of "Frame" three times as wide.
fn document_with_hidden_bulk_in_a_sliced_symbol(bulk: usize, copies: usize) -> Document {
    let mut d = document();
    let blank = Arc::new(square(10, Rect::new(0.0, 0.0, 1.0, 1.0), Paint::None));
    d.symbols.push(Symbol { dynamic: false, name: "Bulk".into(), art: Arc::new(Node::group(NodeId(11), vec![blank; bulk])) });
    let mut hidden = Node::new(NodeId(12), NodeKind::SymbolInstance { symbol: "Bulk".into(), xf: Affine::IDENTITY });
    hidden.visible = false;
    let shown = square(13, Rect::new(0.0, 0.0, 100.0, 100.0), Paint::solid(red()));
    let art = Node::group(NodeId(14), vec![Arc::new(hidden), Arc::new(shown)]);
    d.symbols.push(Symbol { dynamic: false, name: "Frame".into(), art: Arc::new(art) });
    d.set_symbol_nine_slice("Frame", Some(vectorcraft_doc::SymbolNineSlice::default()));
    let wide = Affine::scale_non_uniform(3.0, 1.0);
    let copies = (0..copies).map(|i| Arc::new(Node::new(NodeId(i as u64 + 20), NodeKind::SymbolInstance { symbol: "Frame".into(), xf: wide })));
    d.symbols.push(Symbol { dynamic: false, name: "Frames".into(), art: Arc::new(Node::group(NodeId(19), copies.collect())) });
    d
}

#[test]
fn measuring_sliced_art_charges_the_hidden_symbols_it_places() {
    // The drawing walk skips the hidden instance, but measuring the guides' box reads its art.
    let small = document_with_hidden_bulk_in_a_sliced_symbol(1000, 1);
    let mut symbols = SymbolArt::new(Some(&small));
    assert_eq!(symbols.pieces("Frames").unwrap().map(|p| p.len()), Ok(1));
    assert!(symbols.work > 1000, "{}", symbols.work);
    let large = document_with_hidden_bulk_in_a_sliced_symbol(MAX_WORK, 1);
    let mut symbols = SymbolArt::new(Some(&large));
    let Err(error) = symbols.pieces("Frames").unwrap() else { panic!("the measured art was not charged") };
    assert_eq!(error, TOO_MANY_OBJECTS);
}

#[test]
fn sliced_art_is_measured_and_charged_once_for_every_copy() {
    // Charged for each copy, the hidden art would pass the limit: each copy measures through the
    // reader's boxes instead, which measure each symbol once.
    let measured = |copies: usize| {
        let d = document_with_hidden_bulk_in_a_sliced_symbol(1000, copies);
        let mut symbols = SymbolArt::new(Some(&d));
        assert_eq!(symbols.pieces("Frames").unwrap().map(|p| p.len()), Ok(copies), "{copies} copies");
        symbols.boxes.as_ref().map_or(0, SymbolBoxes::art_measured)
    };
    let once = measured(1);
    assert!(once > 0);
    assert_eq!(measured(300), once);
}

#[test]
fn only_linked_masks_charge_the_symbols_the_guides_measure() {
    // The guides measure and place a linked mask with its object, and leave an unlinked one as it is.
    for linked in [false, true] {
        let mut d = document_with_hidden_bulk_in_a_sliced_symbol(MAX_WORK, 1);
        let mut shown = square(13, Rect::new(0.0, 0.0, 100.0, 100.0), Paint::solid(red()));
        let bulk = Node::new(NodeId(15), NodeKind::SymbolInstance { symbol: "Bulk".into(), xf: Affine::IDENTITY });
        let mut mask = vectorcraft_doc::OpacityMask::new(bulk, true);
        mask.linked = linked;
        shown.extras_mut().mask = Some(Box::new(mask));
        let Some(frame) = d.symbols.iter_mut().find(|s| s.name == "Frame") else { panic!("no Frame") };
        frame.art = Arc::new(shown);
        let mut symbols = SymbolArt::new(Some(&d));
        let read = symbols.pieces("Frames").unwrap().map(|p| p.len());
        assert_eq!(read, if linked { Err(TOO_MANY_OBJECTS.to_owned()) } else { Ok(1) }, "linked {linked}");
    }
}

#[test]
fn mesh_pictures_that_share_a_reader_read_each_symbol_once() {
    // Blank and Mark together fill the limit, so a picture after the first draws Mark only when
    // it reuses the first picture's reads.
    let d = document_with_expensive_unpainted_art();
    let n = object(EXTRUDE, json!({"graphics": [{"symbol": "Blank"}, {"symbol": "Mark"}]}));
    let parts = super::super::three_d_meshes_in(Some(&d), &n).unwrap();
    let Some(g) = parts.iter().find_map(|p| p.graphics.as_ref()) else { panic!("no graphics") };
    let mut symbols = SymbolArt::new(Some(&d));
    for picture in 0..3 {
        assert!(mesh_graphics_art(&mut symbols, NodeId(9), g).unwrap().is_some(), "picture {picture}");
        assert_eq!(symbols.work, MAX_WORK);
    }
}

#[test]
fn curves_are_cut_one_at_a_time_and_the_work_stops_at_the_limit() {
    let ellipse = shapes::ellipse(Rect::new(0.0, 0.0, 10.0, 6.0)).to_bezpath();
    // Cut curve by curve, a path gives the points it gives cut whole.
    for scale in [1.0, 100.0, 10_000.0] {
        let placed = Affine::scale(scale) * ellipse.clone();
        let mut whole = vec![];
        craft_geom::kurbo::flatten(placed.iter(), SURFACE_TOLERANCE, |el| {
            if let PathEl::MoveTo(p) | PathEl::LineTo(p) = el {
                whole.push(p);
            }
        });
        let mut points = 0;
        let cut: Vec<Point> = straight_pieces(&placed, &mut points).unwrap().into_iter().flatten().collect();
        assert_eq!(points, cut.len());
        assert_eq!(cut.len(), whole.len(), "{scale}");
        assert!(cut.iter().zip(&whole).all(|(a, b)| a.distance(*b) < 1e-9), "{scale}");
    }
    // Past the limit no further curve is cut: of 1,000 ellipses that each take more than 3,000
    // points, the count stops within one curve of the limit.
    let mut many = BezPath::new();
    (0..1000).for_each(|_| many.extend(Affine::scale(10_000.0) * ellipse.clone()));
    let mut points = 0;
    assert!(straight_pieces(&many, &mut points).is_none());
    assert!(points > MAX_ELEMENTS && points < MAX_ELEMENTS + 2000, "{points}");
    // A curve that reaches farther than any surface, or to no finite point, is not cut at all.
    for scale in [1e12, f64::INFINITY] {
        let mut points = 0;
        assert!(straight_pieces(&(Affine::scale(scale) * ellipse.clone()), &mut points).is_none());
        assert!(points <= 1, "{scale}: {points}");
    }
}

#[test]
fn a_line_that_reaches_farther_than_any_surface_is_not_cut() {
    let triangle = |far: f64| {
        let mut b = BezPath::new();
        b.move_to((0.0, 0.0));
        b.line_to((far, 0.0));
        b.line_to((0.0, 1.0));
        b.close_path();
        b
    };
    assert!(straight_pieces(&triangle(1e7), &mut 0).is_some());
    for far in [1e12, 1e300] {
        assert!(straight_pieces(&triangle(far), &mut 0).is_none(), "{far}");
        assert!(straight_pieces(&(Affine::translate((far, 0.0)) * triangle(1.0)), &mut 0).is_none(), "{far}");
    }
}

#[test]
fn only_an_opaque_part_reaches_over_the_faces_beside_its_own() {
    let piece = |paint: Paint, opacity: f32, blend: BlendMode| Unrolled {
        polygons: vec![],
        boxes: vec![],
        bounds: Rect::ZERO,
        rule: FillRule::NonZero,
        paint,
        opacity,
        blend,
        place: Affine::IDENTITY,
    };
    assert!(takes_lap(&piece(Paint::solid(red()), 1.0, BlendMode::Normal)));
    assert!(!takes_lap(&piece(Paint::solid(red()), 0.5, BlendMode::Normal)));
    assert!(!takes_lap(&piece(Paint::solid(red()), 1.0, BlendMode::Multiply)));
    // A pattern's tile may hold transparent art, which the overlap would show.
    assert!(!takes_lap(&piece(Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY }, 1.0, BlendMode::Normal)));
}

/// The paths in `art` filled in a shade of red: the parts of the "Mark" graphic.
fn red_parts(art: &Node) -> Vec<PathData> {
    let mut out = vec![];
    art.walk(&mut |n| {
        let Some(path) = n.path_data() else { return };
        let red = n.appearance.items.iter().any(|i| match i {
            AppearanceItem::Fill(f) => f.paint.color().is_some_and(|c| c.to_rgb()[0] > 0.3 && c.to_rgb()[1] < 0.1 && c.to_rgb()[2] < 0.1),
            AppearanceItem::Stroke(_) => false,
        });
        if red {
            out.push(path.clone());
        }
    });
    out
}

/// How many of `art`'s paths that [`red_parts`] counts lie under a material's highlight: before the
/// last child of a group whose last child screens its fills, or holds paths that do.
fn red_parts_under_highlight(art: &Node) -> usize {
    let screens =
        |n: &Node| n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Fill(f) if f.blend == vectorcraft_doc::color::BlendMode::Screen));
    let mut count = 0;
    art.walk(&mut |n| {
        if let NodeKind::Group { children, clip: false } = &n.kind
            && let [under @ .., over] = children.as_slice()
            && (screens(over) || over.children().is_some_and(|c| !c.is_empty() && c.iter().all(|c| screens(c))))
        {
            count += under.iter().map(|c| red_parts(c).len()).sum::<usize>();
        }
    });
    count
}

/// Inflate's material highlight lies over the graphic pieces on its puffed front.
#[test]
fn a_material_highlight_lies_over_the_graphics_on_its_face() {
    let d = document();
    let n = object(INFLATE, json!({"shade": true, "graphics": [{"symbol": "Mark", "scale": 400.0}], "material": {"roughness": 0.5}}));
    let art = solid_art_in(Some(&d), &n).unwrap();
    assert!(!red_parts(&art).is_empty());
    assert!(red_parts_under_highlight(&art) > 0, "every highlight is drawn under the graphic");
}

/// The screened paths covering an interior point of the front cap in a straight-on view.
fn front_cap_highlights(art: &Node) -> usize {
    let mut count = 0;
    art.walk(&mut |n| {
        if n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Fill(f) if f.blend == BlendMode::Screen))
            && n.path_data().is_some_and(|p| p.to_bezpath().contains(Point::new(47.0, 53.0)))
        {
            count += 1;
        }
    });
    count
}

/// The fills of the mapped graphic pieces, independent of their shaded colors.
fn cap_graphic_fills(art: &Node) -> Vec<FillLayer> {
    let mut fills = vec![];
    art.walk(&mut |n| {
        if let NodeKind::Group { children, clip: true } = &n.kind
            && let [_, inner] = children.as_slice()
            && let Some(paths) = inner.children()
        {
            fills.extend(paths.iter().filter(|p| p.path_data().is_some()).flat_map(|p| {
                p.appearance.items.iter().filter_map(|i| match i {
                    AppearanceItem::Fill(f) if f.blend != BlendMode::Screen => Some(f.clone()),
                    _ => None,
                })
            }));
        }
    });
    fills
}

/// The colors `art`'s fills show, in drawing order: a solid fill's, and each stop's of a gradient.
fn shown_fills(art: &Node) -> Vec<[f32; 3]> {
    let mut shown = vec![];
    art.walk(&mut |n| {
        for item in &n.appearance.items {
            match item.paint() {
                Paint::Solid { color, .. } => shown.push(color.to_rgb()),
                Paint::Gradient(g) => shown.extend(g.gradient.stops.iter().map(|s| s.color.to_rgb())),
                _ => {}
            }
        }
    });
    shown
}

/// Under a working RGB space other than sRGB, the faces, highlights and graphics of a solid show
/// the colors they show in sRGB for a source that shows the same color: the light scales what the
/// source shows, and is converted into the working space once.
#[test]
fn shaded_colors_show_the_same_under_a_wide_working_space() {
    use vectorcraft_color::cms;
    let settings = |rgb: &str| Arc::new(cms::Cms::new(&cms::ColorSettings { rgb: rgb.into(), ..Default::default() }).unwrap());
    let (srgb, wide) = (settings(cms::SRGB), settings(cms::PROPHOTO_RGB));
    let source = Color::rgb(0.5, 0.3, 0.4);
    let shown = cms::with_active(wide.clone(), || source.to_rgb());
    let graphics = json!([{"symbol": "Mark", "scale": 400.0}]);
    let turned = json!({"rotationX": -20.0, "rotationY": 35.0, "shade": true, "ambient": 30.0});
    for (what, id, extra) in [
        ("extrude with a material", EXTRUDE, json!({"graphics": graphics, "material": {"roughness": 0.5}})),
        ("inflate with a material", INFLATE, json!({"graphics": graphics, "material": {"roughness": 0.5}})),
        ("extrude with a bevel", EXTRUDE, json!({"bevel": "classic", "bevelHeight": 10.0})),
        ("classic extrude", super::super::CLASSIC_EXTRUDE, json!({"bevel": "classic", "bevelHeight": 10.0})),
        ("revolve", crate::revolve::REVOLVE, json!({"graphics": graphics})),
        ("revolve with flat cut sides", crate::revolve::REVOLVE, json!({"angle": 200.0, "cap": true})),
        ("revolve under a colored light", crate::revolve::REVOLVE, json!({"graphics": graphics, "lightColor": "#ffb060"})),
    ] {
        let mut params = turned.clone();
        params.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let fills = |color: Color| {
            let mut d = document();
            Arc::make_mut(&mut d.symbols[0].art).appearance.set_fill(Paint::solid(color));
            let mut n = object(id, params.clone());
            n.appearance.set_fill(Paint::solid(color));
            let art = if id == crate::revolve::REVOLVE { crate::revolve::revolve_art_in(Some(&d), &n) } else { solid_art_in(Some(&d), &n) };
            shown_fills(&art.unwrap())
        };
        let want = cms::with_active(srgb.clone(), || fills(Color::rgb(shown[0], shown[1], shown[2])));
        let got = cms::with_active(wide.clone(), || fills(source));
        assert!(want.iter().any(|c| c.iter().zip(shown).any(|(a, b)| (a - b).abs() > 0.05)), "{what}: the light changes the color");
        assert_eq!(got.len(), want.len(), "{what}");
        for (g, w) in got.iter().zip(&want) {
            assert!(g.iter().zip(w).all(|(a, b)| (a - b).abs() < 1.5 / 255.0), "{what}: {g:?}, not {w:?}");
        }
    }
}

/// Cap graphics take the material's reflected light in their paint, keep their opacity, and
/// leave the surface's highlight paths in place, including on overlapping fill and stroke caps.
#[test]
fn cap_graphics_take_material_light_without_extra_highlight_paths() {
    let mut d = document();
    if let AppearanceItem::Fill(fill) = &mut Arc::make_mut(&mut d.symbols[0].art).appearance.items[0] {
        fill.opacity = 0.5;
    }
    for id in [EXTRUDE, ROTATE] {
        for layers in ["fill", "two fills", "fill and stroke"] {
            // Ambient light leaves room for the highlight in every channel of the red paint.
            let params = json!({"shade": true, "lightIntensity": 0.0, "ambient": 50.0, "material": {"roughness": 0.5}});
            let mut bare = object(id, params.clone());
            if layers == "two fills" {
                let fill = bare.appearance.items[0].clone();
                bare.appearance.items.push(fill);
            } else if layers == "fill and stroke" {
                bare.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 100.0)));
            }
            for item in &mut bare.appearance.items {
                match item {
                    AppearanceItem::Fill(f) => f.opacity = 0.5,
                    AppearanceItem::Stroke(s) => s.opacity = 0.5,
                }
            }
            let bare_art = solid_art_in(Some(&d), &bare).unwrap();
            let mut mapped = bare.clone();
            let mut mapped_params = params;
            mapped_params["graphics"] = json!([{"symbol": "Mark", "face": "front"}]);
            mapped.appearance.effects = vec![crate::new_effect(id, &mapped_params).unwrap()];
            let art = solid_art_in(Some(&d), &mapped).unwrap();
            mapped_params["material"] = json!({"roughness": 1.0, "metallic": 0.0});
            let mut default = mapped.clone();
            default.appearance.effects = vec![crate::new_effect(id, &mapped_params).unwrap()];
            let default_art = solid_art_in(Some(&d), &default).unwrap();
            let fills = cap_graphic_fills(&art);
            let default_fills = cap_graphic_fills(&default_art);
            let brighter = !fills.is_empty()
                && fills.len() == default_fills.len()
                && fills.iter().zip(&default_fills).all(|(f, before)| {
                    let (Some(c), Some(b)) = (f.paint.color(), before.paint.color()) else { return false };
                    c.to_rgb().iter().zip(b.to_rgb()).all(|(a, b)| *a > b) && f.opacity == 0.5 && f.opacity == before.opacity
                });
            let highlights = front_cap_highlights(&art);
            let bare_highlights = front_cap_highlights(&bare_art);
            // The graphic keeps its opacity and takes the highlight in its paint colors.
            assert!(
                brighter && highlights == bare_highlights && bare_highlights > 0,
                "{id}, {layers}: highlights {highlights} vs {bare_highlights}, fills {fills:?} vs {default_fills:?}"
            );
        }
    }
}

/// Missing and empty symbols leave the cap's highlight in place. A pattern surface gives
/// neither its cap nor its graphic a material highlight.
#[test]
fn missing_graphics_preserve_cap_highlights_and_patterns_take_none() {
    let mut d = document();
    d.symbols.push(Symbol { dynamic: false, name: "Empty".into(), art: Arc::new(Node::group(NodeId(0), vec![])) });
    for id in [EXTRUDE, ROTATE] {
        for symbol in ["Mark", "Missing", "Empty"] {
            let n = object(
                id,
                json!({
                    "shade": true, "lightIntensity": 0.0, "ambient": 50.0,
                    "material": {"roughness": 0.5}, "graphics": [{"symbol": symbol, "face": "front"}]
                }),
            );
            let art = solid_art_in(Some(&d), &n).unwrap();
            if symbol != "Mark" {
                assert_eq!(front_cap_highlights(&art), 1, "{id}, {symbol}: the cap keeps its highlight");
                assert!(red_parts(&art).is_empty());
            }
            let mut patterned = n.clone();
            patterned.appearance = Appearance::basic(Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY }, Paint::None, 0.0).into();
            patterned.appearance.effects = n.appearance.effects.clone();
            let patterned_art = solid_art_in(Some(&d), &patterned).unwrap();
            assert_eq!(front_cap_highlights(&patterned_art), 0, "{id}, {symbol}: a pattern");
            let mut default = patterned.clone();
            default.appearance.effects[0].params["material"] = json!({"roughness": 1.0, "metallic": 0.0});
            let default_art = solid_art_in(Some(&d), &default).unwrap();
            let fills = cap_graphic_fills(&patterned_art);
            let default_fills = cap_graphic_fills(&default_art);
            assert_eq!(fills, default_fills, "{id}, {symbol}: pattern graphics keep their colors");
            if symbol == "Mark" {
                assert!(!fills.is_empty());
            }
        }
    }
}

fn reach(parts: &[PathData]) -> Rect {
    parts.iter().filter_map(PathData::bounds).reduce(|a, b| a.union(b)).unwrap()
}

#[test]
fn an_inflate_graphic_lies_on_its_puffed_front_where_the_art_is() {
    let d = document();
    let n = object(INFLATE, json!({"graphics": [{"symbol": "Mark", "x": 20.0, "y": -10.0, "scale": 200.0}]}));
    let art = solid_art_in(Some(&d), &n).unwrap();
    // Straight on, the puff rises toward the viewer and the graphic is carried straight out onto it:
    // a 20 × 20 square centered 20 right of and 10 above (50, 50).
    let parts = red_parts(&art);
    assert!(!parts.is_empty());
    assert!(close(reach(&parts), Rect::new(60.0, 30.0, 80.0, 50.0)), "{:?}", reach(&parts));
    // Turned, the graphic moves and foreshortens with the puff under it.
    let n = object(INFLATE, json!({"rotationY": 40.0, "graphics": [{"symbol": "Mark", "scale": 200.0}]}));
    let turned = reach(&red_parts(&solid_art_in(Some(&d), &n).unwrap()));
    assert!(turned.width() < 20.0 - 0.5 && (turned.height() - 20.0).abs() < 2.0, "{turned:?}");
    // Without the document nothing is drawn.
    assert!(red_parts(&solid_art_in(None, &n).unwrap()).is_empty());
}

#[test]
fn an_inflate_back_takes_its_graphic_with_both_sides_and_twist_carries_it() {
    let d = document();
    let back = |extra: Value| {
        let mut p = json!({"rotationY": 180.0, "graphics": [{"symbol": "Mark", "face": "back", "x": 20.0, "scale": 200.0}]});
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        red_parts(&solid_art_in(Some(&d), &object(INFLATE, p)).unwrap())
    };
    // Without Both sides the back is flat and open, with no puffed face to carry the graphic.
    assert!(back(json!({})).is_empty());
    // Seen from behind, the back reads left to right: 20 to the right as seen from behind is 20 to
    // the left of the art's center, which turned half a turn lies 20 right on the page.
    let plain = back(json!({"bothSides": true}));
    assert!(!plain.is_empty());
    let r = reach(&plain);
    assert!((r.center().x - 70.0).abs() < 0.5 && (r.center().y - 50.0).abs() < 0.5 && (r.width() - 20.0).abs() < 0.5, "{r:?}");
    // Twist turns the back, and the graphic turns with it.
    let twisted = reach(&back(json!({"bothSides": true, "twist": 45.0})));
    assert!(twisted.width() > r.width() + 3.0, "{twisted:?} {r:?}");
}

#[test]
fn an_inflate_frame_puts_the_handle_on_the_puff_and_reads_it_back() {
    let d = document();
    let n = object(INFLATE, json!({"bothSides": true}));
    let frame = graphic_frame(Some(&d), &n, None).unwrap();
    let g = MappedGraphic::from_value(&json!({"symbol": "Mark", "x": 20.0, "y": -10.0})).unwrap();
    let (page, shown) = frame.handle(&g).unwrap();
    assert!(shown && (page.x - 70.0).abs() < 1e-6 && (page.y - 40.0).abs() < 1e-6, "{page:?}");
    let (x, y) = frame.offset_at(PlanarFace::Front, page).unwrap();
    assert!((x - 20.0).abs() < 1e-6 && (y + 10.0).abs() < 1e-6, "{x} {y}");
    // From the front the back is out of sight: it has no handle and no offset.
    let g = MappedGraphic::from_value(&json!({"symbol": "Mark", "face": "back"})).unwrap();
    assert!(frame.handle(&g).is_none());
    assert!(frame.offset_at(PlanarFace::Back, Point::new(50.0, 50.0)).is_none());
    // Turned half a turn, the back's handle reads back its offset, as seen from behind.
    let n = object(INFLATE, json!({"bothSides": true, "rotationY": 180.0}));
    let frame = graphic_frame(Some(&d), &n, None).unwrap();
    let g = MappedGraphic::from_value(&json!({"symbol": "Mark", "face": "back", "x": 15.0, "y": 5.0})).unwrap();
    let (page, _) = frame.handle(&g).unwrap();
    let (x, y) = frame.offset_at(PlanarFace::Back, page).unwrap();
    assert!((x - 15.0).abs() < 1e-6 && (y - 5.0).abs() < 1e-6, "{x} {y}");
}

/// Where two pieces of an Inflate face overlap on the page, a point maps through the piece nearer
/// at that point, though the other is nearer at its center.
#[test]
fn overlapping_inflate_pieces_map_a_point_through_the_one_nearer_there() {
    let page = [Point::new(0.0, 0.0), Point::new(20.0, 0.0), Point::new(10.0, 20.0)];
    let piece = |shift: f64, depth: f64, normal: [f64; 3], offset: f64| MembranePiece {
        face: PlanarFace::Front,
        uv: page.map(|p| p + Vec2::new(shift, 0.0)),
        page,
        depth,
        plane: Some(DepthPlane { normal, offset, center: Point::ORIGIN, eye: None }),
        index: 0,
    };
    // The tilted piece is nearer at its center (depth 10) but at depth 0 where x is 10; the flat
    // one lies at depth 5 everywhere.
    let tilted = piece(0.0, 10.0, [1.0, 0.0, 1.0], 10.0);
    let flat = piece(100.0, 5.0, [0.0, 0.0, 1.0], 5.0);
    let frame = GraphicFrame::inflated(Rect::new(0.0, 0.0, 20.0, 20.0), MembraneFrame { pieces: vec![tilted, flat], covers: vec![] });
    let (x, y) = frame.offset_at(PlanarFace::Front, Point::new(10.0, 5.0)).unwrap();
    assert!((x - 110.0).abs() < 1e-6 && (y - 5.0).abs() < 1e-6, "{x} {y}");
    // Near the tilted piece's left corner it is the nearer one.
    let (x, _) = frame.offset_at(PlanarFace::Front, Point::new(2.0, 0.5)).unwrap();
    assert!((x - 2.0).abs() < 1e-6, "{x}");
    // A graphic's center has a handle only where its own piece is the nearer one, and the handle
    // maps back to the same offset.
    let mark = |x: f64, y: f64| MappedGraphic::from_value(&json!({"symbol": "Mark", "face": "front", "x": x, "y": y})).unwrap();
    assert!(frame.handle(&mark(10.0, 5.0)).is_none());
    for (x, y) in [(2.0, 0.5), (110.0, 5.0)] {
        let (at, _) = frame.handle(&mark(x, y)).unwrap();
        let (bx, by) = frame.offset_at(PlanarFace::Front, at).unwrap();
        assert!((bx - x).abs() < 1e-6 && (by - y).abs() < 1e-6, "{x} {y}: {bx} {by}");
    }
    // Of two overlapping pieces drawn last, the later one is drawn over the other, though the
    // earlier one's plane is nearer.
    let last = |shift: f64, offset: f64, index: usize| MembranePiece { index, ..piece(shift, f64::MAX, [0.0, 0.0, 1.0], offset) };
    let pieces = vec![last(0.0, 10.0, 0), last(100.0, 0.0, 1)];
    let frame = GraphicFrame::inflated(Rect::new(0.0, 0.0, 20.0, 20.0), MembraneFrame { pieces, covers: vec![] });
    let (x, _) = frame.offset_at(PlanarFace::Front, Point::new(10.0, 5.0)).unwrap();
    assert!((x - 110.0).abs() < 1e-6, "{x}");
    assert!(frame.handle(&mark(10.0, 5.0)).is_none());
    assert!(frame.handle(&mark(110.0, 5.0)).is_some());
}

/// A graphic on Inflate's back has no handle where a nearer piece of the front covers its center
/// on the page, and the back has no offset there; where the back is nearer, it has both.
#[test]
fn an_inflate_back_graphic_covered_by_a_nearer_front_piece_has_no_handle() {
    let page = [Point::new(0.0, 0.0), Point::new(20.0, 0.0), Point::new(10.0, 20.0)];
    let piece = |face: PlanarFace, depth: f64| MembranePiece { face, uv: page, page, depth, plane: None, index: 0 };
    let frame = |front: f64, back: f64| {
        let pieces = vec![piece(PlanarFace::Front, front), piece(PlanarFace::Back, back)];
        GraphicFrame::inflated(Rect::new(0.0, 0.0, 20.0, 20.0), MembraneFrame { pieces, covers: vec![] })
    };
    let g = MappedGraphic::from_value(&json!({"symbol": "Mark", "face": "back", "x": -10.0, "y": 5.0})).unwrap();
    let covered = frame(10.0, 5.0);
    assert!(covered.handle(&g).is_none());
    assert!(covered.offset_at(PlanarFace::Back, Point::new(10.0, 5.0)).is_none());
    assert!(covered.offset_at(PlanarFace::Front, Point::new(10.0, 5.0)).is_some());
    let seen = frame(5.0, 10.0);
    let (at, _) = seen.handle(&g).unwrap();
    assert!((at.x - 10.0).abs() < 1e-6 && (at.y - 5.0).abs() < 1e-6, "{at:?}");
    assert!(seen.offset_at(PlanarFace::Back, Point::new(10.0, 5.0)).is_some());
}

/// A nearer side facet that covers a graphic's center on Inflate's front hides its handle; one
/// behind the front, or beside the center, leaves it. A facet drawn last (a back cap) hides it
/// whatever its plane's depth, unless the front piece is drawn last too, after it.
#[test]
fn an_inflate_graphic_covered_by_a_nearer_side_has_no_handle() {
    let page = [Point::new(0.0, 0.0), Point::new(20.0, 0.0), Point::new(10.0, 20.0)];
    let front = |depth: f64, index: usize| MembranePiece { face: PlanarFace::Front, uv: page, page, depth, plane: None, index };
    let side = |x0: f64, depth: f64, index: usize| Cover {
        contours: vec![vec![Point::new(x0, 0.0), Point::new(x0 + 4.0, 0.0), Point::new(x0 + 4.0, 20.0), Point::new(x0, 20.0)]],
        depth,
        // A plane behind the front, as a back cap's is.
        plane: Some(DepthPlane { normal: [0.0, 0.0, 1.0], offset: 1.0, center: Point::ORIGIN, eye: None }),
        index,
    };
    let frame = |piece: MembranePiece, cover: Cover| {
        GraphicFrame::inflated(Rect::new(0.0, 0.0, 20.0, 20.0), MembraneFrame { pieces: vec![piece], covers: vec![cover] })
    };
    let g = MappedGraphic::from_value(&json!({"symbol": "Mark", "face": "front", "x": 10.0, "y": 5.0})).unwrap();
    let mut nearer = side(8.0, 10.0, 1);
    nearer.plane = None;
    assert!(frame(front(5.0, 0), nearer.clone()).handle(&g).is_none());
    assert!(frame(front(5.0, 0), nearer).offset_at(PlanarFace::Front, Point::new(10.0, 5.0)).is_none());
    assert!(frame(front(5.0, 0), side(8.0, 10.0, 1)).handle(&g).is_some());
    assert!(frame(front(5.0, 0), side(14.0, 10.0, 1)).handle(&g).is_some());
    assert!(frame(front(5.0, 0), side(8.0, f64::MAX, 1)).handle(&g).is_none());
    assert!(frame(front(f64::MAX, 0), side(8.0, f64::MAX, 1)).handle(&g).is_none());
    assert!(frame(front(f64::MAX, 2), side(8.0, f64::MAX, 1)).handle(&g).is_some());
}
