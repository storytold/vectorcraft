use super::*;
use craft_geom::{BezPath, Point, Rect, shapes};
use vectorcraft_color::{BlendMode, Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::{CharStyle, Effect, FillLayer, NodeId, SliceKind, SliceOptions, TextObject};

mod clipped;
mod members_3d;

/// Type tests need glyph outlines, which only the optional craft-fonts build input provides.
fn skip_without_craft_fonts() -> bool {
    let skip = vectorcraft_text::CRAFT_FONTS.is_empty();
    if skip {
        eprintln!("skipped: built without craft-fonts (set CRAFT_FONTS_DIR to a craft-fonts checkout to run it)");
    }
    skip
}

fn sq(id: u64, x: f64, color: Color) -> Arc<Node> {
    Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::basic(Paint::solid(color), Paint::None, 0.0)))
}

/// A compound shape and a Pathfinder effect count the booleans on their members as steps of 3D
/// geometry before they are made. When they are more than a check of a 3D effect has left, the shape
/// has no area and the members stay as they are.
#[test]
fn pathfinder_operations_count_their_booleans() {
    let steps = |build: &dyn Fn()| {
        let before = vectorcraft_three_d::geometry_work();
        build();
        vectorcraft_three_d::geometry_work() - before
    };
    // Two squares side by side that overlap: ten pairs of sides or more, of 64 steps each.
    let least = 10 * 64;
    let mut shape = group_with("pathfinder.add");
    let united = |g: &Node| pathfinder_children(None, g, None).unwrap().len();
    assert!(steps(&|| assert_eq!(united(&shape), 1)) >= least);
    assert_eq!(vectorcraft_three_d::within_geometry_work(least - 1, || united(&shape)), 2);
    shape.appearance.effects.clear();
    shape.extras_mut().compound_shape = true;
    assert!(steps(&|| assert!(compound_shape_area(None, &shape, None).is_some())) >= least);
    assert!(vectorcraft_three_d::within_geometry_work(least - 1, || compound_shape_area(None, &shape, None)).is_none());
}

/// The live Pathfinder effects that join shapes, and a compound shape, close a gap between their members that
/// is too thin to see. A member that a compound shape subtracts is not put on the edge beside it.
#[test]
fn live_operations_that_join_members_close_a_thin_gap() {
    let red = Color::rgb(1.0, 0.0, 0.0);
    let members = || vec![sq(1, 0.0, red), sq(2, 10.004, red)];
    let contours = |shapes: &[Arc<Node>]| shapes.iter().filter_map(|n| geometry(n)).map(|(p, _)| p.subpaths.len()).sum::<usize>();
    for effect in ["pathfinder.add", "pathfinder.exclude", "pathfinder.merge"] {
        let mut group = Node::group(NodeId(10), members());
        group.appearance.effects.push(Effect { id: effect.into(), params: serde_json::json!({}), visible: true });
        assert_eq!(contours(&pathfinder_children(None, &group, None).unwrap()), 1, "{effect}");
    }
    let mut shape = Node::group(NodeId(10), members());
    shape.extras_mut().compound_shape = true;
    assert_eq!(compound_shape_area(None, &shape, None).unwrap().subpaths.len(), 1);

    let mut parts: Vec<(PathData, FillRule)> = members().iter().filter_map(|n| geometry(n)).collect();
    let drawn = parts.clone();
    close_member_gaps(&[(po::BoolOp::Union, 1), (po::BoolOp::Difference, 1)], &mut parts).unwrap();
    assert_eq!(parts, drawn);
}

#[test]
fn stopping_the_gap_search_keeps_the_gap_and_reports_an_incomplete_effect() {
    let red = Color::rgb(1.0, 0.0, 0.0);
    let leaves = [sq(1, 0.0, red).as_ref().clone(), sq(2, 10.004, red).as_ref().clone()];
    let unite = || united_leaves(&leaves, po::DEFAULT_PRECISION, po::DEFAULT_PRECISION).unwrap().0;
    assert_eq!(unite().subpaths.len(), 1);
    // End the work limit before reading the effect state so the limit itself cannot set it.
    let (fallback, incomplete) = crate::noting_incomplete_effects(|| vectorcraft_three_d::within_geometry_work(0, unite));
    assert_eq!(fallback.subpaths.len(), 2);
    assert!(incomplete);
}

/// A member that is added in front of one that cuts closes the gap to the edge of the cut, and is not put on an
/// edge that the cut removed.
#[test]
fn members_close_gaps_to_what_a_cut_leaves() {
    use po::BoolOp::{Difference, Union};
    let bar = |x0: f64, x1: f64| (shapes::rectangle(Rect::new(x0, 0.0, x1, 10.0)), FillRule::NonZero);
    let members = [(Union, 1), (Difference, 1), (Union, 1)];
    let mut parts = [bar(0.0, 20.0), bar(10.0, 30.0), bar(10.004, 15.0)];
    close_member_gaps(&members, &mut parts).unwrap();
    assert_eq!(member_area(&members, &parts).unwrap().subpaths.len(), 1);

    let mut parts = [bar(0.0, 20.0), bar(10.0, 30.0), bar(20.004, 25.0)];
    let drawn = parts.clone();
    close_member_gaps(&members, &mut parts).unwrap();
    assert_eq!(parts, drawn);
}

/// Past the segments that the areas after the cuts can use, a compound shape is incomplete only when a member
/// beside an edge leaves a thin gap. Without one it is made in full, as when no gaps are looked for.
#[test]
fn a_compound_shape_past_the_area_limit_is_incomplete_only_with_a_gap() {
    use vectorcraft_doc::ShapeMode::{Add, Subtract};
    const CUTS: u32 = 5;
    let teeth = PATHFINDER_MAX_SEGMENTS / 3;
    let mut outline = vec![Point::new(1000.0, 0.0), Point::new(0.0, 0.0)];
    outline.extend((0..teeth).map(|i| Point::new(1000.0 * i as f64 / teeth as f64, 100.0 + (i % 2) as f64)));
    let back = PathData::single(craft_geom::SubPath::polyline(&outline, true));
    // Each cut makes a hole with a square in it. The last square starts at `from` in its hole, which starts at 410.
    let made = |from: f64| {
        let mut shape = Node::group(NodeId(1), vec![]);
        shape.extras_mut().compound_shape = true;
        let mut add = |path, mode| {
            let children = shape.children_mut().unwrap();
            let mut member = Node::path(NodeId(2 + children.len() as u64), path, Appearance::default());
            member.extras_mut().shape_mode = mode;
            children.push(Arc::new(member));
        };
        add(back.clone(), Add);
        for cut in 0..CUTS {
            let x = 10.0 + 100.0 * f64::from(cut);
            let start = if cut + 1 == CUTS { from } else { x + 2.0 };
            add(shapes::rectangle(Rect::new(x, 10.0, x + 10.0, 20.0)), Subtract);
            add(shapes::rectangle(Rect::new(start, 12.0, x + 8.0, 18.0)), Add);
        }
        crate::noting_incomplete_effects(|| compound_shape_area(None, &shape, None).unwrap().subpaths.len())
    };
    assert_eq!(made(412.0), (11, false), "no edges beside each other");
    assert_eq!(made(410.0), (10, false), "edges that meet");
    assert_eq!(made(410.004), (11, true), "a thin gap");
}

fn group_with(effect: &str) -> Node {
    let mut g = Node::group(NodeId(10), vec![sq(1, 0.0, Color::rgb(1.0, 0.0, 0.0)), sq(2, 5.0, Color::rgb(0.0, 0.0, 1.0))]);
    g.appearance.effects.push(Effect { id: effect.into(), params: serde_json::json!({}), visible: true });
    g
}

/// Clicks count the effects that replace a group's members by the document crate's list, which holds
/// every effect that does so here.
#[test]
fn the_listed_pathfinder_operations_are_those_that_replace_members() {
    use vectorcraft_doc::open_fills::PATHFINDER_OPERATIONS;
    let mut replacing: Vec<&str> = PATHFINDER_EFFECTS.iter().map(|(id, ..)| *id).filter(|id| cuts_members(&group_with(id))).collect();
    let mut listed = PATHFINDER_OPERATIONS.to_vec();
    replacing.sort_unstable();
    listed.sort_unstable();
    assert_eq!(replacing, listed);
    assert!(!cuts_members(&group_with(crate::TRAP)) && !PATHFINDER_OPERATIONS.contains(&crate::TRAP), "Trap keeps the members");
}

/// A Pathfinder operation, a 3D effect and a Vector Halftone draw other art in place of a group's members.
/// Once the appearance is expanded, so does a raster effect that makes an image of them, on the group or on
/// a fill that it paints. A shadow goes below the members, and a hidden effect does nothing. Neither does a 3D
/// effect of a group with an object that it can't take, such as an instance of a missing symbol.
#[test]
fn effects_that_remake_a_groups_members() {
    const BLUR: &str = "blur.gaussian";
    const SHADOW: &str = "stylize.dropShadow";
    for (effects, remakes, expanded) in [
        (&["pathfinder.add"][..], true, true),
        (&["threeD.extrude"], true, true),
        (&[crate::addons::halftone::HALFTONE], true, true),
        (&[BLUR], false, true),
        (&[SHADOW, BLUR], false, true),
        (&[SHADOW], false, false),
        (&[crate::TRAP], false, false),
        (&["distort.zigZag"], false, false),
    ] {
        let mut g = Node::group(NodeId(10), vec![sq(1, 0.0, Color::BLACK), sq(2, 5.0, Color::BLACK)]);
        g.appearance.effects = effects.iter().map(|id| Effect { id: (*id).into(), params: serde_json::json!({}), visible: true }).collect();
        assert_eq!((remakes_members(None, &g), remakes_members_expanded(None, &g)), (remakes, expanded), "{effects:?}");
        g.appearance.effects.iter_mut().for_each(|e| e.visible = false);
        assert!(!remakes_members_expanded(None, &g), "{effects:?}, hidden");
    }
    for (paint, expanded) in [(Paint::solid(Color::BLACK), true), (Paint::None, false)] {
        let mut g = Node::group(NodeId(10), vec![sq(1, 0.0, Color::BLACK)]);
        g.appearance = Appearance::basic(paint, Paint::None, 0.0).into();
        g.appearance.items[0].effects_mut().push(Effect { id: BLUR.into(), params: serde_json::json!({}), visible: true });
        assert_eq!((remakes_members(None, &g), remakes_members_expanded(None, &g)), (false, expanded), "a blur on a fill");
    }
    let missing = NodeKind::SymbolInstance { symbol: "Missing".into(), xf: craft_geom::Affine::IDENTITY };
    let mut flat = Node::group(NodeId(10), vec![sq(1, 0.0, Color::BLACK), Arc::new(Node::new(NodeId(2), missing))]);
    flat.appearance.effects.push(Effect { id: "threeD.extrude".into(), params: serde_json::json!({}), visible: true });
    assert!(!remakes_members(Some(&Document::new(100.0, 100.0)), &flat));
}

/// The area of path or compound path `n`.
fn area(n: &Node) -> f64 {
    po::area(&geometry(n).unwrap().0, FillRule::NonZero).abs()
}

fn overlap_cmyk(g: &Node) -> [f32; 4] {
    let faces = pathfinder_children(None, g, None).unwrap();
    assert_eq!(faces.len(), 3);
    let overlap = faces
        .iter()
        .find(|n| {
            let b = n.geometric_bounds().unwrap();
            b.x0 >= 4.9 && b.x1 <= 10.1 && b.y0 <= 0.1 && b.y1 >= 9.9
        })
        .expect("overlap face");
    assert!(overlap.appearance.stroke_paint().is_none());
    overlap.appearance.fill_paint().color().unwrap().to_cmyk()
}

fn two_overlapping_cmyk_squares() -> Node {
    let a = Appearance::basic(Paint::solid(Color::cmyk(0.2, 0.66, 0.4, 0.0)), Paint::solid(Color::BLACK), 2.0);
    let b = Appearance::basic(Paint::solid(Color::cmyk(0.4, 0.2, 0.3, 0.1)), Paint::solid(Color::BLACK), 2.0);
    Node::group(
        NodeId(10),
        vec![
            Arc::new(Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), a)),
            Arc::new(Node::path(NodeId(2), shapes::rectangle(Rect::new(5.0, 0.0, 15.0, 10.0)), b)),
        ],
    )
}

/// The copies of the members that a group's own fills paint count toward the work limit before they
/// are made: ten fills on ten squares make ten groups of ten.
#[test]
fn a_groups_own_fills_count_toward_the_work_limit() {
    let mut g = Node::group(NodeId(20), (1..=10).map(|i| sq(i, 12.0 * i as f64, Color::BLACK)).collect());
    g.appearance.items = (0..10).map(|_| AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)))).collect();
    let bake = |mut left: usize| vectorcraft_doc::live::with_placement_work(&mut left, || (crate::bake_container_appearance(None, &g, false), 0));
    assert!(bake(109).is_none(), "one object too few");
    let (art, _) = bake(110).expect("the fills fit");
    assert_eq!(art.map(|a| a.count()), Some(1 + 10 + 110));
}

#[test]
fn a_clipping_layer_stops_clipping_when_pathfinder_replaces_its_members() {
    let after = serde_json::json!({"afterPaint": true});
    for (id, params, clips) in [
        (crate::trap::TRAP, serde_json::json!({}), true),
        ("pathfinder.add", serde_json::json!({}), false),
        ("pathfinder.subtract", serde_json::json!({}), false),
        ("pathfinder.subtract", serde_json::json!({"afterPaint": 0}), false),
        ("pathfinder.subtract", serde_json::json!({"afterPaint": "yes"}), false),
        // After the paint, it leaves the members as they are. A stored number other than 0 counts as `true`.
        ("pathfinder.subtract", after, true),
        ("pathfinder.subtract", serde_json::json!({"afterPaint": 1}), true),
        ("pathfinder.subtract", serde_json::json!({"afterPaint": -2.5}), true),
    ] {
        let mut layer = Node::layer(NodeId(10), "Clipping Layer", vectorcraft_doc::LayerColor::Preset(1));
        layer.set_clips(true);
        layer.children_mut().unwrap().extend([sq(1, 0.0, Color::BLACK), sq(2, 20.0, Color::BLACK)]);
        layer.appearance.effects = vec![effect(id, params.clone()), offset_10()];
        let art = crate::drawn_container(None, &layer).unwrap();
        assert_eq!(art.clips(), clips, "{id} {params}");
    }
}

/// A clipping layer that Trap leaves clipping is drawn from its evaluated art, which clips, also when
/// Trap is its only effect. The paint its clipping path adds past the clip counts for it too.
#[test]
fn a_clipping_layer_with_only_a_trap_effect_clips_its_evaluated_art() {
    let shadow = effect("stylize.dropShadow", serde_json::json!({"x": 5, "y": 5, "blur": 0}));
    let mut mask =
        Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0));
    for item in &mut mask.appearance.items {
        if let AppearanceItem::Stroke(s) = item {
            s.effects.push(shadow.clone());
        }
    }
    for (id, clips) in [(crate::trap::TRAP, true), ("pathfinder.add", false)] {
        let mut layer = Node::layer(NodeId(10), "Clipping Layer", vectorcraft_doc::LayerColor::Preset(1));
        layer.set_clips(true);
        layer.children_mut().unwrap().extend([Arc::new(mask.clone()), sq(2, 5.0, Color::BLACK)]);
        layer.appearance.effects = vec![effect(id, serde_json::json!({}))];
        assert_eq!(clips_result(&layer), clips, "{id}");
        assert_eq!(has_container_appearance(&layer), clips, "{id}");
        assert_eq!(crate::clip_paint_effects(&layer).len(), usize::from(clips), "{id}: the clipping path's stroke with its shadow");
        if clips {
            assert!(crate::drawn_container(None, &layer).unwrap().clips(), "{id}: the evaluated layer clips");
        }
        layer.set_clips(false);
        assert!(!clips_result(&layer), "{id}: a layer that does not clip");
        assert!(!has_container_appearance(&layer), "{id}: a layer that does not clip");
    }
}

#[test]
fn subtract_and_minus_back_after_the_paint_leave_traps_trailing() {
    let trap = effect(crate::trap::TRAP, serde_json::json!({}));
    let add = effect("pathfinder.add", serde_json::json!({}));
    for id in ["pathfinder.subtract", "pathfinder.minusBack"] {
        let after = effect(id, serde_json::json!({"afterPaint": true}));
        let mut effects = [trap.clone(), add.clone(), trap.clone(), after.clone()];
        assert_eq!(without_trailing_traps(&effects), Some(vec![trap.clone(), add.clone(), after]), "{id}");
        effects[3].params = serde_json::json!({"afterPaint": false});
        assert_eq!(without_trailing_traps(&effects), None, "{id} before the paint");
    }
}

/// Effect › Pathfinder › Trap keeps the members and adds an overprinting strip of the lighter
/// colour inside the darker one along the edge where they meet.
#[test]
fn trap_effect_adds_an_overprinting_strip_above_the_members() {
    let yellow = Color::cmyk(0.0, 0.0, 1.0, 0.0);
    let blue = Color::cmyk(1.0, 0.6, 0.0, 0.0);
    let mut g = Node::group(NodeId(10), vec![sq(1, 0.0, yellow), sq(2, 10.0, blue)]);
    let params = serde_json::json!({"thickness": 1.0, "tintReduction": 100});
    g.appearance.effects.push(Effect { id: crate::trap::TRAP.into(), params, visible: true });
    let out = pathfinder_children(None, &g, None).unwrap();
    assert_eq!(out.len(), 3, "both squares and one trap");
    assert_eq!((out[0].id, out[1].id), (NodeId(1), NodeId(2)));
    let b = out[2].geometric_bounds().unwrap();
    assert!((b.x0 - 10.0).abs() < 0.02 && (b.x1 - 11.0).abs() < 0.02 && b.y0.abs() < 0.02 && (b.y1 - 10.0).abs() < 0.02, "{b:?}");
    let fill = out[2].appearance.fill().unwrap();
    assert!(fill.overprint);
    assert_eq!(fill.paint.color(), Some(yellow));
}

/// A trap of the effect has the opacity of the member it spreads from, times those of its fill and of the groups
/// inside the one with the effect.
#[test]
fn a_live_trap_has_the_opacity_of_the_member_it_spreads() {
    let mut faint = sq(1, 0.0, Color::cmyk(0.0, 0.0, 1.0, 0.0));
    let yellow = Arc::make_mut(&mut faint);
    yellow.opacity = 0.5;
    let AppearanceItem::Fill(fill) = &mut yellow.appearance.items[0] else { panic!("a fill") };
    fill.opacity = 0.5;
    let mut inner = Node::group(NodeId(11), vec![faint.clone()]);
    inner.opacity = 0.5;
    for (member, want) in [(faint, 0.25), (Arc::new(inner), 0.125)] {
        let members = vec![member, sq(2, 10.0, Color::cmyk(1.0, 0.6, 0.0, 0.0))];
        let g = with_effect(Node::group(NodeId(10), members), effect(crate::trap::TRAP, serde_json::json!({"thickness": 1.0})));
        let out = pathfinder_children(None, &g, None).unwrap();
        let trap = out.last().unwrap().appearance.fill().unwrap();
        assert_eq!((trap.overprint, trap.opacity), (true, want));
    }
}

/// The Trap effect knows a spot ink from a global process color by the document's swatch, and an
/// overprinting member by its fill: no strip takes ink away on the plates.
#[test]
fn trap_effect_adds_no_ink_that_is_there_already() {
    let yellow = Color::cmyk(0.0, 0.0, 1.0, 0.0);
    let (red, cyan) = (Color::cmyk(0.0, 1.0, 1.0, 0.0), Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let linked = |mut n: Arc<Node>| {
        Arc::make_mut(&mut n).appearance.set_fill(Paint::Solid { color: yellow, swatch: Some("Sun".into()), tint: 1.0 });
        n
    };
    let overprinting = |mut n: Arc<Node>| {
        *Arc::make_mut(&mut n).appearance.items[0].overprint_mut() = true;
        n
    };
    let wide = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 10.0)), Appearance::basic(Paint::solid(yellow), Paint::None, 0.0));
    for (what, spot, members, strips) in [
        ("a global color", false, vec![linked(sq(1, 0.0, yellow)), sq(2, 10.0, red)], 0),
        ("a spot color", true, vec![linked(sq(1, 0.0, yellow)), sq(2, 10.0, red)], 1),
        ("on cyan", false, vec![Arc::new(wide.clone()), sq(2, 10.0, cyan)], 1),
        ("on overprinting cyan", false, vec![Arc::new(wide), overprinting(sq(2, 10.0, cyan))], 0),
    ] {
        let mut d = Document::new(100.0, 100.0);
        d.swatches.push(vectorcraft_color::Swatch { name: "Sun".into(), paint: Paint::solid(yellow), global: true, spot });
        let mut g = Node::group(NodeId(10), members);
        g.appearance.effects.push(Effect { id: crate::trap::TRAP.into(), params: serde_json::json!({"thickness": 1.0}), visible: true });
        assert_eq!(pathfinder_children(Some(&d), &g, None).unwrap().len(), 2 + strips, "{what}");
    }
}

/// A member filled with a gradient traps too: the strip is painted with the gradient as it is
/// placed on the member.
#[test]
fn trap_effect_spreads_a_gradient_from_its_member() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::cmyk(0.0, 0.0, 0.4, 0.0)), GradientStop::new(1.0, Color::cmyk(0.0, 0.0, 1.0, 0.0))];
    let paint = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    let mut light = (*sq(1, 0.0, Color::WHITE)).clone();
    light.appearance.set_fill(Paint::Gradient(Box::new(paint.clone())));
    let mut g = Node::group(NodeId(10), vec![Arc::new(light), sq(2, 10.0, Color::cmyk(1.0, 0.6, 0.0, 0.0))]);
    let params = serde_json::json!({"thickness": 1.0, "tintReduction": 100});
    g.appearance.effects.push(Effect { id: crate::trap::TRAP.into(), params, visible: true });
    let out = pathfinder_children(None, &g, None).unwrap();
    assert_eq!(out.len(), 3, "both squares and one trap");
    let fill = out[2].appearance.fill().unwrap();
    assert!(fill.overprint);
    let want = GradientPaint { geom: Some(paint.resolve(Rect::new(0.0, 0.0, 10.0, 10.0))), ..paint };
    assert_eq!(fill.paint, Paint::Gradient(Box::new(want)));
}

/// Beside a member that the art below shows through, for the opacity of its fill, of itself or of a group
/// around it, or for an opacity mask or a blend mode, the strip has only the ink it adds: that member prints less than its
/// color has.
#[test]
fn trap_effect_takes_no_ink_from_a_member_that_is_not_opaque() {
    let (green, orange) = (Color::cmyk(0.5, 0.0, 1.0, 0.0), Color::cmyk(0.0, 1.0, 0.5, 0.2));
    type Change = fn(&mut Node);
    let around: Change = |n| *n = Node::group(NodeId(3), vec![Arc::new(n.clone())]);
    let half: Change = |n| n.opacity = 0.5;
    let masked: Change = |n| n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new((*sq(9, 10.0, Color::WHITE)).clone(), true)));
    let feathered: Change = |n| n.appearance.effects.push(effect("stylize.feather", serde_json::json!({})));
    let faded: Change = |n| n.appearance.fill_mut().unwrap().opacity = 0.5;
    let multiplied: Change = |n| n.blend = BlendMode::Multiply;
    let isolated: Change = |n| n.isolate = true;
    // A fill of the group itself, on a path of its own for its effect.
    let own: Change = |n| {
        let fill = n.appearance.fill_paint();
        n.appearance.set_fill(Paint::None);
        *n = Node::group(NodeId(3), vec![Arc::new(n.clone())]);
        n.appearance.set_fill(fill);
        n.appearance.fill_mut().unwrap().effects.push(effect("path.offsetPath", serde_json::json!({"offset": 1})));
    };
    let whole = [0.2, 1.0, 0.5, 0.2];
    let added = [0.2, 0.0, 0.0, 0.0];
    for (what, changes, want) in [
        ("opaque", vec![], whole),
        ("in a group", vec![around], whole),
        ("a fill at 50%", vec![faded], added),
        ("an object at 50%", vec![half], added),
        ("in a group at 50%", vec![around, half], added),
        ("masked", vec![masked], added),
        ("in a masked group", vec![around, masked], added),
        ("feathered", vec![feathered], added),
        ("in a feathered group", vec![around, feathered], added),
        ("multiplied", vec![multiplied], added),
        ("in an isolated group", vec![around, isolated], whole),
        ("multiplied in an isolated group", vec![multiplied, around, isolated], added),
        ("in a multiplied group in an isolated one", vec![around, multiplied, around, isolated], added),
        ("the fill of a group", vec![own], whole),
        ("the fill of a masked group", vec![own, masked], added),
    ] {
        let mut member = (*sq(2, 10.0, orange)).clone();
        changes.into_iter().for_each(|change| change(&mut member));
        let mut g = Node::group(NodeId(10), vec![sq(1, 0.0, green), Arc::new(member)]);
        // The opacity of the group with the effect is that of its strips too.
        g.opacity = 0.7;
        g.appearance.effects.push(Effect { id: crate::trap::TRAP.into(), params: serde_json::json!({"thickness": 1.0}), visible: true });
        let out = pathfinder_children(None, &g, None).unwrap();
        assert_eq!(out.len(), 3, "{what}");
        assert_eq!(out[2].appearance.fill_paint().color().unwrap().to_cmyk(), want, "{what}");
    }
}

/// Trap takes each member's top fill that paints: a hidden fill or one at 0% on top is skipped, and a member
/// whose only fill is hidden does not take part.
#[test]
fn trap_skips_a_hidden_fill() {
    let yellow = Color::cmyk(0.0, 0.0, 1.0, 0.0);
    let blue = Color::cmyk(1.0, 0.6, 0.0, 0.0);
    let mut hidden = FillLayer::new(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)));
    hidden.visible = false;
    let trap = |members: Vec<Arc<Node>>| {
        let mut g = Node::group(NodeId(10), members);
        let params = serde_json::json!({"thickness": 1.0, "tintReduction": 100});
        g.appearance.effects.push(Effect { id: crate::trap::TRAP.into(), params, visible: true });
        pathfinder_children(None, &g, None).unwrap()
    };
    let mut covered = (*sq(1, 0.0, yellow)).clone();
    covered.appearance.items.push(AppearanceItem::Fill(hidden.clone()));
    covered.appearance.items.push(AppearanceItem::Fill(FillLayer { visible: true, opacity: 0.0, ..hidden.clone() }));
    // A gradient that is clear from end to end draws nothing either.
    let clear = |offset: f32| GradientStop { opacity: 0.0, ..GradientStop::new(offset, blue) };
    let faded = Gradient::new(GradientKind::Linear, vec![clear(0.0), clear(1.0)]);
    covered.appearance.items.push(AppearanceItem::Fill(FillLayer::new(Paint::Gradient(Box::new(GradientPaint::new(faded))))));
    let out = trap(vec![Arc::new(covered), sq(2, 10.0, blue)]);
    assert_eq!(out.len(), 3, "both squares and one trap");
    assert_eq!(out[2].appearance.fill().unwrap().paint.color(), Some(yellow));
    let only_hidden = Node::path(
        NodeId(1),
        shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
        Appearance { items: vec![AppearanceItem::Fill(hidden)], ..Default::default() },
    );
    assert_eq!(trap(vec![Arc::new(only_hidden), sq(2, 10.0, blue)]).len(), 2, "no trap");
}

/// Trap traps the shapes that a nested group's own fill paints, as those of a member's fill.
#[test]
fn trap_takes_a_nested_groups_own_fill() {
    let yellow = Color::cmyk(0.0, 0.0, 1.0, 0.0);
    let mut inner = Node::group(NodeId(11), vec![bare_sq(1, 0.0)]);
    inner.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(yellow)))];
    let g = Node::group(NodeId(10), vec![Arc::new(inner), sq(2, 10.0, Color::cmyk(1.0, 0.6, 0.0, 0.0))]);
    let params = serde_json::json!({"thickness": 1.0, "tintReduction": 100});
    let out = pathfinder_children(None, &with_effect(g, effect(crate::trap::TRAP, params)), None).unwrap();
    assert_eq!(out.len(), 3, "the group, the square and one trap");
    assert_eq!(out[2].appearance.fill().unwrap().paint.color(), Some(yellow));
}

#[test]
fn hard_mix_takes_the_highest_of_each_cmyk_channel_and_drops_strokes() {
    let mut g = two_overlapping_cmyk_squares();
    g.appearance.effects.push(Effect { id: "pathfinder.hardMix".into(), params: serde_json::json!({}), visible: true });
    let [c, m, y, k] = overlap_cmyk(&g);
    assert!((c - 0.4).abs() < 0.02 && (m - 0.66).abs() < 0.02 && (y - 0.4).abs() < 0.02 && (k - 0.1).abs() < 0.02, "{c} {m} {y} {k}");
}

/// Soft Mix averages the fills: the front one counts in full and the one behind it by the rate.
#[test]
fn soft_mix_weighs_the_fill_behind_by_the_rate_and_drops_strokes() {
    for (rate, want) in [(25.0, [0.36, 0.292, 0.32, 0.08]), (50.0, [0.3333, 0.3533, 0.3333, 0.0667]), (100.0, [0.3, 0.43, 0.35, 0.05])] {
        let mut g = two_overlapping_cmyk_squares();
        g.appearance.effects.push(effect("pathfinder.softMix", serde_json::json!({"mixingRate": rate})));
        assert_near(overlap_cmyk(&g), want, &format!("rate {rate}"));
        // Text counts as the number it starts with.
        g.appearance.effects[0].params = serde_json::json!({"mixingRate": format!("{rate} %")});
        assert_near(overlap_cmyk(&g), want, &format!("rate {rate} as text"));
    }
}

fn assert_near(got: [f32; 4], want: [f32; 4], what: &str) {
    for (g, w) in got.iter().zip(want) {
        assert!((g - w).abs() < 1e-3, "{what}: {got:?}, not {want:?}");
    }
}

/// The paint of the one face that the mix `id` leaves of squares with `fills`, back to front, all in one
/// place.
fn mixed_paint(id: &str, rate: f64, fills: &[Paint]) -> Paint {
    let square = |(at, fill): (usize, &Paint)| {
        let look = Appearance::basic(fill.clone(), Paint::None, 0.0);
        Arc::new(Node::path(NodeId(at as u64 + 1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look))
    };
    let g = Node::group(NodeId(10), fills.iter().enumerate().map(square).collect());
    let out = pathfinder_children(None, &with_effect(g, effect(id, serde_json::json!({"mixingRate": rate}))), None).unwrap();
    let [face] = out.as_slice() else { panic!("one face: {out:#?}") };
    face.appearance.fill_paint().clone()
}

/// Each fill of a Soft Mix counts by the rate as often as there are fills in front of it.
#[test]
fn soft_mix_weighs_a_third_fill_by_the_rate_twice() {
    let fills = [Color::cmyk(0.2, 0.66, 0.4, 0.0), Color::cmyk(0.4, 0.2, 0.3, 0.1), Color::cmyk(0.0, 0.0, 0.9, 0.2)].map(Paint::solid);
    for (rate, want) in [(50.0, [0.1429, 0.1514, 0.6571, 0.1429]), (100.0, [0.2, 0.2867, 0.5333, 0.1])] {
        let color = mixed_paint("pathfinder.softMix", rate, &fills).color().unwrap();
        assert_near(color.to_cmyk(), want, &format!("rate {rate}"));
    }
}

/// RGB fills mix as RGB: Hard Mix takes the least of each of red, green and blue, and Soft Mix their
/// average. A gray mixes with them as RGB, grays alone mix as gray, and a CMYK fill makes the mix CMYK.
#[test]
fn mixes_take_the_color_model_of_the_fills() {
    let rgb = |r: f32, g: f32, b: f32| Color::rgb(r / 255.0, g / 255.0, b / 255.0);
    let (red, green, gray) = (rgb(200.0, 40.0, 90.0), rgb(40.0, 180.0, 10.0), Color::gray(0.5));
    let (hard, soft) = ("pathfinder.hardMix", "pathfinder.softMix");
    for (id, back, front, want) in [
        (hard, red, green, rgb(40.0, 40.0, 10.0)),
        (soft, red, green, rgb(93.33, 133.33, 36.67)),
        (hard, gray, green, rgb(40.0, 127.5, 10.0)),
        (soft, gray, green, rgb(69.17, 162.5, 49.17)),
        (hard, Color::Gray { k: 0.2 }, Color::Gray { k: 0.6 }, Color::Gray { k: 0.6 }),
        (soft, Color::Gray { k: 0.3 }, Color::Gray { k: 0.6 }, Color::Gray { k: 0.5 }),
        (hard, Color::Gray { k: 0.6 }, Color::cmyk(0.5, 0.0, 0.2, 0.1), Color::cmyk(0.5, 0.0, 0.2, 0.6)),
    ] {
        let got = mixed_paint(id, 50.0, &[Paint::solid(back), Paint::solid(front)]).color().unwrap();
        let what = format!("{id}: {got:?}, not {want:?}");
        assert_eq!(std::mem::discriminant(&got), std::mem::discriminant(&want), "{what}");
        let parts = |c: Color| match c {
            Color::Rgb { r, g, b } => [r, g, b, 0.0],
            _ => c.to_cmyk(),
        };
        assert_near(parts(got), parts(want), &what);
    }
}

/// A face with one fill keeps that fill, its swatch and tint included. A gradient in front of a solid
/// fill stays in its place on its whole shape, and one behind it adds no color.
#[test]
fn mixes_keep_a_fill_that_mixes_with_no_other() {
    let swatch = Paint::Solid { color: Color::rgb(0.2, 0.4, 0.6), swatch: Some("Sky".into()), tint: 0.5 };
    let across = |x: f64| {
        let mut g = GradientPaint::new(Default::default());
        g.pin(Rect::new(x, 0.0, x + 10.0, 10.0));
        Paint::Gradient(Box::new(g))
    };
    let gradient = across(0.0);
    let unplaced = Paint::Gradient(Box::new(GradientPaint::new(Default::default())));
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    for id in ["pathfinder.hardMix", "pathfinder.softMix"] {
        for (fills, want) in [
            (vec![swatch.clone()], &swatch),
            (vec![swatch.clone(), Paint::None], &swatch),
            (vec![red.clone(), unplaced.clone()], &gradient),
            (vec![unplaced.clone(), red.clone()], &red),
        ] {
            assert_eq!(&mixed_paint(id, 50.0, &fills), want, "{id}: {fills:?}");
        }
        // Two faces of the square in front, one over the square behind and one beside it.
        let mut g = Node::group(NodeId(10), vec![sq(1, 0.0, Color::BLACK), sq(2, 5.0, Color::BLACK)]);
        Arc::make_mut(&mut g.children_mut().unwrap()[1]).appearance.set_fill(unplaced.clone());
        let out = pathfinder_children(None, &with_effect(g, effect(id, serde_json::json!({}))), None).unwrap();
        let front: Vec<Paint> = out.iter().filter(|n| n.id == NodeId(2)).map(|n| n.appearance.fill_paint()).collect();
        assert_eq!(front, [across(5.0), across(5.0)], "{id}");
    }
}

/// A gradient without a place of its own, which fits what it paints.
fn fitted_gradient() -> Paint {
    Paint::Gradient(Box::new(GradientPaint::new(Default::default())))
}

/// [`fitted_gradient`] at the place it has on a box from `x0` to `x1` that is 10 pt high.
fn gradient_across(x0: f64, x1: f64) -> Paint {
    let mut g = GradientPaint::new(Default::default());
    g.pin(Rect::new(x0, 0.0, x1, 10.0));
    Paint::Gradient(Box::new(g))
}

/// The square of [`sq`] with [`fitted_gradient`] as its fill.
fn gradient_sq(id: u64, x: f64) -> Arc<Node> {
    let mut n = sq(id, x, Color::BLACK);
    Arc::make_mut(&mut n).appearance.set_fill(fitted_gradient());
    n
}

/// The boxes of the pieces that `op` makes of `members` and paints with a gradient, from left to right, each
/// with that gradient.
fn gradient_pieces(op: &str, members: Vec<Arc<Node>>) -> Vec<(Rect, Paint)> {
    let group = with_effect(Node::group(NodeId(10), members), effect(op, serde_json::json!({})));
    let paint = |n: &Node| if op == "pathfinder.outline" { n.appearance.stroke_paint() } else { n.appearance.fill_paint() };
    let made = pathfinder_children(None, &group, None).unwrap();
    let mut pieces: Vec<_> = made.iter().map(|n| (n.geometric_bounds().unwrap().round(), paint(n))).collect();
    pieces.retain(|(_, paint)| matches!(paint, Paint::Gradient(_)));
    pieces.sort_by(|a, b| a.0.x0.total_cmp(&b.0.x0));
    pieces
}

/// The pieces of a shape that another one covers in part show its gradient where the whole shape does. A whole
/// shape needs no place for it, and the one shape of a shape mode is new, so the gradient fits that.
#[test]
fn pieces_show_a_gradient_where_the_whole_shape_does() {
    let made = |op: &str, x: f64| gradient_pieces(op, vec![gradient_sq(1, 0.0), sq(2, x, Color::BLACK)]);
    let whole = gradient_across(0.0, 10.0);
    for op in ["pathfinder.divide", "pathfinder.trim", "pathfinder.merge"] {
        assert_eq!(made(op, 5.0), [(Rect::new(0.0, 0.0, 5.0, 10.0), whole.clone())], "{op}");
        assert_eq!(made(op, 20.0), [(Rect::new(0.0, 0.0, 10.0, 10.0), fitted_gradient())], "{op}");
    }
    assert_eq!(made("pathfinder.crop", 5.0), [(Rect::new(5.0, 0.0, 10.0, 10.0), whole.clone())]);
    let edges = made("pathfinder.outline", 5.0);
    assert!(!edges.is_empty());
    assert!(edges.iter().all(|(_, paint)| *paint == whole), "{edges:?}");
    for op in ["pathfinder.add", "pathfinder.intersect", "pathfinder.exclude", "pathfinder.subtract", "pathfinder.minusBack"] {
        let shape = gradient_pieces(op, vec![gradient_sq(1, 0.0), gradient_sq(2, 5.0)]);
        assert_eq!(shape.iter().map(|(_, paint)| paint).collect::<Vec<_>>(), [&fitted_gradient()], "{op}");
    }
}

/// A piece that Merge joins from several shapes shows their gradient across the box around those that are
/// visible in it, and a piece of one of them shows it where that shape does.
#[test]
fn merge_shows_a_gradient_across_the_shapes_it_joins() {
    // The bar cuts the first square, whose right part touches the second one.
    let bar = Node::path(NodeId(4), shapes::rectangle(Rect::new(4.0, -5.0, 6.0, 15.0)), black());
    let members = vec![gradient_sq(1, 0.0), gradient_sq(2, 10.0), gradient_sq(3, 30.0), Arc::new(bar)];
    let want = [
        (Rect::new(0.0, 0.0, 4.0, 10.0), gradient_across(0.0, 10.0)),
        (Rect::new(6.0, 0.0, 20.0, 10.0), gradient_across(0.0, 20.0)),
        (Rect::new(30.0, 0.0, 40.0, 10.0), fitted_gradient()),
    ];
    assert_eq!(gradient_pieces("pathfinder.merge", members), want);
}

/// The shapes that show in a piece of Merge are those in front somewhere in it, whether the pieces lie beside or
/// below each other, and also where an area raises one of them. Shapes that cross too often to tell give an error.
#[test]
fn merge_tells_which_shapes_show_in_a_piece() {
    let shape = |(x0, x1): (f64, f64), key: u64, down: bool| {
        let r = if down { Rect::new(0.0, x0, 10.0, x1) } else { Rect::new(x0, 0.0, x1, 10.0) };
        po::Shape::new(shapes::rectangle(r), FillRule::NonZero, key)
    };
    let found = |stack: &[po::Shape], weaves: &[po::Weave]| {
        let pieces = combine_shapes(PathfinderOp::Merge, stack, weaves, 0.01).unwrap();
        let starts = pieces.iter().map(|p| p.path.bounds().unwrap().round()).map(|b| b.x0 + b.y0);
        let mut found: Vec<(f64, Vec<usize>)> = starts.zip(merged_from(stack, weaves, 0.01, &pieces).unwrap()).collect();
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        found
    };
    for down in [false, true] {
        // The first shape lies under the second one, which the third one touches.
        let stack = [(2.0, 8.0), (0.0, 10.0), (10.0, 20.0), (30.0, 40.0)].map(|span| shape(span, 0, down));
        assert_eq!(found(&stack, &[]), [(0.0, vec![1, 2]), (30.0, vec![3])], "down: {down}");
    }
    // The last shape covers the left half of the first one, and the second one the other half, where an area raises
    // the first one over it.
    let stack = [shape((0.0, 10.0), 0, false), shape((5.0, 20.0), 0, false), shape((0.0, 5.0), 1, false)];
    let raised = po::Raised { part: 0, area: shapes::rectangle(Rect::new(6.0, -1.0, 9.0, 11.0)), rule: FillRule::NonZero };
    let weave = po::Weave { parts: vec![0..1, 1..2], raised: vec![raised] };
    assert_eq!(found(&stack, &[]), [(0.0, vec![2]), (5.0, vec![1])]);
    assert_eq!(found(&stack, &[weave]), [(0.0, vec![2]), (5.0, vec![0, 1])]);

    // What the second shape leaves of the first one is thinner than the precision, and is still a part of the piece.
    let stack = [shape((0.0, 10.0), 0, false), shape((0.5, 20.0), 0, false)];
    let piece = combine_shapes(PathfinderOp::Merge, &stack, &[], 1.0).unwrap();
    assert_eq!(merged_from(&stack, &[], 1.0, &piece), Ok(vec![vec![0, 1]]));

    let dense = [dense_bars(1, true), dense_bars(2, false)].map(|n| geometry(&n).map(|(path, rule)| po::Shape::new(path, rule, 0)).unwrap());
    assert_eq!(merged_from(&dense, &[], 0.01, &[]), Err(po::PathOpsError::TooComplex));
    for precision in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(merged_from(&stack, &[], precision, &piece), Err(po::PathOpsError::NonFinite));
    }
}

/// The local contributor scan returns an error when it has too few visits to find all contributors.
#[test]
fn merge_contributor_scan_enforces_its_local_limit() {
    let shape = |x0, x1| po::Shape::new(shapes::rectangle(Rect::new(x0, 0.0, x1, 10.0)), FillRule::NonZero, 0);
    let stack = [shape(0.0, 10.0), shape(10.0, 20.0)];
    let pieces = combine_shapes(PathfinderOp::Merge, &stack, &[], 0.01).unwrap();
    let samples = vec![(0, Point::new(5.0, 5.0)), (1, Point::new(15.0, 5.0))];
    assert_eq!(contributors_at(&stack, &pieces, samples.clone(), MAX_CONTRIBUTOR_SCAN), Ok(vec![vec![0, 1]]));
    assert_eq!(contributors_at(&stack, &pieces, samples, 1), Err(po::PathOpsError::TooComplex));
}

/// Every tooth and the spine contribute to one Merge piece. Finding the contributors visits a
/// bounded number of edges per tooth and counts those visits as geometry work.
#[test]
fn merge_finds_all_comb_contributors_with_local_edge_visits() {
    let teeth = 200;
    let shape = |bounds| po::Shape::new(shapes::rectangle(bounds), FillRule::NonZero, 0);
    let spine = shape(Rect::new(0.0, 0.0, 5.0 * f64::from(teeth), 4.0));
    let stack: Vec<_> = std::iter::once(spine)
        .chain((0..teeth).map(|i| {
            let x = 5.0 * f64::from(i) + 1.0;
            shape(Rect::new(x, 3.0, x + 2.0, 14.0))
        }))
        .collect();
    let pieces = combine_shapes(PathfinderOp::Merge, &stack, &[], 0.01).unwrap();
    assert_eq!(pieces.len(), 1);
    let before = vectorcraft_three_d::geometry_work();
    assert_eq!(merged_from(&stack, &[], 0.01, &pieces).unwrap(), vec![(0..stack.len()).collect::<Vec<_>>()]);
    let visits = vectorcraft_three_d::geometry_work() - before;
    assert!(visits > 0 && visits < (stack.len() * 16) as u64, "{visits} edge visits");
}

/// Merge counts the look for the shapes that show in its pieces as steps of 3D geometry. Without room for that look,
/// the members stay as they are.
#[test]
fn merge_counts_the_look_for_the_shapes_it_joins() {
    let merge = |members: Vec<Arc<Node>>| with_effect(Node::group(NodeId(10), members), effect("pathfinder.merge", serde_json::json!({})));
    let pieces = |group: &Node| pathfinder_children(None, group, None).unwrap().len();
    let steps = |group: &Node| {
        let before = vectorcraft_three_d::geometry_work();
        assert_eq!(pieces(group), 1);
        vectorcraft_three_d::geometry_work() - before
    };
    let fitted = merge(vec![gradient_sq(1, 0.0), gradient_sq(2, 10.0)]);
    let (all, without) = (steps(&fitted), steps(&merge(vec![sq(1, 0.0, Color::BLACK), sq(2, 10.0, Color::BLACK)])));
    assert!(without < all, "{without} of {all} steps");
    let within = |most: u64| crate::noting_incomplete_effects(|| vectorcraft_three_d::within_geometry_work(most, || pieces(&fitted)));
    assert_eq!([within(all), within(all - 1)], [(1, false), (2, true)]);
}

/// A fill whose own effect grows it fits its gradient to the grown shape. The piece that Divide leaves of the shape,
/// its face in Hard Mix and Soft Mix and the trap that it spreads have the gradient there.
#[test]
fn the_gradient_of_a_fill_with_an_effect_stays_in_place() {
    let stops = [0.4, 1.0].map(|yellow| Color::cmyk(0.0, 0.0, yellow, 0.0));
    let gradient = Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, stops[0]), GradientStop::new(1.0, stops[1])]);
    let mut grown = (*sq(1, 0.0, Color::BLACK)).clone();
    grown.appearance = Appearance::basic(Paint::Gradient(Box::new(GradientPaint::new(gradient))), Paint::solid(Color::BLACK), 1.0).into();
    grown.appearance.items[0].effects_mut().push(effect("path.offsetPath", serde_json::json!({"offset": 2})));
    let grown = Arc::new(grown);
    let none = serde_json::json!({});
    for (op, x, params) in [
        ("pathfinder.divide", 5.0, none.clone()),
        ("pathfinder.hardMix", 5.0, none.clone()),
        ("pathfinder.softMix", 5.0, none),
        (crate::trap::TRAP, 10.0, serde_json::json!({"thickness": 1.0, "tintReduction": 100})),
    ] {
        let g = Node::group(NodeId(10), vec![grown.clone(), sq(2, x, Color::cmyk(1.0, 0.6, 0.0, 0.0))]);
        let out = pathfinder_children(None, &with_effect(g, effect(op, params)), None).unwrap();
        let place = |n: &Arc<Node>| match n.appearance.fill_paint() {
            Paint::Gradient(g) => g.geom.map(|g| [g.start.round(), g.end.round()]),
            _ => None,
        };
        assert_eq!(out.iter().filter_map(place).collect::<Vec<_>>(), [[Point::new(-2.0, 5.0), Point::new(12.0, 5.0)]], "{op}");
    }
}

/// Applied after the group's paint, Add, Intersect and Exclude leave nothing, Subtract and Minus Back
/// leave the members with their strokes, and Crop leaves the front member without its stroke.
#[test]
fn a_pathfinder_effect_after_the_paint_takes_the_painted_members() {
    let run = |id: &str, after: bool, front_fill: Paint| {
        let member = |id: u64, x: f64, fill: Paint| {
            let look = Appearance::basic(fill, Paint::solid(Color::BLACK), 2.0);
            Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), look))
        };
        let g = Node::group(NodeId(10), vec![member(1, 0.0, Paint::solid(Color::rgb(1.0, 0.0, 0.0))), member(2, 5.0, front_fill)]);
        let out = pathfinder_children(None, &with_effect(g, effect(id, serde_json::json!({"afterPaint": after}))), None).unwrap();
        out.iter().map(|n| (n.id.0, area(n).round(), !n.appearance.stroke_paint().is_none())).collect::<Vec<_>>()
    };
    let blue = || Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    for id in ["pathfinder.add", "pathfinder.intersect", "pathfinder.exclude"] {
        assert!(run(id, true, blue()).is_empty(), "{id}");
        assert!(!run(id, false, blue()).is_empty(), "{id}");
    }
    for id in ["pathfinder.subtract", "pathfinder.minusBack"] {
        assert_eq!(run(id, true, blue()), [(1, 100.0, true), (2, 100.0, true)], "{id}");
        assert_eq!(run(id, false, blue()).len(), 1, "{id}");
    }
    assert_eq!(run("pathfinder.crop", true, blue()), [(2, 100.0, false)]);
    let cropped = [(1, 50.0, false)];
    assert_eq!(run("pathfinder.crop", false, blue()), cropped);
    assert_eq!(run("pathfinder.crop", true, Paint::None), cropped, "a front member without a fill crops");
    assert_eq!(run("pathfinder.divide", true, blue()), run("pathfinder.divide", false, blue()), "Divide draws the same");
    // A translucent group stays one group.
    let faded = Arc::new(half(Node::group(NodeId(11), vec![sq(1, 0.0, Color::BLACK), sq(2, 5.0, Color::BLACK)])));
    let g = Node::group(NodeId(10), vec![faded.clone(), sq(3, 20.0, Color::BLACK)]);
    let out = pathfinder_children(None, &with_effect(g, effect("pathfinder.subtract", serde_json::json!({"afterPaint": true}))), None).unwrap();
    assert_eq!(out.first(), Some(&faded));
}

#[test]
fn crop_after_the_paint_uses_an_unfilled_open_front_path_to_crop() {
    let path = craft_geom::SubPath::polyline(&[Point::new(1.0, 1.0), Point::new(9.0, 1.0), Point::new(1.0, 9.0)], false);
    let front = Node::path(NodeId(2), PathData::single(path), Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0));
    let back = sq(1, 0.0, Color::BLACK);
    let back_area = area(&back);
    let mut g = with_effect(Node::group(NodeId(10), vec![back, Arc::new(front)]), effect("pathfinder.crop", serde_json::json!({"afterPaint": true})));
    let mut doc = Document::new(100.0, 100.0);
    let result = |doc: &Document, g: &Node| {
        let drawn = doc.with_open_fills_hidden_in(g);
        let out = pathfinder_children(Some(doc), &drawn, None).unwrap();
        assert_eq!(out.len(), 1);
        (out[0].appearance.fill_paint().color(), area(&out[0]))
    };
    assert_eq!(result(&doc, &g).0, Some(Color::WHITE));
    doc.setup.dont_fill_open_paths = true;
    let (fill, cropped_area) = result(&doc, &g);
    assert_eq!(fill, Some(Color::BLACK));
    assert!(cropped_area > 0.0 && cropped_area < back_area);
    g.appearance.effects[0].params = serde_json::json!({"afterPaint": false});
    assert_eq!(result(&doc, &g), (fill, cropped_area));
}

/// After the group's paint, Crop leaves each filled run of the type in front in its own color.
#[test]
fn crop_after_the_paint_leaves_the_runs_of_the_type_in_front() {
    if skip_without_craft_fonts() {
        return;
    }
    let (green, blue) = (Color::rgb(0.0, 1.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    let mut g = square_and(Some(type_hi(Paint::solid(green), Paint::solid(blue))), "pathfinder.crop");
    g.appearance.effects[0].params = serde_json::json!({"afterPaint": true});
    let colors: Vec<_> = results(&g).iter().map(|n| n.appearance.fill_paint().color()).collect();
    assert_eq!(colors, [Some(green), Some(blue)]);
}

/// After the paint, Crop on a filled compound shape leaves its whole area, for the shape's own fill to
/// paint.
#[test]
fn crop_after_the_paint_leaves_the_area_of_a_filled_compound_shape() {
    let mut g = compound_shape(ShapeMode::Add);
    let whole = po::area(&compound_shape_area(None, &g, None).unwrap(), FillRule::NonZero).abs();
    g.appearance.effects.push(effect("pathfinder.crop", serde_json::json!({"afterPaint": true})));
    let out = pathfinder_children(None, &g, None).unwrap();
    assert_eq!(out.len(), 1, "{out:#?}");
    assert!((area(&out[0]) - whole).abs() < 0.01 && out[0].appearance.items.is_empty(), "{out:#?}");
}

/// Soft Mix and Hard Mix mix the top fill that paints: a hidden fill above it adds no color.
#[test]
fn mixes_skip_a_hidden_fill() {
    for effect in ["pathfinder.softMix", "pathfinder.hardMix"] {
        let mut plain = two_overlapping_cmyk_squares();
        plain.appearance.effects.push(Effect { id: effect.into(), params: serde_json::json!({"mixingRate": 50.0}), visible: true });
        let mut covered = plain.clone();
        let NodeKind::Group { children, .. } = &mut covered.kind else { panic!("group") };
        let mut hidden = FillLayer::new(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)));
        hidden.visible = false;
        for c in children.iter_mut() {
            Arc::make_mut(c).appearance.items.push(AppearanceItem::Fill(hidden.clone()));
        }
        assert_eq!(overlap_cmyk(&covered), overlap_cmyk(&plain), "{effect}");
    }
}

/// The strokes of `pieces` that paint, and whether one of `pieces` has the fill `color`.
fn strokes_and_fill(pieces: &[Arc<Node>], color: Color) -> (usize, bool) {
    let strokes = pieces.iter().flat_map(|p| &p.appearance.items).filter(|i| !i.is_fill() && paints(i)).count();
    (strokes, pieces.iter().any(|p| p.appearance.fill_paint().color() == Some(color)))
}

/// Trim, Merge and Crop remove the strokes of every member, as public documentation describes: of a
/// path, a compound path, a nested group's path, a compound shape and a symbol instance's art. The
/// fills stay. Divide and Subtract keep the strokes.
#[test]
fn trim_merge_and_crop_remove_the_strokes_of_every_member() {
    let green = Color::rgb(0.0, 1.0, 0.0);
    let look = |color: Color| Appearance::basic(Paint::solid(color), Paint::solid(Color::BLACK), 2.0);
    let stroked = |id: u64, x: f64, color: Color| {
        let mut n = (*sq(id, x, color)).clone();
        n.appearance = look(color).into();
        Arc::new(n)
    };
    let mut compound = Node::new(NodeId(3), NodeKind::Compound { children: vec![sq(4, 0.0, green)], rule: FillRule::NonZero });
    compound.appearance = look(green).into();
    let mut shape = Node::group(NodeId(3), vec![sq(4, 0.0, green)]);
    shape.extras_mut().compound_shape = true;
    shape.appearance = look(green).into();
    let members = [
        ("path", (*stroked(3, 0.0, green)).clone()),
        ("compound path", compound),
        ("nested group", Node::group(NodeId(3), vec![Arc::new(Node::group(NodeId(4), vec![stroked(5, 0.0, green)]))])),
        ("compound shape", shape),
        ("symbol", Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "s".into(), xf: craft_geom::Affine::IDENTITY })),
    ];
    let art = Node::group(NodeId(20), vec![stroked(21, 0.0, green)]);
    let hook = move |_: &Node| Some(art.clone());
    for (what, member) in members {
        let pieces = |effect: &str| {
            let mut g = Node::group(NodeId(10), vec![Arc::new(member.clone()), stroked(2, 5.0, Color::rgb(1.0, 0.0, 0.0))]);
            g.appearance.effects.push(Effect { id: effect.into(), params: serde_json::json!({}), visible: true });
            pathfinder_children(None, &g, Some(&hook)).unwrap()
        };
        for (effect, count) in [("pathfinder.trim", 2), ("pathfinder.merge", 2), ("pathfinder.crop", 1)] {
            let made = pieces(effect);
            assert_eq!(made.len(), count, "{what}, {effect}: {made:?}");
            assert_eq!(strokes_and_fill(&made, green), (0, true), "{what}, {effect}: {made:?}");
        }
        for effect in ["pathfinder.divide", "pathfinder.subtract"] {
            let made = pieces(effect);
            assert_eq!(strokes_and_fill(&made, green), (made.len(), true), "{what}, {effect}: {made:?}");
        }
    }
}

/// Trim, Merge and Crop remove the strokes of type as well, which Divide keeps: those of the
/// characters of plain type, those of stretched type, whose outlines hold them as black filled paths
/// with or without a geometry effect, and those that the type object has over its characters.
#[test]
fn trim_merge_and_crop_remove_the_strokes_of_type() {
    if skip_without_craft_fonts() {
        return;
    }
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let style = CharStyle { size: 100.0, fill: Paint::solid(blue), stroke: Paint::solid(Color::BLACK), stroke_width: 4.0, ..CharStyle::default() };
    let text = |style: CharStyle, stretch: f64| {
        let mut t = TextObject::point(Point::new(70.0, 80.0), "H", style);
        t.xf *= craft_geom::Affine::scale_non_uniform(stretch, 1.0);
        Node::new(NodeId(2), NodeKind::Text(Box::new(t)))
    };
    let mut moved = text(style.clone(), 1.5);
    moved.appearance.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 5}), visible: true });
    let mut stroked = text(CharStyle { stroke: Paint::None, ..style.clone() }, 1.0);
    stroked.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 4.0)));
    let cases =
        [("plain", text(style.clone(), 1.0)), ("stretched", text(style, 1.5)), ("stretched and moved", moved), ("stroked as an object", stroked)];
    let square = Node::path(
        NodeId(1),
        shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)),
        Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0),
    );
    for (what, text) in cases {
        // How many pieces have a stroke or the black fill of one, and whether one has the blue fill.
        let painted = |effect: &str| {
            let mut g = Node::group(NodeId(10), vec![Arc::new(text.clone()), Arc::new(square.clone())]);
            g.appearance.effects.push(Effect { id: effect.into(), params: serde_json::json!({}), visible: true });
            let made = results(&g);
            let black = made.iter().filter(|p| p.appearance.fill_paint().color() == Some(Color::BLACK)).count();
            let (strokes, filled) = strokes_and_fill(&made, blue);
            (strokes + black, filled)
        };
        let (strokes, filled) = painted("pathfinder.divide");
        assert!(strokes > 0, "{what}: Divide keeps them");
        // The stroke of the type object is a shape without a fill over the characters, so Divide paints every face with it.
        assert_eq!(filled, what != "stroked as an object", "{what}: Divide");
        for effect in ["pathfinder.trim", "pathfinder.merge", "pathfinder.crop"] {
            assert_eq!(painted(effect), (0, true), "{what}, {effect}");
        }
    }
}

/// A stroked frame around area type hides none of the square behind it once Trim or Merge has removed
/// its stroke: only the letter does.
#[test]
fn a_stroked_type_frame_hides_nothing_under_trim_and_merge() {
    if skip_without_craft_fonts() {
        return;
    }
    let mut t = TextObject::point(Point::ZERO, "H", CharStyle { size: 40.0, fill: Paint::solid(Color::BLACK), ..CharStyle::default() });
    t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)) };
    t.type_path_paint = Some(Box::new(Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0)));
    let text = Node::new(NodeId(2), NodeKind::Text(Box::new(t)));
    let red = Color::rgb(1.0, 0.0, 0.0);
    for effect in ["pathfinder.trim", "pathfinder.merge"] {
        let made = results(&square_and(Some(text.clone()), effect));
        let shown = |c: Color| made.iter().filter(|p| p.appearance.fill_paint().color() == Some(c)).map(|p| area(p)).sum::<f64>();
        assert!(shown(Color::BLACK) > 10.0, "{effect}: the letter: {made:?}");
        assert!((shown(red) + shown(Color::BLACK) - 10_000.0).abs() < 1.0, "{effect}: the rest of the square: {made:?}");
    }
}

/// An inline graphic that does not fit in the frame of its type is not placed, so its anchors take none of the
/// steps for 3D geometry.
#[test]
fn an_overset_inline_graphic_counts_no_anchors() {
    if skip_without_craft_fonts() {
        return;
    }
    let doc = doc_with_symbols(vec![("s", square_at_100())]);
    let counted = |side: f64| {
        let mut t = TextObject::point(Point::ZERO, "", CharStyle { size: 40.0, ..CharStyle::default() });
        t.runs = vec![vectorcraft_doc::text::TextRun::inline(vectorcraft_doc::text::InlineArt::new("s"), CharStyle::default())];
        t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, side, side)) };
        let before = vectorcraft_three_d::geometry_work();
        assert!(spend_inline_anchors(Some(&doc), &Node::new(NodeId(2), NodeKind::Text(Box::new(t)))));
        vectorcraft_three_d::geometry_work() - before
    };
    assert_eq!(counted(2.0), 0, "a frame that does not hold it");
    assert!(counted(500.0) > 0, "a frame that holds it");
}

/// Point type "HI" at 60 pt inside the square of [`square_and`], each letter a run in its own paint.
fn type_hi(h: Paint, i: Paint) -> Node {
    let style = |fill: Paint| CharStyle { size: 60.0, fill, stroke: Paint::None, ..CharStyle::default() };
    let mut t = TextObject::point(Point::new(10.0, 80.0), "H", style(h));
    t.runs.push(vectorcraft_doc::TextRun::new("I", style(i)));
    Node::new(NodeId(2), NodeKind::Text(Box::new(t)))
}

/// Crop takes the whole of a front type object as its cropping shape, every run of it, with or without
/// a stroke of its own, and leaves only the square behind it.
#[test]
fn crop_cuts_to_every_run_of_the_type_in_front() {
    if skip_without_craft_fonts() {
        return;
    }
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let text = type_hi(Paint::solid(blue), Paint::solid(Color::BLACK));
    let outlines = crate::outline_text(&text).unwrap();
    let glyphs: f64 = outlines.children().unwrap().iter().map(|c| area(c)).sum();
    assert!(glyphs > 100.0, "{glyphs}");
    for stroked in [false, true] {
        let mut text = text.clone();
        if stroked {
            text.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(blue), 2.0)));
        }
        let made = results(&square_and(Some(text), "pathfinder.crop"));
        assert_eq!(made.len(), 1, "stroked {stroked}: {made:?}");
        assert_eq!(made[0].appearance.fill_paint().color(), Some(Color::rgb(1.0, 0.0, 0.0)), "stroked {stroked}");
        assert!((area(&made[0]) - glyphs).abs() < glyphs * 0.01, "stroked {stroked}: {} of {glyphs}", area(&made[0]));
    }
}

/// Crop leaves nothing when the type in front has no area at the effect's precision, instead of
/// cropping to the object behind it.
#[test]
fn crop_to_type_without_area_at_the_precision_leaves_nothing() {
    if skip_without_craft_fonts() {
        return;
    }
    let style = CharStyle { size: 0.5, fill: Paint::solid(Color::BLACK), ..CharStyle::default() };
    let mut t = TextObject::point(Point::new(50.0, 50.0), "H", style.clone());
    t.runs.push(vectorcraft_doc::TextRun::new("I", style));
    let text = Node::new(NodeId(3), NodeKind::Text(Box::new(t)));
    let mut g = Node::group(NodeId(10), vec![sq(1, 0.0, Color::rgb(1.0, 0.0, 0.0)), sq(2, 5.0, Color::rgb(0.0, 0.0, 1.0)), Arc::new(text)]);
    g.appearance.effects.push(Effect { id: "pathfinder.crop".into(), params: serde_json::json!({"precision": 2.0}), visible: true });
    assert_eq!(results(&g), Vec::<Arc<Node>>::new());
}

/// Under a group's Transform effect, a path whose stroke has an effect of its own is drawn as a shape
/// for its fill and one for its stroke, and a group's own stroke as shapes over its members. Trim and
/// Merge remove those strokes and keep the whole fill, which their shapes do not hide.
#[test]
fn trim_and_merge_keep_the_fill_under_a_stroke_drawn_apart() {
    let red = Color::rgb(1.0, 0.0, 0.0);
    let moved = |mut g: Node| {
        g.appearance.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 5}), visible: true });
        g
    };
    let stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
    let mut offset = stroke.clone();
    offset.effects.push(Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 2}), visible: true });
    let mut path = (*sq(3, 0.0, red)).clone();
    path.appearance.items.push(AppearanceItem::Stroke(offset));
    let mut framed = Node::group(NodeId(4), vec![sq(3, 0.0, red)]);
    framed.appearance.items.push(AppearanceItem::Stroke(stroke));
    for (what, member) in [("path", path), ("group", moved(framed))] {
        let inner = moved(Node::group(NodeId(2), vec![Arc::new(member)]));
        for effect in ["pathfinder.trim", "pathfinder.merge"] {
            let mut g = Node::group(NodeId(10), vec![Arc::new(inner.clone())]);
            g.appearance.effects.push(Effect { id: effect.into(), params: serde_json::json!({}), visible: true });
            let made = pathfinder_children(None, &g, None).unwrap();
            assert_eq!(strokes_and_fill(&made, red), (0, true), "{what}, {effect}: {made:?}");
            let filled: f64 = made.iter().filter(|p| p.appearance.fill_paint().color() == Some(red)).map(|p| area(p)).sum();
            assert!((filled - 100.0).abs() < 0.1, "{what}, {effect}: {filled}");
        }
    }
}

/// Trim removes the strokes of stretched type that Divide, listed before it, has cut into pieces.
#[test]
fn trim_after_divide_removes_the_strokes_of_stretched_type() {
    if skip_without_craft_fonts() {
        return;
    }
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let style = CharStyle { size: 60.0, fill: Paint::solid(blue), stroke: Paint::solid(Color::BLACK), stroke_width: 4.0, ..CharStyle::default() };
    let mut t = TextObject::point(Point::new(10.0, 80.0), "H", style);
    t.xf *= craft_geom::Affine::scale_non_uniform(1.5, 1.0);
    let mut g = square_and(Some(Node::new(NodeId(2), NodeKind::Text(Box::new(t)))), "pathfinder.divide");
    let black = |g: &Node| results(g).iter().filter(|p| p.appearance.fill_paint().color() == Some(Color::BLACK)).count();
    assert!(black(&g) > 0, "Divide keeps the strokes");
    g.appearance.effects.push(Effect { id: "pathfinder.trim".into(), params: serde_json::json!({}), visible: true });
    assert_eq!(black(&g), 0);
    assert!(strokes_and_fill(&results(&g), blue).1, "the letter stays");
}

/// Crop crops to the frame of the type in front when its stroked frame is all that the type draws,
/// also under a path without points, which takes no part.
#[test]
fn crop_crops_to_a_stroked_frame_without_letters() {
    let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
    t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 8.0, 10.0)) };
    t.type_path_paint = Some(Box::new(Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0)));
    let text = Node::new(NodeId(3), NodeKind::Text(Box::new(t)));
    let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    let empty = Node::path(NodeId(4), PathData::default(), Appearance::basic(Paint::solid(blue), Paint::None, 0.0));
    let members = [sq(1, 0.0, red), sq(2, 5.0, blue), Arc::new(text)];
    for above in [None, Some(Arc::new(empty))] {
        let mut g = Node::group(NodeId(10), members.iter().cloned().chain(above).collect());
        g.appearance.effects.push(Effect { id: "pathfinder.crop".into(), params: serde_json::json!({}), visible: true });
        let made = results(&g);
        let shown = |c: Color| made.iter().filter(|p| p.appearance.fill_paint().color() == Some(c)).map(|p| area(p)).sum::<f64>();
        assert!((shown(red) - 50.0).abs() < 0.1 && (shown(blue) - 30.0).abs() < 0.1, "{made:?}");
    }
}

/// A shape for a stroke that its own effect shrinks to nothing is still a stroke, so Trim, Merge and
/// Crop leave it out.
#[test]
fn a_stroke_shape_that_shrinks_to_nothing_is_removed_as_a_stroke() {
    let inset = Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": -10}), visible: true };
    for stroke in [false, true] {
        let mut shape = (*sq(1, 0.0, Color::BLACK)).clone();
        for item in shape.appearance.items.iter_mut() {
            item.effects_mut().push(inset.clone());
        }
        shape.extras_mut().shape_source = Some(vectorcraft_doc::ShapeSource { object: None, stroke });
        let mut leaves = shaped_leaves(None, vec![shape], &mut 0);
        assert!(matches!(leaves.as_slice(), [one] if is_empty_operand(one)), "{leaves:?}");
        remove_strokes(&mut leaves);
        assert_eq!(leaves.len(), usize::from(!stroke), "stroke {stroke}");
    }
}

/// With a front group of two type objects that draw only their stroked frames, Crop crops to the top
/// frame. The stroke of the other frame is removed, so that frame draws nothing and hides nothing.
#[test]
fn crop_removes_the_stroked_frames_behind_the_one_it_crops_to() {
    let framed = |id: u64, frame: Rect| {
        let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
        t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(frame) };
        t.type_path_paint = Some(Box::new(Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0)));
        Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t))))
    };
    let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    let frames = [framed(3, Rect::new(0.0, 0.0, 6.0, 10.0)), framed(4, Rect::new(2.0, 0.0, 8.0, 10.0))];
    // The front group holds the two frames alone, or over a blue square that covers the red one.
    for (behind, color) in [(None, red), (Some(sq(5, 0.0, blue)), blue)] {
        let front = Node::group(NodeId(2), behind.into_iter().chain(frames.clone()).collect());
        let mut g = Node::group(NodeId(10), vec![sq(1, 0.0, red), Arc::new(front)]);
        g.appearance.effects.push(Effect { id: "pathfinder.crop".into(), params: serde_json::json!({}), visible: true });
        let made = results(&g);
        assert_eq!(strokes_and_fill(&made, color), (0, true), "{made:?}");
        let shown: f64 = made.iter().filter(|p| p.appearance.fill_paint().color() == Some(color)).map(|p| area(p)).sum();
        assert!((shown - 60.0).abs() < 0.1, "{shown}: {made:?}");
    }
}

/// Trim, Merge and Crop remove the stroke of a path without a fill that an envelope with Distort
/// Appearance has outlined as a filled path, as it does in the art of a placed document. The hook of a
/// symbol instance stands for that evaluation here. Nothing of the stroke hides the art behind.
#[test]
fn trim_merge_and_crop_remove_an_unfilled_stroke_that_an_envelope_bends() {
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
    let (green, blue) = (Color::rgb(0.0, 1.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    let filled =
        |id: u64, r: Rect, c: Color| Arc::new(Node::path(NodeId(id), shapes::rectangle(r), Appearance::basic(Paint::solid(c), Paint::None, 0.0)));
    let stroked = |r: Rect| Node::path(NodeId(3), shapes::rectangle(r), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0));
    // A square across x = 50, and one to its left whose Transform effect, which scales strokes, makes
    // a copy to its right as an object of its own.
    let across = stroked(Rect::new(30.0, 30.0, 70.0, 70.0));
    let mut copied = stroked(Rect::new(25.0, 40.0, 45.0, 60.0));
    let params = serde_json::json!({"moveH": 30, "copies": 1, "strokes": true});
    copied.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
    for (what, content) in [("one stroke", across), ("a copied stroke", copied)] {
        let envelope = Node::new(
            NodeId(6),
            NodeKind::Envelope {
                content: vec![Arc::new(content)],
                kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                frame: Box::new(craft_geom::Affine::IDENTITY),
                options: EnvelopeOptions { distort_appearance: true, ..Default::default() },
                fidelity: 50.0,
                editing: false,
            },
        );
        let hook = |n: &Node| matches!(n.kind, NodeKind::SymbolInstance { .. }).then(|| crate::expanded_live_group(None, &envelope));
        let bent = Arc::new(Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "s".into(), xf: craft_geom::Affine::IDENTITY }));
        let evaluated = |members: Vec<Arc<Node>>, effect: &str| {
            let mut g = Node::group(NodeId(10), members);
            g.appearance.effects.push(Effect { id: effect.into(), params: serde_json::json!({}), visible: true });
            pathfinder_children(None, &g, Some(&hook)).unwrap()
        };
        let shown =
            |pieces: &[Arc<Node>], c: Color| -> f64 { pieces.iter().filter(|p| p.appearance.fill_paint().color() == Some(c)).map(|p| area(p)).sum() };
        let (back, left_half) = (filled(1, Rect::new(0.0, 0.0, 100.0, 100.0), green), filled(4, Rect::new(0.0, 0.0, 50.0, 100.0), blue));
        // Between the green square and the blue one, which covers the left half.
        let between = |effect: &str| evaluated(vec![back.clone(), bent.clone(), left_half.clone()], effect);
        let divided = between("pathfinder.divide");
        assert!(shown(&divided, Color::BLACK) > 10.0, "{what}: Divide keeps the outline: {divided:?}");
        for effect in ["pathfinder.trim", "pathfinder.merge", "pathfinder.crop"] {
            let made = between(effect);
            assert_eq!(strokes_and_fill(&made, Color::BLACK), (0, false), "{what}, {effect}: {made:?}");
            assert!((shown(&made, green) - 5_000.0).abs() < 1.0, "{what}, {effect}: the green square is whole where it shows: {made:?}");
        }
        // In front, over the blue square in the same group, the whole outline is what Crop crops to.
        let front = Arc::new(Node::group(NodeId(5), vec![left_half.clone(), bent.clone()]));
        let in_front = |effect: &str| evaluated(vec![back.clone(), front.clone()], effect);
        let outline = shown(&in_front("pathfinder.divide"), Color::BLACK);
        let made = in_front("pathfinder.crop");
        let (left, right) = (shown(&made, blue), shown(&made, green));
        assert!(left > 10.0 && right > 10.0, "{what}: {left} and {right}: {made:?}");
        assert!((left + right - outline).abs() < outline * 0.01, "{what}: {left} and {right} of {outline}: {made:?}");
        assert_eq!(strokes_and_fill(&made, Color::BLACK), (0, false), "{what}: {made:?}");
    }
}

/// Two instances of one symbol in front, whose art has the same ids, stay two objects: Crop crops to
/// the one on top.
#[test]
fn crop_crops_to_the_top_one_of_two_symbol_instances() {
    let red = Color::rgb(1.0, 0.0, 0.0);
    let art = (*sq(21, 0.0, Color::BLACK)).clone();
    let hook = move |n: &Node| {
        let NodeKind::SymbolInstance { xf, .. } = &n.kind else { return None };
        let mut placed = art.clone();
        placed.transform(*xf, false);
        Some(placed)
    };
    let instance = |id: u64, x: f64| {
        let xf = craft_geom::Affine::translate((x, 0.0));
        Arc::new(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "s".into(), xf }))
    };
    let back = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 10.0)), Appearance::basic(Paint::solid(red), Paint::None, 0.0));
    let front = Node::group(NodeId(2), vec![instance(3, 0.0), instance(4, 50.0)]);
    let mut g = Node::group(NodeId(10), vec![Arc::new(back), Arc::new(front)]);
    g.appearance.effects.push(Effect { id: "pathfinder.crop".into(), params: serde_json::json!({}), visible: true });
    let made = pathfinder_children(None, &g, Some(&hook)).unwrap();
    let shown: f64 = made.iter().filter(|p| p.appearance.fill_paint().color() == Some(red)).map(|p| area(p)).sum();
    assert!((shown - 100.0).abs() < 0.1, "{shown}: {made:?}");
}

/// Trim removes the strokes of the stretched type in a Repeat, whose copies are outlined after the
/// Repeat is evaluated.
#[test]
fn trim_removes_the_strokes_of_stretched_type_in_a_repeat() {
    if skip_without_craft_fonts() {
        return;
    }
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let style = CharStyle { size: 60.0, fill: Paint::solid(blue), stroke: Paint::solid(Color::BLACK), stroke_width: 4.0, ..CharStyle::default() };
    let mut t = TextObject::point(Point::new(10.0, 80.0), "H", style);
    t.xf *= craft_geom::Affine::scale_non_uniform(1.5, 1.0);
    let text = Node::new(NodeId(3), NodeKind::Text(Box::new(t)));
    let repeat = Node::new(NodeId(2), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(text)], 20.0, 20.0)));
    let made = |effect: &str| {
        let mut g = Node::group(NodeId(10), vec![Arc::new(repeat.clone())]);
        g.appearance.effects.push(Effect { id: effect.into(), params: serde_json::json!({}), visible: true });
        results(&g)
    };
    let filled = |pieces: &[Arc<Node>], c: Color| pieces.iter().filter(|p| p.appearance.fill_paint().color() == Some(c)).count();
    assert!(filled(&made("pathfinder.divide"), Color::BLACK) > 0, "Divide keeps the strokes");
    let trimmed = made("pathfinder.trim");
    assert_eq!(filled(&trimmed, Color::BLACK), 0, "{trimmed:?}");
    assert!(filled(&trimmed, blue) > 1, "{trimmed:?}");
}

/// A run of type without a fill cuts the art behind it under Trim and Merge as one with a fill does.
#[test]
fn trim_and_merge_cut_with_the_unfilled_runs_of_type() {
    if skip_without_craft_fonts() {
        return;
    }
    let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    let left = |effect: &str, i: Paint| -> f64 {
        let made = results(&square_and(Some(type_hi(Paint::solid(blue), i)), effect));
        made.iter().filter(|p| p.appearance.fill_paint().color() == Some(red)).map(|p| area(p)).sum()
    };
    for effect in ["pathfinder.trim", "pathfinder.merge"] {
        let (filled, unfilled) = (left(effect, Paint::solid(blue)), left(effect, Paint::None));
        assert!(filled > 100.0 && filled < 9_900.0, "{effect}: {filled}");
        assert!((filled - unfilled).abs() < 1.0, "{effect}: {filled} with the letter filled, {unfilled} without");
    }
}

/// A Smooth Color blend of type counts its steps from the colors of the strokes that Trim removes.
#[test]
fn trim_keeps_the_steps_of_a_blend_between_stroke_colors() {
    if skip_without_craft_fonts() {
        return;
    }
    let key = |id: u64, x: f64, stroke: Color| {
        let style =
            CharStyle { size: 60.0, fill: Paint::solid(Color::BLACK), stroke: Paint::solid(stroke), stroke_width: 1.0, ..CharStyle::default() };
        Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(TextObject::point(Point::new(x, 80.0), "H", style)))))
    };
    let children = vec![key(3, 0.0, Color::rgb(1.0, 0.2, 0.0)), key(4, 200.0, Color::rgb(1.0, 0.0, 0.0))];
    let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::SmoothColor, ..Default::default() };
    let blend = Node::new(NodeId(2), NodeKind::Blend { children, spec: Box::new(spec) });
    let drawn = member_leaves(None, &blend, crate::text_outliner()).len();
    assert!(drawn > 20, "{drawn}");
    let mut g = Node::group(NodeId(10), vec![Arc::new(blend)]);
    g.appearance.effects.push(Effect { id: "pathfinder.trim".into(), params: serde_json::json!({}), visible: true });
    let made = results(&g);
    assert_eq!(made.len(), drawn);
    assert_eq!(strokes_and_fill(&made, Color::BLACK), (0, true));
}

/// A compound shape keeps the area it draws under Trim, which takes in the strokes of the stretched
/// type in it, as a direct member and in a nested group.
#[test]
fn trim_keeps_the_area_of_a_compound_shape_with_stroked_type() {
    if skip_without_craft_fonts() {
        return;
    }
    let style =
        CharStyle { size: 60.0, fill: Paint::solid(Color::BLACK), stroke: Paint::solid(Color::BLACK), stroke_width: 4.0, ..CharStyle::default() };
    let mut t = TextObject::point(Point::new(10.0, 80.0), "H", style);
    t.xf *= craft_geom::Affine::scale_non_uniform(1.5, 1.0);
    let text = Node::new(NodeId(4), NodeKind::Text(Box::new(t)));
    let art = Node::group(NodeId(20), vec![Arc::new(text.clone())]);
    let hook = move |n: &Node| match n.kind {
        NodeKind::SymbolInstance { .. } => Some(art.clone()),
        _ => crate::outline_text(n),
    };
    let symbol = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "s".into(), xf: craft_geom::Affine::IDENTITY });
    for (what, member) in [("type", text), ("symbol", symbol)] {
        let mut shape = Node::group(NodeId(3), vec![Arc::new(member)]);
        shape.extras_mut().compound_shape = true;
        shape.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
        let drawn = po::area(&compound_shape_area(None, &shape, Some(&hook)).unwrap(), FillRule::NonZero).abs();
        assert!(drawn > 100.0, "{what}: {drawn}");
        for nested in [false, true] {
            let member = if nested { Node::group(NodeId(5), vec![Arc::new(shape.clone())]) } else { shape.clone() };
            let mut g = Node::group(NodeId(10), vec![Arc::new(member)]);
            g.appearance.effects.push(Effect { id: "pathfinder.trim".into(), params: serde_json::json!({}), visible: true });
            let made: f64 = pathfinder_children(None, &g, Some(&hook)).unwrap().iter().map(|p| area(p)).sum();
            assert!((made - drawn).abs() < drawn * 0.01, "{what}, nested {nested}: {made}, not {drawn}");
        }
    }
}

/// Merge joins the overlapping and the adjoining members with one fill whatever their strokes were,
/// and leaves apart those with another fill or opacity. Trim joins none.
#[test]
fn merge_joins_members_with_one_fill_whatever_their_strokes() {
    let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    // Squares from 0 to 10, 5 to 15 and 15 to 25, stroked 1 pt, 2 pt and 3 pt.
    let pieces = |effect: &str, last: Color, opacity: f32| {
        let mut members = vec![sq(1, 0.0, red), sq(2, 5.0, red), sq(3, 15.0, last)];
        for (m, width) in members.iter_mut().zip([1.0, 2.0, 3.0]) {
            Arc::make_mut(m).appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), width)));
        }
        Arc::make_mut(&mut members[2]).opacity = opacity;
        let mut g = Node::group(NodeId(10), members);
        g.appearance.effects.push(Effect { id: effect.into(), params: serde_json::json!({}), visible: true });
        let made = pathfinder_children(None, &g, None).unwrap();
        made.iter().map(|n| (n.appearance.fill_paint().color().unwrap(), area(n).round(), n.opacity)).collect::<Vec<_>>()
    };
    assert_eq!(pieces("pathfinder.merge", red, 1.0), [(red, 250.0, 1.0)]);
    assert_eq!(pieces("pathfinder.merge", blue, 1.0), [(red, 150.0, 1.0), (blue, 100.0, 1.0)]);
    assert_eq!(pieces("pathfinder.merge", red, 0.5), [(red, 150.0, 1.0), (red, 100.0, 0.5)]);
    assert_eq!(pieces("pathfinder.trim", red, 1.0), [(red, 50.0, 1.0), (red, 100.0, 1.0), (red, 100.0, 1.0)]);
}

/// Merge joins a member whose fill has a mark of Don't Fill Open Paths, as the steps of a blend in a
/// symbol's art do, with one of the same fill without it, and leaves apart one of another color.
#[test]
fn merge_joins_members_whose_fills_differ_only_in_the_open_path_mark() {
    use vectorcraft_doc::open_fills::OpenFill;
    let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    let areas = |second: Color| {
        let mut members = vec![sq(1, 0.0, red), sq(2, 5.0, second)];
        Arc::make_mut(&mut members[1]).appearance.fill_mut().unwrap().open = OpenFill::Key;
        let mut g = Node::group(NodeId(10), members);
        g.appearance.effects.push(Effect { id: "pathfinder.merge".into(), params: serde_json::json!({}), visible: true });
        pathfinder_children(None, &g, None).unwrap().iter().map(|n| area(n).round()).collect::<Vec<_>>()
    };
    assert_eq!(areas(red), [150.0]);
    assert_eq!(areas(blue), [50.0, 100.0]);
}

/// Merge joins members with one gradient whose places differ by rounding, and leaves those apart whose conic gradients
/// start the sweep on opposite sides, however short the vectors of these are.
#[test]
fn merge_joins_members_whose_gradients_are_at_one_place() {
    // The vectors start at one point and end to the right or to the left of it.
    let areas = |ends: [f64; 2]| {
        let mut members = vec![sq(1, 0.0, Color::BLACK), sq(2, 5.0, Color::BLACK)];
        for (member, end) in members.iter_mut().zip(ends) {
            let mut paint = GradientPaint::new(Gradient { kind: GradientKind::Conic, ..Gradient::default() });
            paint.geom = Some(GradientGeom { start: Point::ORIGIN, end: Point::new(end, 0.0), aspect: 1.0, focal: None });
            Arc::make_mut(member).appearance.fill_mut().unwrap().paint = Paint::Gradient(Box::new(paint));
        }
        let g = with_effect(Node::group(NodeId(10), members), effect("pathfinder.merge", serde_json::json!({})));
        pathfinder_children(None, &g, None).unwrap().iter().map(|n| area(n).round()).collect::<Vec<_>>()
    };
    assert_eq!(areas([40.0, 40.0 + 1e-9]), [150.0]);
    assert_eq!(areas([4e-7, -4e-7]), [50.0, 100.0]);
    assert_eq!(areas([40.0, -40.0]), [50.0, 100.0]);
}

/// Merge leaves a member with Isolate Blending apart from one without it when their fills are the same
/// and have a shadow in Multiply, which only the other one shows on the art below, and joins them when
/// the shadow is in Normal mode.
#[test]
fn merge_keeps_a_member_that_isolates_its_shadow_apart() {
    let areas = |mode: &str| {
        let mut members = vec![sq(1, 0.0, Color::BLACK), sq(2, 5.0, Color::BLACK)];
        for m in &mut members {
            let shadow = effect("stylize.dropShadow", serde_json::json!({"mode": mode}));
            Arc::make_mut(m).appearance.items[0].effects_mut().push(shadow);
        }
        Arc::make_mut(&mut members[1]).isolate = true;
        let g = with_effect(Node::group(NodeId(10), members), effect("pathfinder.merge", serde_json::json!({})));
        pathfinder_children(None, &g, None).unwrap().iter().map(|n| area(n).round()).collect::<Vec<_>>()
    };
    assert_eq!(areas("multiply"), [50.0, 100.0]);
    assert_eq!(areas("normal"), [150.0]);
}

/// Outline strokes each edge with a hairline of the top fill that paints, keeping that fill's opacity, blend
/// mode and overprint. A hidden fill or a fill of no paint gives the edges nothing; with no fill
/// that paints, the edges take the top stroke that paints, which skips hidden and 0 pt strokes.
#[test]
fn outline_edges_keep_the_fill_layers_opacity_blend_and_overprint() {
    use vectorcraft_doc::StrokeLayer;
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    let mut fill = FillLayer::new(red.clone());
    (fill.opacity, fill.blend, fill.overprint) = (0.5, BlendMode::Multiply, true);
    let mut hidden = FillLayer::new(Paint::solid(Color::rgb(0.0, 1.0, 0.0)));
    hidden.visible = false;
    let mut stroke = StrokeLayer::new(blue.clone(), 2.0);
    (stroke.opacity, stroke.blend, stroke.overprint) = (0.5, BlendMode::Multiply, true);
    let mut hidden_stroke = StrokeLayer::new(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), 2.0);
    hidden_stroke.visible = false;
    let zero_stroke = StrokeLayer::new(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), 0.0);
    let look = |items: Vec<AppearanceItem>| Appearance { items, ..Default::default() };
    let (f, s) = (AppearanceItem::Fill, AppearanceItem::Stroke);
    let cases = [
        (look(vec![f(fill.clone())]), Some(red.clone())),
        (look(vec![f(fill.clone()), f(hidden.clone())]), Some(red.clone())),
        (look(vec![f(fill.clone()), f(FillLayer::new(Paint::None))]), Some(red.clone())),
        (look(vec![f(hidden.clone())]), None),
        (look(vec![s(stroke.clone())]), Some(blue.clone())),
        (look(vec![f(hidden.clone()), s(stroke.clone())]), Some(blue.clone())),
        (look(vec![s(stroke.clone()), s(hidden_stroke), s(zero_stroke.clone())]), Some(blue.clone())),
        (look(vec![s(zero_stroke)]), None),
    ];
    for (appearance, want) in cases {
        let member = Arc::new(Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), appearance));
        let mut g = Node::group(NodeId(10), vec![member, sq(2, 5.0, Color::rgb(0.0, 0.0, 1.0))]);
        g.appearance.effects.push(Effect { id: "pathfinder.outline".into(), params: serde_json::json!({}), visible: true });
        let out = pathfinder_children(None, &g, None).unwrap();
        let edges: Vec<_> = out.iter().filter(|n| n.id == NodeId(1)).collect();
        assert!(!edges.is_empty(), "{out:#?}");
        for n in edges {
            let [AppearanceItem::Stroke(s)] = n.appearance.items.as_slice() else { panic!("one stroke: {n:#?}") };
            assert_eq!(s.width, HAIRLINE);
            match &want {
                Some(paint) => {
                    assert_eq!(&s.paint, paint);
                    assert_eq!((s.opacity, s.blend, s.overprint), (0.5, BlendMode::Multiply, true), "{s:#?}");
                }
                None => assert!(s.paint.is_none() && s.opacity == 1.0, "{s:#?}"),
            }
        }
    }
}

/// The edges of a member that only an overprinting brushed stroke paints darken what is below them as the art of
/// the brush does, but for those in a white that Discard White Overprint knocks out. A plate without the inks of
/// the stroke shows it in white, which is no such white.
#[test]
fn outline_edges_in_the_white_of_a_brushed_stroke_cover_with_discard_white_overprint() {
    use vectorcraft_doc::StrokeLayer;
    let [white, black] = [0.0, 1.0].map(|k| Paint::solid(Color::cmyk(0.0, 0.0, 0.0, k)));
    let edges = |paint: &Paint, source: Option<&Paint>, discard_white: bool| {
        let mut doc = Document::new(100.0, 100.0);
        doc.setup.discard_white_overprint = discard_white;
        let mut stroke = StrokeLayer::new(paint.clone(), 2.0);
        stroke.plate_source = source.cloned().map(Box::new);
        (stroke.brush, stroke.overprint) = (Some("Marks".into()), true);
        (stroke.blend, stroke.darkened) = (BlendMode::Darken, true);
        let look = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() };
        let member = Arc::new(Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look));
        let mut g = Node::group(NodeId(10), vec![member, sq(2, 5.0, Color::rgb(0.0, 0.0, 1.0))]);
        g.appearance.effects.push(Effect { id: "pathfinder.outline".into(), params: serde_json::json!({}), visible: true });
        let edges = pathfinder_children(Some(&doc), &g, None).unwrap();
        let strokes = edges.iter().filter(|n| n.id == NodeId(1)).filter_map(|n| n.appearance.stroke());
        let mut looks: Vec<_> = strokes.map(|s| (s.blend, s.darkened)).collect();
        looks.dedup();
        looks
    };
    let (covers, darkens) = ([(BlendMode::Normal, false)], [(BlendMode::Darken, true)]);
    assert_eq!(edges(&white, None, true), covers);
    assert_eq!(edges(&white, None, false), darkens);
    assert_eq!(edges(&black, None, true), darkens);
    assert_eq!(edges(&white, Some(&black), true), darkens, "a plate without the black");
    assert_eq!(edges(&white, Some(&white), true), covers, "a plate of a white stroke");
}

#[test]
fn shape_modes_follow_the_pathfinder_panel() {
    let add = pathfinder_children(None, &group_with("pathfinder.add"), None).unwrap();
    assert_eq!(add.len(), 1);
    assert!((area(&add[0]) - 150.0).abs() < 1e-3);
    // Add keeps the front object's paint, Subtract the back one's.
    assert_eq!(add[0].id, NodeId(2));
    let sub = pathfinder_children(None, &group_with("pathfinder.subtract"), None).unwrap();
    assert_eq!(sub[0].id, NodeId(1));
    assert!((area(&sub[0]) - 50.0).abs() < 1e-3);
    let int = pathfinder_children(None, &group_with("pathfinder.intersect"), None).unwrap();
    assert!((area(&int[0]) - 50.0).abs() < 1e-3);
    let div = pathfinder_children(None, &group_with("pathfinder.divide"), None).unwrap();
    assert_eq!(div.len(), 3);
}

/// Add takes a clipping layer's clipping path as its back object, wherever it lies among the members,
/// so the front object's paint is that of the top clipped member.
#[test]
fn add_takes_a_clipping_path_below_the_members_it_clips() {
    let mut clip = (*sq(3, 2.0, Color::rgb(0.0, 1.0, 0.0))).clone();
    clip.set_clipping_path(true);
    for on_top in [false, true] {
        let group = group_with("pathfinder.add");
        let mut members = group.children().unwrap().to_vec();
        members.insert(if on_top { 2 } else { 0 }, Arc::new(clip.clone()));
        let mut layer = Node::layer(NodeId(10), "Layer", vectorcraft_doc::LayerColor::Preset(0));
        layer.appearance = group.appearance.clone();
        *layer.children_mut().unwrap() = members;
        layer.set_clips(true);
        let add = pathfinder_children(None, &layer, None).unwrap();
        assert_eq!(add.iter().map(|n| n.id).collect::<Vec<_>>(), [NodeId(2)], "clipping path on top: {on_top}");
    }
}

/// An Intersect effect draws nothing when a group member's art has no area left at the effect's
/// precision, and so do Minus Back when that group is in front and Subtract when it is at the
/// back. Add, and Subtract with the group in front, leave such a member out.
#[test]
fn intersect_with_a_group_that_collapses_at_its_precision_draws_nothing() {
    let thin_pair = |width: f64| {
        let bar = |id: u64, x: f64| {
            let fill = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
            Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 10.0, x + width, 30.0)), fill))
        };
        Node::group(NodeId(5), vec![bar(3, 10.0), bar(4, 50.0)])
    };
    let with_precision = |front: Node, effect: &str| {
        let mut g = square_and(Some(front), effect);
        g.appearance.effects[0].params = serde_json::json!({"precision": 1.0});
        g
    };
    let int = results(&with_precision(thin_pair(0.5), "pathfinder.intersect"));
    assert!(int.is_empty(), "{int:#?}");
    // Bars wider than the precision keep their area.
    let int = results(&with_precision(thin_pair(2.0), "pathfinder.intersect"));
    let total: f64 = int.iter().map(|n| area(n)).sum();
    assert!((total - 80.0).abs() < 1.0, "{total}: {int:#?}");
    // Add keeps the square alone.
    let add = results(&with_precision(thin_pair(0.5), "pathfinder.add"));
    assert_eq!(add.len(), 1);
    assert!((area(&add[0]) - 10_000.0).abs() < 1.0, "{add:#?}");
    // Minus Back cuts the square from the empty group in front, and Subtract cuts nothing from
    // the square.
    let minus_back = results(&with_precision(thin_pair(0.5), "pathfinder.minusBack"));
    assert!(minus_back.is_empty(), "{minus_back:#?}");
    let subtract = results(&with_precision(thin_pair(0.5), "pathfinder.subtract"));
    assert_eq!(subtract.len(), 1);
    assert!((area(&subtract[0]) - 10_000.0).abs() < 1.0, "{subtract:#?}");
    // With the group at the back, Subtract cuts the square from it and leaves nothing.
    let mut back = with_precision(thin_pair(0.5), "pathfinder.subtract");
    if let NodeKind::Group { children, .. } = &mut back.kind {
        children.reverse();
    }
    let subtract = results(&back);
    assert!(subtract.is_empty(), "{subtract:#?}");
}

/// Divide and Outline draw no piece of a member without fill or stroke, the same as when such
/// pieces are left out.
#[test]
fn divide_and_outline_draw_nothing_for_unpainted_members() {
    let unpainted =
        Arc::new(Node::path(NodeId(2), shapes::rectangle(Rect::new(5.0, 0.0, 15.0, 10.0)), Appearance::basic(Paint::None, Paint::None, 0.0)));
    for effect in ["pathfinder.divide", "pathfinder.outline"] {
        let mut g = Node::group(NodeId(10), vec![sq(1, 0.0, Color::rgb(1.0, 0.0, 0.0)), unpainted.clone()]);
        g.appearance.effects.push(Effect { id: effect.into(), params: serde_json::json!({}), visible: true });
        let out = pathfinder_children(None, &g, None).unwrap();
        assert!(out.iter().any(|n| n.id == NodeId(1)) && out.iter().any(|n| n.id == NodeId(2)), "{effect}: {out:#?}");
        for n in out.iter().filter(|n| n.id == NodeId(2)) {
            assert_eq!(n.appearance.items.iter().filter(|i| !i.paint().is_none()).count(), 0, "{effect}: {n:#?}");
        }
    }
}

/// With Remove Unpainted Artwork, Divide and Outline keep the area of a compound shape whose own
/// appearance has a visible fill and leave out the area of one without.
#[test]
fn remove_unpainted_keeps_a_filled_compound_shapes_area() {
    for effect in ["pathfinder.divide", "pathfinder.outline"] {
        for filled in [true, false] {
            let mut g = compound_shape(ShapeMode::Add);
            if !filled {
                g.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
            }
            g.appearance.effects.push(Effect { id: effect.into(), params: serde_json::json!({"removeUnpainted": true}), visible: true });
            let out = pathfinder_children(None, &g, None).unwrap();
            assert_eq!(!out.is_empty(), filled, "{effect}, filled {filled}: {out:#?}");
        }
    }
}

/// Outline strokes a compound shape's area in the shape's own fill (its top visible one that
/// paints), with Remove Unpainted Artwork on or off. A fitted fill gradient places the same stroke
/// paint on every edge across the whole area. Divide leaves the area's pieces unpainted for the
/// shape's fill to paint.
#[test]
fn outline_strokes_a_compound_shapes_area_in_its_fill() {
    let green = Paint::solid(Color::rgb(0.0, 1.0, 0.0));
    for (remove, covered) in [(false, false), (true, false), (false, true), (true, true)] {
        for effect in ["pathfinder.divide", "pathfinder.outline"] {
            let mut g = compound_shape(ShapeMode::Add);
            if covered {
                // A hidden fill and an unpainted fill above the green one.
                let mut hidden = FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
                hidden.visible = false;
                let mut a = (*g.appearance).clone();
                a.insert_item(a.items.len(), AppearanceItem::Fill(hidden));
                a.insert_item(a.items.len(), AppearanceItem::Fill(FillLayer::new(Paint::None)));
                g.appearance = a.into();
            }
            g.appearance.effects.push(Effect { id: effect.into(), params: serde_json::json!({"removeUnpainted": remove}), visible: true });
            let out = pathfinder_children(None, &g, None).unwrap();
            assert!(!out.is_empty(), "{effect}, remove {remove}");
            for n in &out {
                if effect == "pathfinder.outline" {
                    assert_eq!(n.appearance.stroke_paint(), green, "{effect}, remove {remove}: {n:#?}");
                    assert!(n.appearance.fill_paint().is_none(), "{effect}, remove {remove}: {n:#?}");
                } else {
                    assert!(n.appearance.items.is_empty(), "{effect}, remove {remove}: {n:#?}");
                }
            }
        }
    }
    let mut g = compound_shape(ShapeMode::Add);
    *Arc::make_mut(&mut g.children_mut().unwrap()[1]).path_data_mut().unwrap() = shapes::rectangle(Rect::new(20.0, 0.0, 30.0, 10.0));
    g.appearance.set_fill(fitted_gradient());
    let divide = with_effect(g.clone(), effect("pathfinder.divide", serde_json::json!({})));
    let out = pathfinder_children(None, &divide, None).unwrap();
    assert_eq!(out.len(), 2, "{out:#?}");
    assert!(out.iter().all(|n| n.appearance.items.is_empty()), "{out:#?}");

    let outline = with_effect(g, effect("pathfinder.outline", serde_json::json!({})));
    let edges = pathfinder_children(None, &outline, None).unwrap();
    assert!(!edges.is_empty());
    let paint = gradient_across(0.0, 30.0);
    assert!(edges.iter().all(|n| n.appearance.stroke_paint() == paint), "{edges:#?}");
}

/// Outline of a compound shape with no fill gives the edges no paint of their own when Remove
/// Unpainted Artwork is off. The shape's own appearance strokes the result, so the shape's stroke
/// is not copied onto the edges.
#[test]
fn outline_of_an_unfilled_compound_shape_adds_no_stroke() {
    let mut g = compound_shape(ShapeMode::Add);
    let mut a = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
    if let Some(AppearanceItem::Stroke(s)) = a.items.last_mut() {
        s.opacity = 0.5;
    }
    g.appearance = a.into();
    g.appearance.effects.push(Effect { id: "pathfinder.outline".into(), params: serde_json::json!({"removeUnpainted": false}), visible: true });
    let out = pathfinder_children(None, &g, None).unwrap();
    assert!(!out.is_empty(), "{out:#?}");
    for n in &out {
        assert!(!n.appearance.items.iter().any(paints), "{n:#?}");
    }
}

/// With Remove Unpainted Artwork, Divide keeps the pieces of an unfilled member when its group's
/// own visible fill paints them and leaves them out when the group has no fill. Outline leaves out
/// the member's segments either way.
#[test]
fn remove_unpainted_keeps_members_a_groups_own_fill_paints() {
    let unfilled = Arc::new(Node::path(
        NodeId(2),
        shapes::rectangle(Rect::new(5.0, 0.0, 15.0, 10.0)),
        Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0),
    ));
    for effect in ["pathfinder.divide", "pathfinder.outline"] {
        for filled in [true, false] {
            let mut g = Node::group(NodeId(10), vec![sq(1, 0.0, Color::rgb(1.0, 0.0, 0.0)), unfilled.clone()]);
            if filled {
                g.appearance = Appearance::basic(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), Paint::None, 0.0).into();
            }
            g.appearance.effects.push(Effect { id: effect.into(), params: serde_json::json!({"removeUnpainted": true}), visible: true });
            let out = pathfinder_children(None, &g, None).unwrap();
            assert!(out.iter().any(|n| n.id == NodeId(1)), "{effect}, filled {filled}: {out:#?}");
            let kept = filled && effect == "pathfinder.divide";
            assert_eq!(out.iter().any(|n| n.id == NodeId(2)), kept, "{effect}, filled {filled}: {out:#?}");
        }
    }
}

/// Returns an "H" in blue type at 100 pt on a baseline at y = 80, with its stems on either
/// side of x = 100.
fn type_h() -> Node {
    let style = CharStyle { size: 100.0, fill: Paint::solid(Color::rgb(0.0, 0.0, 1.0)), ..CharStyle::default() };
    Node::new(NodeId(2), NodeKind::Text(Box::new(TextObject::point(Point::new(70.0, 80.0), "H", style))))
}

/// A frame paints behind outlined characters but never adds area to their clipping region.
#[test]
fn type_path_review_clipping_outlines_exclude_frame_art() {
    check_frame_clipping(false);
}

/// The geometry-effect route must use the same glyph-only clipping geometry.
#[test]
fn type_path_review_effected_clipping_outlines_exclude_frame_art() {
    check_frame_clipping(true);
}

/// Frame effects must finish before the enclosing type scales the resulting artwork.
#[test]
fn type_path_review_frame_effects_precede_text_effects() {
    check_frame_effect_order(false);
}

/// Fill effects on the frame use the same ordering as frame stack effects.
#[test]
fn type_path_review_frame_row_effects_precede_text_effects() {
    check_frame_effect_order(true);
}

fn effect_order_type(on_path: bool) -> Node {
    let mut text = TextObject::point(Point::ZERO, "", CharStyle::default());
    let path = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 40.0));
    text.kind =
        if on_path { vectorcraft_doc::TextKind::OnPath { path, start: 0.0, end: None } } else { vectorcraft_doc::TextKind::Area { frame: path } };
    text.type_path_paint = Some(Box::new(Appearance::default_art()));
    Node::new(NodeId(70), NodeKind::Text(Box::new(text)))
}

fn check_frame_effect_order(row: bool) {
    for on_path in [false, true] {
        let mut text = effect_order_type(on_path);
        let NodeKind::Text(t) = &mut text.kind else { panic!("text fixture") };
        let ap = t.type_path_paint.as_deref_mut().unwrap();
        let turn_frame = Effect { id: "distort.transform".into(), params: serde_json::json!({"rotate": 90.0}), visible: true };
        if row {
            ap.items[0].effects_mut().push(turn_frame);
        } else {
            ap.effects.push(turn_frame);
        }
        let frame = crate::reshape::own_effects_art(None, &text.type_path_shape().unwrap()).unwrap();
        let mut expected = Node::group(NodeId(71), vec![Arc::new(frame)]);
        let scale = Effect { id: "distort.transform".into(), params: serde_json::json!({"scaleH": 200.0}), visible: true };
        expected.appearance.effects.push(scale.clone());
        text.appearance.effects.push(scale);
        let expected = evaluate_container(None, &expected).unwrap().geometric_bounds().unwrap();
        let mut drawn = crate::reshape::as_art(None, &text, None).unwrap();
        members_as_drawn(None, &mut drawn);
        let actual = drawn.geometric_bounds().unwrap();
        assert!(
            (actual.origin() - expected.origin()).hypot() < 1e-6
                && (actual.size().width - expected.size().width).abs() < 1e-6
                && (actual.size().height - expected.size().height).abs() < 1e-6,
            "frame then text effects: {actual:?}, expected {expected:?}; on_path={on_path}, row={row}"
        );
    }
}

/// Export preparation must preserve the original text's single knockout element.
#[test]
fn type_path_review_baked_frame_stays_one_knockout_element() {
    for on_path in [false, true] {
        let mut text = effect_order_type(on_path);
        let NodeKind::Text(t) = &mut text.kind else { panic!("text fixture") };
        t.runs = TextObject::point(Point::ZERO, "H", CharStyle::default()).runs;
        t.type_path_paint.as_deref_mut().unwrap().effects.push(Effect {
            id: "path.offsetPath".into(),
            params: serde_json::json!({"offset": 5.0}),
            visible: true,
        });
        text.appearance = Appearance::default_art().into();
        let AppearanceItem::Fill(fill) = &mut text.appearance.items[0] else { panic!("fill fixture") };
        fill.opacity = 0.5;
        let mut knockout = Node::group(NodeId(71), vec![Arc::new(text)]);
        knockout.knockout = vectorcraft_doc::Knockout::On;
        let mut doc = Document::new(400.0, 400.0);
        doc.raise_next_id(10_000);
        doc.insert(Some(doc.layers[0].id), 0, knockout).unwrap();
        let baked = crate::bake_document(&doc).unwrap();
        let group = baked.node(NodeId(71)).unwrap();
        let elements = Node::knockout_elements(group.children().unwrap());
        assert_eq!(elements.len(), 1, "frame and translucent characters composite together");
        assert!(elements[0].children().unwrap().iter().any(|n| matches!(n.kind, NodeKind::Text(_))), "characters stay editable");
    }
}

fn check_frame_clipping(effected: bool) {
    let mut text = TextObject::point(Point::ZERO, "H", CharStyle::default());
    text.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 500.0, 500.0)) };
    let mut unpainted = Node::new(NodeId(70), NodeKind::Text(Box::new(text)));
    if effected {
        unpainted.appearance.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 30.0}), visible: true });
    }
    let mut painted = unpainted.clone();
    let NodeKind::Text(t) = &mut painted.kind else { panic!("text fixture") };
    t.type_path_paint = Some(Box::new(Appearance::default_art()));
    let drawable = crate::outline_text(&painted).unwrap();
    assert!(drawable.geometric_bounds().unwrap().width() >= 500.0, "drawable outlines keep the frame");
    let outline = crate::reshape::clipping_text_outline(&painted).unwrap();
    let expected = crate::reshape::clipping_text_outline(&unpainted).unwrap();
    assert_eq!(crate::clip_outline(&outline), crate::clip_outline(&expected), "frame paint must not widen outlined clipping text");
    assert_eq!(crate::clip_outline(&painted), crate::clip_outline(&unpainted), "direct clipping uses the same glyph region");
    let mut nested = Node::group(NodeId(71), vec![Arc::new(painted)]);
    crate::reshape::outline_nested_text(None, &mut nested, true);
    assert_eq!(crate::clip_outline(&nested.children().unwrap()[0]), crate::clip_outline(&expected));
}

/// Returns a group with `effect` that holds a red 100 x 100 square and `front` in front of it.
fn square_and(front: Option<Node>, effect: &str) -> Node {
    let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let square = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), red);
    let mut g = Node::group(NodeId(10), [Some(square), front].into_iter().flatten().map(Arc::new).collect());
    g.appearance.effects.push(Effect { id: effect.into(), params: serde_json::json!({}), visible: true });
    g
}

/// Returns the Pathfinder results of `g`, with type outlined as the renderer outlines it.
fn results(g: &Node) -> Vec<Arc<Node>> {
    pathfinder_children(None, g, crate::text_outliner()).unwrap()
}

#[test]
fn type_changes_the_result_of_every_pathfinder_effect() {
    if skip_without_craft_fonts() {
        return;
    }
    let glyphs = crate::outline_text(&type_h()).unwrap();
    let b = glyphs.geometric_bounds().unwrap();
    assert!(b.x0 < 100.0 && b.x1 > 100.0 && b.y0 > 0.0 && b.y1 < 100.0, "{b:?}");
    // `measure` gives the number of results and their total area.
    let measure = |front: Option<Node>, effect: &str| {
        let r = results(&square_and(front, effect));
        (r.len(), r.iter().map(|n| area(n)).sum::<f64>())
    };
    let unchanged: Vec<_> = PATHFINDER_EFFECTS
        .iter()
        .map(|(id, label, _)| (label, measure(Some(type_h()), id), measure(None, id)))
        .filter(|(_, with, without)| with.0 == without.0 && (with.1 - without.1).abs() <= 1.0)
        .collect();
    assert!(unchanged.is_empty(), "(label, with the type, without): {unchanged:?}");
    // The shape modes take the glyph's whole area: the part inside the square and the part outside.
    let glyph_area: f64 = glyphs.children().unwrap().iter().map(|n| area(n)).sum();
    let with_type = |id: &str| measure(Some(type_h()), id).1;
    assert!((with_type("pathfinder.add") - with_type("pathfinder.subtract") - glyph_area).abs() < 0.5, "{glyph_area}");
    assert!((with_type("pathfinder.intersect") + with_type("pathfinder.minusBack") - glyph_area).abs() < 0.5, "{glyph_area}");
    // Outline art nested one group deeper takes part as well.
    let nested: OutlineHook = &|n: &Node| crate::outline_text(n).map(|g| Node::group(n.id, vec![Arc::new(g)]));
    let sub = pathfinder_children(None, &square_and(Some(type_h()), "pathfinder.subtract"), Some(nested)).unwrap();
    assert!((sub.iter().map(|n| area(n)).sum::<f64>() - with_type("pathfinder.subtract")).abs() < 1e-6);
}

#[test]
fn pieces_of_type_keep_its_paint_opacity_and_blend_mode() {
    if skip_without_craft_fonts() {
        return;
    }
    let mut t = type_h();
    (t.opacity, t.blend) = (0.5, BlendMode::Multiply);
    let look = |p: &Arc<Node>| (p.appearance.fill_paint(), p.opacity, p.blend);
    let square = (Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 1.0, BlendMode::Normal);
    let glyph = (Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 0.5, BlendMode::Multiply);
    let looks: Vec<_> = results(&square_and(Some(t.clone()), "pathfinder.divide")).iter().map(look).collect();
    assert!(looks.len() > 1, "a piece of the square and one of the type: {looks:?}");
    assert!(looks.contains(&square) && looks.contains(&glyph) && looks.iter().all(|l| *l == square || *l == glyph), "{looks:?}");
    // In the shape modes a group with the type in front is one shape, styled like the type.
    let green = Appearance::basic(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), Paint::None, 0.0);
    let behind = Node::path(NodeId(3), shapes::rectangle(Rect::new(50.0, 50.0, 150.0, 150.0)), green);
    let both = Node::group(NodeId(4), vec![Arc::new(behind), Arc::new(t)]);
    let added: Vec<_> = results(&square_and(Some(both), "pathfinder.add")).iter().map(look).collect();
    assert_eq!(added, [glyph]);
}

#[test]
fn a_random_transform_on_a_group_moves_its_members_together() {
    let mut g = group_with("distort.transform");
    g.appearance.effects[0].params = serde_json::json!({"moveH": 100, "moveV": 100, "random": true});
    let art = evaluate_container(None, &g).unwrap();
    let corner = |i: usize| art.children().and_then(|c| c.get(i)).and_then(|n| n.geometric_bounds()).map(|b| (b.x0, b.y0)).unwrap();
    let (a, b) = (corner(0), corner(1));
    assert!(a.0 > 0.0 && a.0 < 100.0, "moved by a share of the value: {a:?}");
    assert!((b.0 - a.0 - 5.0).abs() < 1e-9 && (b.1 - a.1).abs() < 1e-9, "{a:?} {b:?}");
}

/// What [`evaluate_container`] makes of black 40 pt type "IIII" (id 3), changed by `style`,
/// in a group with a square and Offset Path 0, which leaves every path as it is.
fn type_in_group(style: impl FnOnce(&mut Node)) -> Node {
    let ts = vectorcraft_doc::CharStyle { size: 40.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(5.0, 60.0), "IIII", ts);
    let mut t = Node::new(NodeId(3), NodeKind::Text(Box::new(text)));
    style(&mut t);
    let mut g = Node::group(NodeId(10), vec![sq(1, 0.0, Color::BLACK), Arc::new(t)]);
    g.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 0}), visible: true });
    let art = evaluate_container(None, &g).unwrap();
    (*art.children().unwrap()[1]).clone()
}

#[test]
fn type_in_a_group_keeps_its_look_when_the_groups_geometry_effects_outline_it() {
    if skip_without_craft_fonts() {
        return;
    }
    use vectorcraft_color::BlendMode;
    let art = type_in_group(|t| (t.opacity, t.blend) = (0.5, BlendMode::Multiply));
    assert!(art.id == NodeId(3) && !matches!(art.kind, NodeKind::Text(_)), "{art:?}");
    assert_eq!((art.opacity, art.blend), (0.5, BlendMode::Multiply));
    // Its opacity mask, its own shadow, its knockout shape option and its visibility stay.
    let mask_art = Node::path(NodeId(4), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::default());
    let mask = vectorcraft_doc::OpacityMask::new(mask_art, true);
    assert_eq!(type_in_group(|t| t.extras_mut().mask = Some(Box::new(mask.clone()))).extras().mask.as_deref(), Some(&mask));
    let shadow = Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({}), visible: true };
    assert_eq!(type_in_group(|t| t.appearance.effects.push(shadow.clone())).appearance.effects, vec![shadow]);
    assert!(type_in_group(|t| t.knockout_shape = true).knockout_shape);
    assert!(!type_in_group(|t| t.visible = false).visible);
    // Its own Transform moves its outlines 30 pt before the group's effect reshapes them.
    let x0 = |n: Node| n.geometric_bounds().unwrap().x0;
    let transform = Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 30}), visible: true };
    let moved = x0(type_in_group(|t| t.appearance.effects.push(transform)));
    assert!((moved - x0(type_in_group(|_| {})) - 30.0).abs() < 1e-6, "{moved}");
}

#[test]
fn hidden_effect_or_plain_group_is_untouched() {
    let mut g = group_with("pathfinder.add");
    g.appearance.effects[0].visible = false;
    assert!(pathfinder_children(None, &g, None).is_none());
    assert!(!has_pathfinder(&sq(1, 0.0, Color::BLACK)));
}

#[test]
fn a_transform_on_a_group_moves_the_gradients_of_its_type_and_those_placed_on_its_paths() {
    if skip_without_craft_fonts() {
        return;
    }
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let ramp = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    // The type's characters fit the gradient to its layout; the square has it placed across itself.
    let style = vectorcraft_doc::CharStyle { size: 40.0, fill: Paint::Gradient(Box::new(ramp.clone())), ..Default::default() };
    let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(5.0, 60.0), "IIII", style);
    let t = Arc::new(Node::new(NodeId(3), NodeKind::Text(Box::new(text))));
    let geom = GradientGeom { start: (0.0, 5.0).into(), end: (10.0, 5.0).into(), aspect: 1.0, focal: None };
    let placed = Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..ramp }));
    let square = Arc::new(Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(placed, Paint::None, 0.0)));
    let start = |n: &Node| match n.appearance.fill_paint() {
        Paint::Gradient(g) => g.geom.unwrap().start.x,
        p => panic!("a gradient: {p:?}"),
    };
    let before = start(&crate::outline_text(&t).unwrap().children().unwrap()[0]);
    let mut g = Node::group(NodeId(10), vec![square, t]);
    g.appearance.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 30}), visible: true });
    let art = evaluate_container(None, &g).unwrap();
    let members = art.children().unwrap();
    let after = start(&members[1].children().unwrap()[0]);
    assert!((after - before - 30.0).abs() < 1e-6, "the type's gradient starts at {before}, then {after}");
    assert!((start(&members[0]) - 30.0).abs() < 1e-6, "the square's gradient moves with it");
}

#[test]
fn a_groups_transform_moves_the_gradient_of_its_own_fill() {
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let ramp = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    let geom = GradientGeom { start: (0.0, 5.0).into(), end: (15.0, 5.0).into(), aspect: 1.0, focal: None };
    let mut g = Node::group(NodeId(10), vec![sq(1, 0.0, Color::BLACK), sq(2, 5.0, Color::BLACK)]);
    g.appearance
        .items
        .push(AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..ramp })))));
    g.appearance.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 30}), visible: true });
    let art = evaluate_container(None, &g).unwrap();
    let mut starts = vec![];
    art.walk(&mut |c: &Node| {
        if let Paint::Gradient(p) = c.appearance.fill_paint() {
            starts.push(p.geom.unwrap().start.x);
        }
    });
    assert!(!starts.is_empty() && starts.iter().all(|s| (s - 30.0).abs() < 1e-6), "{starts:?}");
}

/// The art Pathfinder and compound shapes take (`shape_art`) paints as the canvas does: a path's
/// gradient and a group's own fill move with a Transform effect.
#[test]
fn shape_art_moves_gradients_with_a_transform_effect() {
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let ramp = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    let geom = GradientGeom { start: (0.0, 5.0).into(), end: (10.0, 5.0).into(), aspect: 1.0, focal: None };
    let placed = Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..ramp }));
    let moved = || Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 40}), visible: true };
    let starts = |art: &Node| {
        let mut out = vec![];
        art.walk(&mut |c: &Node| {
            for item in &c.appearance.items {
                if let Paint::Gradient(p) = item.paint() {
                    out.push(p.geom.unwrap().start.x);
                }
            }
        });
        out
    };
    let mut path = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(placed.clone(), Paint::None, 0.0));
    path.appearance.effects.push(moved());
    let got = starts(&shape_art(None, &path, None).unwrap());
    assert!(got.len() == 1 && (got[0] - 40.0).abs() < 1e-6, "the path's gradient: {got:?}");
    let mut g = Node::group(NodeId(10), vec![sq(2, 0.0, Color::BLACK)]);
    g.appearance.items.push(AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(placed)));
    g.appearance.effects.push(moved());
    let got = starts(&shape_art(None, &g, None).unwrap());
    assert!(!got.is_empty() && got.iter().all(|s| (s - 40.0).abs() < 1e-6), "the group's own fill: {got:?}");
}

/// A symbol instance's Transform effect moves the gradient placed on its art's own fill in the
/// art Pathfinder takes, as it moves its members.
#[test]
fn shape_art_moves_the_gradient_of_a_symbol_instances_art_with_its_transform() {
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let ramp = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    let geom = GradientGeom { start: (0.0, 5.0).into(), end: (10.0, 5.0).into(), aspect: 1.0, focal: None };
    let placed = Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..ramp }));
    let mut art = Node::group(NodeId(20), vec![sq(21, 0.0, Color::BLACK)]);
    art.appearance.items.push(AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(placed)));
    let hook = move |_: &Node| Some(art.clone());
    let mut instance = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "s".into(), xf: craft_geom::Affine::IDENTITY });
    instance.appearance.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 30}), visible: true });
    let out = shape_art(None, &instance, Some(&hook)).unwrap();
    let Paint::Gradient(g) = out.appearance.fill_paint() else { panic!("a gradient: {:?}", out.appearance) };
    assert!((g.geom.unwrap().start.x - 30.0).abs() < 1e-6, "{:?}", g.geom);
    assert!((out.geometric_bounds().unwrap().x0 - 30.0).abs() < 1e-6, "the art moves");
}

/// Under a Warp effect, the gradient placed on a symbol instance's art's own fill follows the art's
/// bounds, and the gradient placed on a compound shape follows its area's bounds, each from before
/// the warp to after it, in the art Pathfinder takes.
#[test]
fn shape_art_moves_the_gradients_of_a_symbol_instances_art_and_a_compound_shape_with_a_warp() {
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let ramp = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    let geom = GradientGeom { start: (2.0, 3.0).into(), end: (9.0, 3.0).into(), aspect: 1.0, focal: None };
    let placed = Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..ramp }));
    let follow = |p: Point, from: Rect, to: Rect| {
        Point::new(to.x0 + (p.x - from.x0) / from.width() * to.width(), to.y0 + (p.y - from.y0) / from.height() * to.height())
    };
    let check = |out: &Node, from: Rect, what: &str| {
        let to = out.geometric_bounds().unwrap();
        assert_ne!(from, to, "{what}: the warp changes the bounds");
        let Paint::Gradient(g) = out.appearance.fill_paint() else { panic!("{what}: a gradient: {:?}", out.appearance) };
        let got = g.geom.unwrap();
        let (s, e) = (follow(geom.start, from, to), follow(geom.end, from, to));
        assert!(got.start.distance(s) < 1e-6 && got.end.distance(e) < 1e-6, "{what}: {got:?}, want {s:?} {e:?}");
    };
    for style in ["arc", "rise", "bulge"] {
        let warp = || Effect { id: format!("warp.{style}"), params: serde_json::json!({"bend": 40.0}), visible: true };
        let mut art = Node::group(NodeId(20), vec![sq(21, 0.0, Color::BLACK)]);
        art.appearance.items.push(AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(placed.clone())));
        let hook = move |_: &Node| Some(art.clone());
        let mut instance = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "s".into(), xf: craft_geom::Affine::IDENTITY });
        instance.appearance.effects.push(warp());
        check(&shape_art(None, &instance, Some(&hook)).unwrap(), Rect::new(0.0, 0.0, 10.0, 10.0), &format!("warp.{style} on a symbol instance"));
        let mut shape = compound_shape(ShapeMode::Add);
        shape.appearance = Appearance::basic(placed.clone(), Paint::None, 0.0).into();
        shape.appearance.effects.push(warp());
        check(&shape_art(None, &shape, None).unwrap(), Rect::new(0.0, 0.0, 15.0, 10.0), &format!("warp.{style} on a compound shape"));
    }
}

#[test]
fn a_groups_transform_and_free_distort_move_the_gradients_placed_on_its_paths() {
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let ramp = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    let geom = GradientGeom { start: (0.0, 5.0).into(), end: (10.0, 5.0).into(), aspect: 1.0, focal: None };
    let placed = Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..ramp }));
    let ends = |e: Effect| {
        let square =
            Arc::new(Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(placed.clone(), Paint::None, 0.0)));
        let mut g = Node::group(NodeId(10), vec![square, sq(2, 20.0, Color::BLACK)]);
        g.appearance.effects.push(e);
        let art = evaluate_container(None, &g).unwrap();
        match art.children().unwrap()[0].appearance.fill_paint() {
            Paint::Gradient(g) => g.geom.map(|g| (g.start, g.end)).unwrap(),
            p => panic!("a gradient: {p:?}"),
        }
    };
    let near = |a: Point, b: Point| a.distance(b) < 1e-6;
    // A quarter turn about the group's center (15, 5) takes (0, 5) to (15, 20) and (10, 5) to (15, 10).
    let (s, e) = ends(Effect { id: "distort.transform".into(), params: serde_json::json!({"rotate": 90}), visible: true });
    assert!(near(s, Point::new(15.0, 20.0)) && near(e, Point::new(15.0, 10.0)), "{s:?} {e:?}");
    // Free Distort moving the group's top corners 10 pt right slants the square to 0..20 across:
    // its gradient follows its own bounds (0..10 to 0..20), not the group's (0..30 to 0..40).
    let corners = serde_json::json!({"corners": [[1.0 / 3.0, 0.0], [4.0 / 3.0, 0.0], [1.0, 1.0], [0.0, 1.0]]});
    let (s, e) = ends(Effect { id: "distort.freeDistort".into(), params: corners, visible: true });
    assert!(near(s, Point::new(0.0, 5.0)) && near(e, Point::new(20.0, 5.0)), "{s:?} {e:?}");
}

/// A group's Warp effect moves and scales the gradient placed on each of its paths from that path's
/// bounds before the warp to its bounds after it, not by the group's bounds.
#[test]
fn a_groups_warp_moves_the_gradients_placed_on_its_paths_by_each_paths_bounds() {
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let ramp = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    let geom = |x: f64| GradientGeom { start: (x + 2.0, 3.0).into(), end: (x + 8.0, 3.0).into(), aspect: 1.0, focal: None };
    let placed = |x: f64| Paint::Gradient(Box::new(GradientPaint { geom: Some(geom(x)), ..ramp.clone() }));
    let square = |id: u64, x: f64| {
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::basic(placed(x), Paint::None, 0.0)))
    };
    for style in ["arc", "bulge", "rise", "twist"] {
        let mut g = Node::group(NodeId(10), vec![square(1, 0.0), square(2, 20.0)]);
        g.appearance.effects.push(Effect { id: format!("warp.{style}"), params: serde_json::json!({"bend": 40.0}), visible: true });
        let art = evaluate_container(None, &g).unwrap();
        let mut moved = false;
        for (i, x) in [0.0, 20.0].into_iter().enumerate() {
            let m = &art.children().unwrap()[i];
            let b = m.geometric_bounds().unwrap();
            let follow = |p: Point| Point::new(b.x0 + (p.x - x) / 10.0 * b.width(), b.y0 + p.y / 10.0 * b.height());
            let Paint::Gradient(gp) = m.appearance.fill_paint() else { panic!("a gradient") };
            let got = gp.geom.unwrap();
            let want = geom(x);
            assert!(
                got.start.distance(follow(want.start)) < 1e-6 && got.end.distance(follow(want.end)) < 1e-6,
                "warp.{style} path {i}: {got:?} in {b:?}"
            );
            moved |= got.start.distance(want.start) > 0.1;
        }
        assert!(moved, "warp.{style} moves a gradient");
    }
}

/// Under a group's Warp effect, the group's own placed gradients follow the group's bounds, a
/// nested group's own placed gradients follow the nested group's bounds, and a compound path's
/// placed gradients follow the compound path's bounds, each from before the warp to after it (a
/// stroke's: those bounds inflated by the stroke).
#[test]
fn a_groups_warp_moves_its_own_a_nested_groups_and_a_compound_paths_gradients_by_their_bounds() {
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let ramp = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    let geom = GradientGeom { start: (12.0, 4.0).into(), end: (26.0, 4.0).into(), aspect: 1.0, focal: None };
    let placed = Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..ramp }));
    let own_fill = |n: &mut Node| {
        n.appearance.items.push(AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(placed.clone())));
        n.appearance.items.push(AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(placed.clone(), 3.0)));
    };
    let follow = |p: Point, from: Rect, to: Rect| {
        Point::new(to.x0 + (p.x - from.x0) / from.width() * to.width(), to.y0 + (p.y - from.y0) / from.height() * to.height())
    };
    for style in ["arc", "bulge", "rise", "flag"] {
        let mut inner = Node::group(NodeId(5), vec![sq(1, 0.0, Color::BLACK)]);
        own_fill(&mut inner);
        let ring = vec![
            Arc::new(Node::path(NodeId(6), shapes::rectangle(Rect::new(20.0, 0.0, 30.0, 14.0)), Appearance::default())),
            Arc::new(Node::path(NodeId(7), shapes::rectangle(Rect::new(23.0, 3.0, 27.0, 7.0)), Appearance::default())),
        ];
        let mut compound = Node::new(NodeId(3), NodeKind::Compound { children: ring, rule: FillRule::EvenOdd });
        compound.appearance = Appearance::basic(placed.clone(), placed.clone(), 2.0).into();
        let mut g = Node::group(NodeId(10), vec![Arc::new(inner), Arc::new(compound), sq(2, 40.0, Color::BLACK)]);
        own_fill(&mut g);
        let mut before = std::collections::HashMap::new();
        g.walk(&mut |c: &Node| {
            before.insert(c.id, c.geometric_bounds().unwrap());
        });
        g.appearance.effects.push(Effect { id: format!("warp.{style}"), params: serde_json::json!({"bend": 40.0}), visible: true });
        let art = evaluate_container(None, &g).unwrap();
        // The bounds after the warp of the group, the nested group and the compound path (the paths
        // a group's own fill paints carry the group's id).
        let mut after = std::collections::HashMap::new();
        art.walk(&mut |c: &Node| {
            if matches!(c.kind, NodeKind::Group { .. } | NodeKind::Compound { .. }) {
                after.entry(c.id).or_insert_with(|| c.geometric_bounds().unwrap());
            }
        });
        let mut checked = vec![];
        art.walk(&mut |c: &Node| {
            if ![NodeId(3), NodeId(5), NodeId(10)].contains(&c.id) {
                return;
            }
            for item in &c.appearance.items {
                let Paint::Gradient(gp) = item.paint() else { continue };
                let (from, to) = (before[&c.id], after[&c.id]);
                assert_ne!(from, to, "warp.{style} {:?}: the warp changes the bounds", c.id);
                let stroke = match item {
                    AppearanceItem::Stroke(s) => Some(s),
                    AppearanceItem::Fill(_) => None,
                };
                let (from, to) = match stroke {
                    Some(s) => (s.paint_bounds(from), s.paint_bounds(to)),
                    None => (from, to),
                };
                let got = gp.geom.unwrap();
                let (s, e) = (follow(geom.start, from, to), follow(geom.end, from, to));
                assert!(
                    got.start.distance(s) < 1e-6 && got.end.distance(e) < 1e-6,
                    "warp.{style} {:?} (stroke: {}): {got:?}, want {s:?} {e:?} ({from:?} to {to:?})",
                    c.id,
                    stroke.is_some()
                );
                checked.push((c.id, stroke.is_some()));
            }
        });
        checked.sort();
        checked.dedup();
        let want: Vec<_> = [NodeId(3), NodeId(5), NodeId(10)].into_iter().flat_map(|id| [(id, false), (id, true)]).collect();
        assert_eq!(checked, want, "warp.{style}");
    }
}

/// A group nested in a group with a Transform effect or Free Distort keeps its own placed gradient
/// on its members: the Transform's map moves it, and Free Distort moves and scales it from the
/// nested group's bounds before the effect to its bounds after it.
#[test]
fn a_nested_groups_own_gradient_follows_the_outer_groups_transform_and_free_distort() {
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let ramp = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    let geom = GradientGeom { start: (0.0, 5.0).into(), end: (10.0, 5.0).into(), aspect: 1.0, focal: None };
    let placed = Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..ramp }));
    let ends = |e: Effect| {
        let mut inner = Node::group(NodeId(5), vec![sq(1, 0.0, Color::BLACK)]);
        inner.appearance.items.push(AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(placed.clone())));
        let mut g = Node::group(NodeId(10), vec![Arc::new(inner), sq(2, 20.0, Color::BLACK)]);
        g.appearance.effects.push(e);
        let art = evaluate_container(None, &g).unwrap();
        match art.children().unwrap()[0].appearance.fill_paint() {
            Paint::Gradient(g) => g.geom.map(|g| (g.start, g.end)).unwrap(),
            p => panic!("a gradient: {p:?}"),
        }
    };
    let near = |a: Point, b: Point| a.distance(b) < 1e-6;
    let (s, e) = ends(Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 30}), visible: true });
    assert!(near(s, Point::new(30.0, 5.0)) && near(e, Point::new(40.0, 5.0)), "{s:?} {e:?}");
    let corners = serde_json::json!({"corners": [[1.0 / 3.0, 0.0], [4.0 / 3.0, 0.0], [1.0, 1.0], [0.0, 1.0]]});
    let (s, e) = ends(Effect { id: "distort.freeDistort".into(), params: corners, visible: true });
    assert!(near(s, Point::new(0.0, 5.0)) && near(e, Point::new(20.0, 5.0)), "{s:?} {e:?}");
}

/// The bounds of what `n` draws, as the renderer draws it: a group or layer with an appearance of
/// its own as the art [`evaluate_container`] makes of it, and each visible path and compound path
/// with the geometry effects still on it applied, then those of each visible fill and stroke that
/// has some.
fn drawn_bounds(n: &Node) -> Option<Rect> {
    if !n.visible {
        return None;
    }
    if let Some(m) = evaluate_container(None, n) {
        return drawn_bounds(&m);
    }
    if let Some(ch) = n.children()
        && !matches!(n.kind, NodeKind::Compound { .. })
    {
        return ch.iter().filter_map(|c| drawn_bounds(c)).reduce(|a, b| a.union(b));
    }
    let (path, _) = crate::reshape::leaf_geometry(n)?;
    let geometry = |fx: &[Effect]| -> Vec<Effect> { fx.iter().filter(|e| e.visible && crate::is_geometry(&e.id)).cloned().collect() };
    let apply = |fx: &[Effect], p: &PathData| crate::apply_geometry(&geometry(fx), p, p.bounds().unwrap());
    let g = apply(&n.appearance.effects, &path);
    let items: Vec<&AppearanceItem> = n.appearance.items.iter().filter(|i| draws(i) && !geometry(i.effects()).is_empty()).collect();
    if items.is_empty() {
        return g.bounds();
    }
    items.iter().filter_map(|i| apply(i.effects(), &g).bounds()).reduce(|a, b| a.union(b))
}

fn black() -> Appearance {
    Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)
}

/// A black 100 pt square from (100, 100).
fn square_at_100() -> Node {
    Node::path(NodeId(1), shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)), black())
}

fn effect(id: &str, params: serde_json::Value) -> Effect {
    Effect { id: id.into(), params, visible: true }
}

fn offset_10() -> Effect {
    effect("path.offsetPath", serde_json::json!({"offset": 10}))
}

fn scaled(s: f64) -> Effect {
    effect("distort.transform", serde_json::json!({"scaleH": s, "scaleV": s}))
}

fn with_effect(mut n: Node, e: Effect) -> Node {
    n.appearance.effects.push(e);
    n
}

/// The width that a group with `e` holding `member` draws at.
fn drawn_width(member: Node, e: Effect) -> f64 {
    let g = with_effect(Node::group(NodeId(10), vec![Arc::new(member)]), e);
    drawn_bounds(&g).unwrap().width()
}

/// A member's own Offset Path runs before its group's Transform: the square offset by 10 pt to
/// 120 pt, then scaled by half, is 60 pt wide (70 pt the other way round).
#[test]
fn a_members_own_offset_runs_before_its_groups_scale() {
    let w = drawn_width(with_effect(square_at_100(), offset_10()), scaled(50.0));
    assert!((w - 60.0).abs() < 1e-6, "{w}");
}

/// A member's own Transform runs before its group's Offset Path: the square scaled to 200 pt, then
/// offset by 10 pt, is 220 pt wide (240 pt the other way round).
#[test]
fn a_members_own_scale_runs_before_its_groups_offset() {
    let w = drawn_width(with_effect(square_at_100(), scaled(200.0)), offset_10());
    assert!((w - 220.0).abs() < 1e-6, "{w}");
}

/// A Transform on a stroke of no weight that draws through a Rasterize on white runs before the
/// group's Offset Path too, on a path and on a compound path: 220 pt wide (240 pt the other way
/// round). With a transparent Rasterize the stroke draws nothing, and only the group's Offset Path
/// reshapes the 100 pt square.
#[test]
fn a_members_weightless_stroke_that_draws_takes_its_own_scale_before_its_groups_offset() {
    let square = || shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0));
    for (background, width) in [("white", 220.0), ("transparent", 120.0)] {
        let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.0);
        ap.stroke_mut().unwrap().effects = vec![scaled(200.0), effect("rasterize", serde_json::json!({"background": background}))];
        let path = Node::path(NodeId(1), square(), ap.clone());
        let part = Arc::new(Node::path(NodeId(2), square(), Appearance::default()));
        let mut compound = Node::new(NodeId(1), NodeKind::Compound { children: vec![part], rule: FillRule::NonZero });
        compound.appearance = ap.into();
        for (what, member) in [("path", path), ("compound path", compound)] {
            let w = drawn_width(member, offset_10());
            assert!((w - width).abs() < 1e-6, "{what}, {background}: {w}");
        }
    }
}

/// A stroke of no weight that draws through a Rasterize on white is art below the fill over it.
/// With a transparent Rasterize it draws nothing, and no row has art below it.
#[test]
fn a_weightless_stroke_that_draws_is_art_below_the_fill_over_it() {
    for (background, first_over_art) in [("white", 1), ("transparent", 2)] {
        let mut stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.0);
        stroke.stroke_mut().unwrap().effects = vec![effect("rasterize", serde_json::json!({"background": background}))];
        let mut n = square_at_100();
        n.appearance.items = vec![stroke.items.pop().unwrap(), AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)))];
        assert_eq!(crate::over_art_without_frame(&n), first_over_art, "{background}");
    }
}

#[test]
fn taking_a_paths_rows_apart_keeps_unpainted_open_outlines_and_effect_only_strokes() {
    let mut fill = FillLayer::new(Paint::None);
    assert!(!makes_piece(&AppearanceItem::Fill(fill.clone())));
    fill.open = open_fills::OpenFill::Outline { colored: true };
    assert!(makes_piece(&AppearanceItem::Fill(fill)));

    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.0);
    let stroke = look.stroke_mut().unwrap();
    stroke.effects.push(effect("rasterize", serde_json::json!({"background": "white"})));
    // The stroke is above the fill.
    assert!(makes_piece(&look.items[1]));
    look.stroke_mut().unwrap().effects.clear();
    assert!(!makes_piece(&look.items[1]));
}

/// Only the last 16 visible Rasterize effects count, also beside an SVG filter that cannot be read:
/// neither a white Rasterize before those nor that filter makes a stroke of no weight draw. A white
/// Rasterize that clips to the outline of such a stroke leaves nothing either.
#[test]
fn a_white_rasterize_past_the_limit_beside_an_unreadable_filter_draws_nothing() {
    let limit = vectorcraft_doc::appearance::MAX_RASTERIZE;
    let white = |mask: bool| effect("rasterize", serde_json::json!({"background": "white", "clippingMask": mask}));
    let unreadable = effect(crate::SVG_FILTER, serde_json::json!({"xml": "not a filter"}));
    for (mask, after, draws) in [(false, limit - 1, true), (false, limit, false), (true, 0, false)] {
        let mut stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.0);
        let effects = &mut stroke.stroke_mut().unwrap().effects;
        effects.extend([white(mask), unreadable.clone()]);
        effects.extend(std::iter::repeat_n(effect("rasterize", serde_json::json!({})), after));
        let mut n = square_at_100();
        n.appearance.items = vec![stroke.items.pop().unwrap(), AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)))];
        assert_eq!(crate::draws(&n.appearance.items[0]), draws, "clipping {mask}, {after} after the white one");
        assert_eq!(crate::over_art_without_frame(&n), if draws { 1 } else { 2 }, "clipping {mask}, {after} after the white one");
    }
}

/// A member inside a plain group inside the group takes its own effects first too.
#[test]
fn a_member_of_a_plain_nested_group_takes_its_own_effects_first() {
    let w = drawn_width(Node::group(NodeId(5), vec![Arc::new(with_effect(square_at_100(), offset_10()))]), scaled(50.0));
    assert!((w - 60.0).abs() < 1e-6, "{w}");
}

/// A nested group's own geometry effects run before the outer group's.
#[test]
fn a_nested_groups_own_effects_run_before_its_groups() {
    let w = drawn_width(with_effect(Node::group(NodeId(5), vec![Arc::new(square_at_100())]), offset_10()), scaled(50.0));
    assert!((w - 60.0).abs() < 1e-6, "{w}");
}

/// A blend with three black 100 pt squares, 300 pt wide in all.
fn blend_of_squares() -> Node {
    let key = |id, x| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 100.0, x + 100.0, 200.0)), black()));
    let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(1), ..Default::default() };
    Node::new(NodeId(20), NodeKind::Blend { children: vec![key(21, 100.0), key(22, 300.0)], spec: Box::new(spec) })
}

/// A live member's own Offset Path runs before its group's Transform: a blend 300 pt wide, offset
/// by 10 pt to 320 pt, then scaled by half, is 160 pt wide. The blend, envelope and repeat each
/// draw as a plain group of their art with the same effect does.
#[test]
fn a_live_members_own_effects_run_before_its_groups() {
    let w = drawn_width(with_effect(blend_of_squares(), offset_10()), scaled(50.0));
    assert!((w - 160.0).abs() < 1e-6, "{w}");
    let envelope = NodeKind::Envelope {
        content: vec![Arc::new(square_at_100())],
        kind: Box::new(vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
        frame: Box::new(craft_geom::Affine::IDENTITY),
        options: Default::default(),
        fidelity: 0.0,
        editing: false,
    };
    let repeat = NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(square_at_100())], 10.0, 10.0));
    let live = [("blend", blend_of_squares()), ("envelope", Node::new(NodeId(20), envelope)), ("repeat", Node::new(NodeId(20), repeat))];
    for (what, member) in live {
        let art = crate::expand_live(None, &member).into_iter().map(Arc::new).collect();
        let expected = drawn_width(with_effect(Node::group(NodeId(20), art), offset_10()), scaled(50.0));
        let without = drawn_width(member.clone(), scaled(50.0));
        assert!((expected - without).abs() > 5.0, "{what}: the effect shows, {expected} and {without}");
        let w = drawn_width(with_effect(member, offset_10()), scaled(50.0));
        assert!((w - expected).abs() < 1e-6, "{what}: {w}, not {expected}");
    }
}

/// The effects of the objects a live object shows run before its own: a 100 pt square with Offset
/// Path 10 in a repeat scaled by half is 60 pt wide, and a 300 pt blend of such squares 160 pt, as
/// each is on the page, in a group and baked. The light of an object in it is rounded once.
#[test]
fn the_effects_inside_a_live_object_run_before_its_own() {
    let one_cell = |n: Node| {
        let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(n)], 0.0, 0.0);
        if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
            (*rows, *cols) = (1, 1);
        }
        Node::new(NodeId(20), NodeKind::Repeat(grid))
    };
    let mut blend = blend_of_squares();
    for key in blend.children_mut().unwrap() {
        Arc::make_mut(key).appearance.effects.push(offset_10());
    }
    let cases = [
        ("repeat", one_cell(with_effect(square_at_100(), offset_10())), 60.0),
        ("repeat without effects inside", one_cell(square_at_100()), 50.0),
        ("blend", blend, 160.0),
    ];
    for (what, live, expected) in cases {
        let live = with_effect(live, scaled(50.0));
        let near = |w: f64| (w - expected).abs() < 1e-6;
        let w = drawn_bounds(&crate::reshape(None, &live, None).unwrap()).unwrap().width();
        assert!(near(w), "{what} on the page: {w}");
        let w = drawn_width(live.clone(), effect("distort.transform", serde_json::json!({"moveH": 50})));
        assert!(near(w), "{what} in a group: {w}");
        let mut d = Document::new(800.0, 800.0);
        let layer = d.layers[0].id;
        d.raise_next_id(10_000);
        d.insert(Some(layer), 0, live).unwrap();
        let baked = crate::bake_document(&d).unwrap();
        let w = baked.node(NodeId(20)).unwrap().geometric_bounds().unwrap().width();
        assert!(near(w), "{what} baked: {w}");
    }
    let turned = || effect("distort.transform", serde_json::json!({"rotate": 30}));
    let lit = with_effect(square_at_100(), effect("artistic.roughPastels", serde_json::json!({"lightDirection": "top"})));
    let repeat = with_effect(one_cell(with_effect(lit, turned())), turned());
    assert_eq!(pastel_lights(&crate::reshape(None, &repeat, None).unwrap()), ["topLeft"]);
}

/// A live object inside a live member takes its own effects first as well.
#[test]
fn a_live_object_in_a_live_member_takes_its_own_effects_first() {
    let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(with_effect(blend_of_squares(), offset_10()))], 0.0, 0.0);
    if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
        (*rows, *cols) = (1, 1);
    }
    let w = drawn_width(Node::new(NodeId(30), NodeKind::Repeat(grid)), scaled(50.0));
    assert!((w - 160.0).abs() < 1e-6, "{w}");
}

/// A live member keeps its raster effects and transparency on its art, and one with a 3D effect
/// all its effects in order, as a nested group does.
#[test]
fn a_live_member_keeps_its_raster_and_3d_effects() {
    let ids = |n: &Node| n.appearance.effects.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
    let shadow = || effect("stylize.dropShadow", serde_json::json!({}));
    let solid = || effect(crate::solids::EXTRUDE, serde_json::json!({}));
    let cases = [
        (vec![shadow()], vec!["stylize.dropShadow"]),
        (vec![offset_10(), shadow()], vec!["stylize.dropShadow"]),
        (vec![solid(), scaled(50.0)], vec![crate::solids::EXTRUDE, "distort.transform"]),
    ];
    for (own, kept) in cases {
        let mut member = own.into_iter().fold(blend_of_squares(), with_effect);
        member.opacity = 0.5;
        let g = with_effect(Node::group(NodeId(10), vec![Arc::new(member)]), effect("distort.transform", serde_json::json!({"moveH": 50})));
        let art = evaluate_container(None, &g).unwrap();
        let member = &art.children().unwrap()[0];
        assert!(matches!(member.kind, NodeKind::Group { .. }) && member.id == NodeId(20), "{:?} {:?}", member.id, member.kind);
        assert_eq!(ids(member), kept);
        assert_eq!(member.opacity, 0.5);
    }
}

/// Live art in a member's linked mask, at the root of the mask or in a group, takes its own effects
/// before the group's effects reshape the mask with the member.
#[test]
fn a_live_object_in_a_members_mask_takes_its_own_effects_first() {
    let own = || with_effect(blend_of_squares(), offset_10());
    for (what, mask) in [("root", own()), ("in a group", Node::group(NodeId(30), vec![Arc::new(own())]))] {
        let g = with_effect(Node::group(NodeId(10), vec![Arc::new(masked_by(square_at_100(), mask, true))]), scaled(50.0));
        let art = evaluate_container(None, &g).unwrap();
        let member = &art.children().unwrap()[0];
        let w = member.extras().mask.as_deref().unwrap().art.geometric_bounds().unwrap().width();
        assert!((w - 160.0).abs() < 1e-6, "{what}: {w}");
    }
}

/// A symbol whose art holds a blend with effects of its own that shows the symbol again ends at that
/// instance: only the blend's other key draws, with the blend's Offset Path.
#[test]
fn a_symbol_that_holds_itself_in_a_live_object_with_effects_ends() {
    let instance = |id| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "S".into(), xf: craft_geom::Affine::IDENTITY });
    let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(0), ..Default::default() };
    let blend = Node::new(NodeId(20), NodeKind::Blend { children: vec![Arc::new(square_at_100()), Arc::new(instance(21))], spec: Box::new(spec) });
    let art = Node::group(NodeId(19), vec![Arc::new(with_effect(blend, offset_10()))]);
    let mut d = Document::new(800.0, 800.0);
    d.symbols.push(vectorcraft_doc::Symbol { name: "S".into(), dynamic: false, art: Arc::new(art.clone()) });
    let hook = |n: &Node| matches!(n.kind, NodeKind::SymbolInstance { .. }).then(|| art.clone());
    let leaves = member_leaves(Some(&d), &instance(5), Some(&hook));
    assert_eq!(leaves.len(), 1);
    let w = drawn_bounds(&leaves[0]).unwrap().width();
    assert!((w - 120.0).abs() < 1e-6, "{w}");
}

/// Outside symbol art, a live object with effects of its own that shows a symbol holding itself
/// draws the symbol's art as often as one without effects does.
#[test]
fn a_live_object_with_effects_draws_a_symbol_that_holds_itself_as_often_as_without() {
    let instance = |id| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "S".into(), xf: craft_geom::Affine::IDENTITY });
    let art = Node::group(NodeId(19), vec![Arc::new(square_at_100()), Arc::new(instance(18))]);
    let mut d = Document::new(800.0, 800.0);
    d.symbols.push(vectorcraft_doc::Symbol { name: "S".into(), dynamic: false, art: Arc::new(art.clone()) });
    let hook = |n: &Node| matches!(n.kind, NodeKind::SymbolInstance { .. }).then(|| art.clone());
    let drawn = |own: Option<Effect>| {
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(0), ..Default::default() };
        let kind = NodeKind::Blend { children: vec![Arc::new(square_at_100()), Arc::new(instance(21))], spec: Box::new(spec) };
        let blend = own.into_iter().fold(Node::new(NodeId(20), kind), with_effect);
        let g = with_effect(Node::group(NodeId(10), vec![Arc::new(blend)]), effect("distort.transform", serde_json::json!({"moveH": 50})));
        member_leaves(Some(&d), &g, Some(&hook)).len()
    };
    let plain = drawn(None);
    assert!(plain >= 2, "the square and the symbol's art: {plain}");
    assert_eq!(drawn(Some(offset_10())), plain);
}

/// A live member's light direction is rounded once for its own rotation and those of every group
/// and live object around it, as that of a plain group in its place is.
#[test]
fn a_live_members_light_is_rounded_for_the_nested_objects_around_it() {
    let turned = || effect("distort.transform", serde_json::json!({"rotate": 30}));
    let lit = |n: Node| with_effect(with_effect(n, effect("artistic.roughPastels", serde_json::json!({"lightDirection": "top"}))), turned());
    let in_group = |n: Node| with_effect(Node::group(NodeId(9), vec![Arc::new(n)]), turned());
    let in_repeat = |n: Node| {
        let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(n)], 0.0, 0.0);
        if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
            (*rows, *cols) = (1, 1);
        }
        with_effect(Node::new(NodeId(9), NodeKind::Repeat(grid)), turned())
    };
    let light = |n: Node| {
        let g = with_effect(Node::group(NodeId(10), vec![Arc::new(n)]), offset_10());
        let mut found = vec![];
        evaluate_container(None, &g).unwrap().walk(&mut |n| {
            for e in n.appearance.effects.iter().filter(|e| e.id == "artistic.roughPastels") {
                found.push(e.params["lightDirection"].clone());
            }
        });
        found
    };
    let plain = light(in_group(lit(Node::group(NodeId(20), vec![Arc::new(square_at_100())]))));
    assert_eq!(plain, ["topLeft"], "60° counterclockwise from the top");
    assert_eq!(light(in_group(lit(blend_of_squares()))), plain, "in a group");
    assert_eq!(light(in_repeat(lit(blend_of_squares()))), plain, "in a repeat");
}

/// The light direction of type in a repeat is rounded once for its own rotation and the repeat's, as
/// that of type in a plain group in the repeat's place is.
#[test]
fn the_light_of_type_in_a_live_member_is_rounded_for_the_members_transform() {
    if skip_without_craft_fonts() {
        return;
    }
    let turned = || effect("distort.transform", serde_json::json!({"rotate": 30}));
    let text = || {
        let style = CharStyle { size: 24.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
        let text = Node::new(NodeId(3), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 60.0), "Type", style))));
        let lit = effect("artistic.roughPastels", serde_json::json!({"lightDirection": "top"}));
        Arc::new(with_effect(with_effect(text, lit), turned()))
    };
    let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![text()], 0.0, 0.0);
    if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
        (*rows, *cols) = (1, 1);
    }
    let light = |n: Node| {
        let g = with_effect(Node::group(NodeId(10), vec![Arc::new(with_effect(n, turned()))]), offset_10());
        let mut found = vec![];
        evaluate_container(None, &g).unwrap().walk(&mut |n| {
            for e in n.appearance.effects.iter().filter(|e| e.id == "artistic.roughPastels") {
                found.push(e.params["lightDirection"].clone());
            }
        });
        found
    };
    let plain = light(Node::group(NodeId(20), vec![text()]));
    assert_eq!(plain, ["topLeft"], "60° counterclockwise from the top");
    assert_eq!(light(Node::new(NodeId(20), NodeKind::Repeat(grid))), plain);
}

/// The light directions of the Rough Pastels effects in `n`.
fn pastel_lights(n: &Node) -> Vec<serde_json::Value> {
    let mut found = vec![];
    n.walk(&mut |n| {
        for e in n.appearance.effects.iter().filter(|e| e.id == "artistic.roughPastels") {
            found.push(e.params["lightDirection"].clone());
        }
    });
    found
}

/// Two turns of 30° that a member's light goes through are rounded once, to Top Left, in the art of
/// a symbol instance and in the art a Pathfinder operation takes from a group or an instance, and
/// also when one group makes both turns.
#[test]
fn a_members_light_is_rounded_once_for_two_turns() {
    let turned = || effect("distort.transform", serde_json::json!({"rotate": 30}));
    let lit = || with_effect(square_at_100(), effect("artistic.roughPastels", serde_json::json!({"lightDirection": "top"})));
    let art = Node::group(NodeId(20), vec![Arc::new(with_effect(lit(), turned()))]);
    let instance = with_effect(Node::new(NodeId(6), NodeKind::SymbolInstance { symbol: "s".into(), xf: craft_geom::Affine::IDENTITY }), turned());
    let drawn = crate::reshape(None, &instance, Some(&art)).unwrap();
    assert_eq!(pastel_lights(&drawn), ["topLeft"], "a symbol instance");
    let group = with_effect(art.clone(), turned());
    assert_eq!(pastel_lights(&shape_art(None, &group, None).unwrap()), ["topLeft"], "the shape of a group");
    let hook = move |_: &Node| Some(art.clone());
    assert_eq!(pastel_lights(&shape_art(None, &instance, Some(&hook)).unwrap()), ["topLeft"], "the shape of an instance");
    let twice = with_effect(with_effect(Node::group(NodeId(21), vec![Arc::new(lit())]), turned()), turned());
    assert_eq!(pastel_lights(&evaluate_container(None, &twice).unwrap()), ["topLeft"], "one group");
}

/// The light of what a distorted Repeater copies is rounded once for the turn of the boundary's
/// effects and that of the Repeater's own.
#[test]
fn the_light_in_a_distorted_repeater_is_rounded_once() {
    let turned = || effect("distort.transform", serde_json::json!({"rotate": 30}));
    let square = |id, side| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, side, side)), Appearance::default_art());
    let lit = with_effect(square(31, 10.0), effect("artistic.roughPastels", serde_json::json!({"lightDirection": "top"})));
    let mut spec = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(lit)], Arc::new(square(32, 100.0)));
    let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    grid.distorted = true;
    grid.boundary_distortion = Some(Box::new(vectorcraft_doc::repeater::BoundaryDistortion { outline: None, effects: vec![turned()] }));
    let repeater = with_effect(Node::new(NodeId(30), NodeKind::Repeat(spec)), turned());
    let lights = pastel_lights(&crate::reshape(None, &repeater, None).unwrap());
    assert!(!lights.is_empty());
    assert!(lights.iter().all(|light| light == "topLeft"), "{lights:?}");
}

/// A placed document 300 pt wide whose file, read already, shows the 100 pt square.
fn placed_square(key: &str) -> NodeKind {
    let placed = vectorcraft_doc::PlacedDocument {
        link: vectorcraft_doc::LinkInfo::new(format!("/art/{key}.vectorcraft")),
        key: key.into(),
        bounding: false,
        page_box: Default::default(),
        width: 300.0,
        height: 300.0,
        xf: craft_geom::Affine::IDENTITY,
        placement: Default::default(),
    };
    let file = (Document::new(0.0, 0.0), Node::group(NodeId(0), vec![Arc::new(square_at_100())]), Rect::new(0.0, 0.0, 300.0, 300.0));
    vectorcraft_doc::placed_document::prime(&placed, Default::default(), file);
    NodeKind::PlacedDocument(Box::new(placed))
}

/// Outline mode shows a placed document as its crossed box, which draws flat with a 3D effect, so
/// that box in a group is without the effect.
#[test]
fn a_3d_effect_on_a_live_member_that_draws_flat_is_left_out() {
    let member = with_effect(Node::new(NodeId(20), placed_square("flat-member")), effect(crate::solids::EXTRUDE, serde_json::json!({})));
    let g = with_effect(Node::group(NodeId(10), vec![Arc::new(member)]), effect("distort.transform", serde_json::json!({"moveH": 50})));
    let _crossed = vectorcraft_doc::placed_document::Crossed::set(true);
    let art = evaluate_container(None, &g).unwrap();
    let member = &art.children().unwrap()[0];
    assert!(member.appearance.effects.is_empty(), "{:?}", member.appearance.effects);
    let w = member.geometric_bounds().unwrap().width();
    assert!((w - 300.0).abs() < 0.1, "{w}");
}

/// An envelope, a repeat, a gradient mesh, an Intertwine or a placed document in a group keeps its 3D
/// effect, with its other effects in their order, on the group of its art, as a blend does.
#[test]
fn live_objects_in_a_group_keep_their_3d_effects() {
    let solid = || effect(crate::solids::EXTRUDE, serde_json::json!({}));
    let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(square_at_100())], 0.0, 0.0);
    if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
        (*rows, *cols) = (1, 1);
    }
    let warp = vectorcraft_doc::live::EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
    let envelope = NodeKind::Envelope {
        content: vec![Arc::new(square_at_100())],
        kind: Box::new(warp),
        frame: Box::new(craft_geom::Affine::IDENTITY),
        options: Default::default(),
        fidelity: 0.0,
        editing: false,
    };
    let square = shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0));
    let mesh = vectorcraft_doc::live::GradientMesh::for_path(&square, 1, 1, Color::BLACK, vectorcraft_doc::live::MeshAppearance::Flat, 0.0).unwrap();
    let woven = NodeKind::Intertwine { children: vec![Arc::new(square_at_100())] };
    let kinds = [
        ("repeat", NodeKind::Repeat(grid)),
        ("envelope", envelope),
        ("gradient mesh", NodeKind::Mesh(mesh)),
        ("Intertwine", woven),
        ("placed document", placed_square("solid-member-of-a-group")),
    ];
    for (what, kind) in kinds {
        for own in [vec![solid()], vec![solid(), scaled(50.0)], vec![scaled(50.0), solid()]] {
            let expected: Vec<String> = own.iter().map(|e| e.id.clone()).collect();
            let member = own.into_iter().fold(Node::new(NodeId(20), kind.clone()), with_effect);
            let g = with_effect(Node::group(NodeId(10), vec![Arc::new(member)]), effect("distort.transform", serde_json::json!({"moveH": 50})));
            let art = evaluate_container(None, &g).unwrap();
            let member = &art.children().unwrap()[0];
            assert!(matches!(member.kind, NodeKind::Group { .. }), "{what}: {:?}", member.kind);
            let kept: Vec<String> = member.appearance.effects.iter().map(|e| e.id.clone()).collect();
            assert_eq!(kept, expected, "{what}");
        }
    }
}

/// In a group with a geometry effect, the solids of a live object with a 3D effect never knock each
/// other out, as they do not outside the group. Without a visible 3D effect the steps of a blend
/// knock each other out as its Knockout Group says, and the copies of a repeat never do.
#[test]
fn the_solids_of_a_live_member_never_knock_each_other_out() {
    use vectorcraft_doc::Knockout;
    let mut blend = blend_of_squares();
    for key in blend.children_mut().unwrap() {
        Arc::make_mut(key).opacity = 0.5;
    }
    let repeat = Node::new(NodeId(20), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(square_at_100())], 10.0, 10.0)));
    for (what, live, flat) in [("blend", blend, Knockout::On), ("repeat", repeat, Knockout::Off)] {
        for (visible, want) in [(true, Knockout::Off), (false, flat)] {
            let mut solid = effect(crate::solids::EXTRUDE, serde_json::json!({}));
            solid.visible = visible;
            // A visible effect, so that the object's art is made with its effects either way.
            let mut member = with_effect(with_effect(live.clone(), solid), effect("stylize.dropShadow", serde_json::json!({})));
            member.knockout = Knockout::On;
            let g = with_effect(Node::group(NodeId(10), vec![Arc::new(member)]), effect("distort.transform", serde_json::json!({"moveH": 50})));
            let art = evaluate_container(None, &g).unwrap();
            assert_eq!(art.children().unwrap()[0].knockout, want, "{what}, 3D effect visible: {visible}");
        }
    }
}

/// In a group with a geometry effect, a blend whose 3D effect builds nothing, as a key holds an image,
/// draws its flat steps with its own Knockout Group, as it does outside the group.
#[test]
fn a_live_member_whose_3d_effect_builds_nothing_keeps_its_knockout_group() {
    use vectorcraft_doc::Knockout;
    let picture = vectorcraft_doc::ImageObject {
        key: "k".into(),
        width: 10,
        height: 10,
        xf: craft_geom::Affine::IDENTITY,
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let picture = Node::new(NodeId(41), NodeKind::Image(Box::new(picture)));
    let mut blend = blend_of_squares();
    for (key, with_picture) in blend.children_mut().unwrap().iter_mut().zip([true, false]) {
        let key = Arc::make_mut(key);
        key.opacity = 0.5;
        if with_picture {
            *key = Node::group(NodeId(40), vec![Arc::new(key.clone()), Arc::new(picture.clone())]);
        }
    }
    let blend = with_effect(blend, effect(crate::solids::EXTRUDE, serde_json::json!({})));
    for set in [Knockout::On, Knockout::Neutral, Knockout::Off] {
        let member = Node { knockout: set, ..blend.clone() };
        let g = with_effect(Node::group(NodeId(10), vec![Arc::new(member)]), effect("distort.transform", serde_json::json!({"moveH": 50})));
        let art = evaluate_container(None, &g).unwrap();
        assert_eq!(art.children().unwrap()[0].knockout, set);
    }
}

/// An envelope or a repeat without effects of its own never knocks out its parts in the art made of
/// what is around it: a group with a geometry effect, or another repeat with a raster effect.
#[test]
fn a_live_member_without_effects_never_knocks_itself_out() {
    use vectorcraft_doc::{Knockout, RepeatSpec};
    let warp = vectorcraft_doc::live::EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
    let envelope = NodeKind::Envelope {
        content: vec![Arc::new(square_at_100())],
        kind: Box::new(warp),
        frame: Box::new(craft_geom::Affine::IDENTITY),
        options: Default::default(),
        fidelity: 0.0,
        editing: false,
    };
    let repeat = NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(square_at_100())], 10.0, 10.0));
    for (what, kind) in [("envelope", envelope), ("repeat", repeat)] {
        for (own, around) in [(Knockout::On, Knockout::Off), (Knockout::Neutral, Knockout::On)] {
            let member = Arc::new(Node { knockout: own, ..Node::new(NodeId(20), kind.clone()) });
            let moved = effect("distort.transform", serde_json::json!({"moveH": 50}));
            let g = with_effect(Node { knockout: around, ..Node::group(NodeId(10), vec![member]) }, moved);
            let art = evaluate_container(None, &g).unwrap();
            assert_eq!(art.knockout, around, "{what}: the group keeps its setting");
            let drawn = &art.children().unwrap()[0];
            assert!(matches!(drawn.kind, NodeKind::Group { .. }), "{what}: {:?}", drawn.kind);
            assert_eq!(drawn.knockout, Knockout::Off, "{what} with {own:?} in a group with {around:?}");
        }
        let member = Arc::new(Node { knockout: Knockout::On, ..Node::new(NodeId(20), kind) });
        let outer = Node::new(NodeId(30), NodeKind::Repeat(RepeatSpec::grid(vec![member], 10.0, 10.0)));
        let outer = with_effect(outer, effect("stylize.dropShadow", serde_json::json!({})));
        let art = crate::outline_art(None, &outer, None).unwrap();
        let copies = art.children().unwrap();
        assert!(!copies.is_empty(), "{what}: the outer repeat has copies");
        for copy in copies {
            // A copy is a group of the art it places.
            let drawn = &copy.children().unwrap()[0];
            assert!(matches!(drawn.kind, NodeKind::Group { .. }), "{what}: {:?}", drawn.kind);
            assert_eq!(drawn.knockout, Knockout::Off, "{what} in a repeat with a shadow");
        }
    }
}

/// The solids of a live object in a group with a geometry effect show through each other whatever
/// the Knockout Group of the object, as on the object alone. So do the parts of an envelope or a
/// repeat without a 3D effect.
#[test]
fn a_live_members_solids_never_knock_each_other_out() {
    use vectorcraft_doc::Knockout;
    let grid = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(square_at_100())], -50.0, -50.0);
    let envelope = NodeKind::Envelope {
        content: vec![Arc::new(square_at_100())],
        kind: Box::new(vectorcraft_doc::live::EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
        frame: Box::new(craft_geom::Affine::IDENTITY),
        options: Default::default(),
        fidelity: 0.0,
        editing: false,
    };
    let mut front = square_at_100();
    front.opacity = 0.5;
    let blend = NodeKind::Blend { children: vec![Arc::new(square_at_100()), Arc::new(front)], spec: Default::default() };
    let knockout = |kind: &NodeKind, own: Effect, set: Knockout| {
        let mut member = with_effect(Node::new(NodeId(20), kind.clone()), own);
        member.knockout = set;
        let g = with_effect(Node::group(NodeId(10), vec![Arc::new(member)]), effect("distort.transform", serde_json::json!({"moveH": 50})));
        evaluate_container(None, &g).unwrap().children().unwrap()[0].knockout
    };
    let square = shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0));
    let mesh = vectorcraft_doc::live::GradientMesh::for_path(&square, 1, 1, Color::BLACK, vectorcraft_doc::live::MeshAppearance::Flat, 0.0).unwrap();
    let woven = NodeKind::Intertwine { children: vec![Arc::new(square_at_100())] };
    let kinds = [
        ("repeat", NodeKind::Repeat(grid)),
        ("envelope", envelope),
        ("blend", blend),
        ("gradient mesh", NodeKind::Mesh(mesh)),
        ("Intertwine", woven),
    ];
    for (what, kind) in kinds {
        for id in [crate::solids::EXTRUDE, crate::REVOLVE] {
            for set in [Knockout::On, Knockout::Neutral] {
                assert_eq!(knockout(&kind, effect(id, serde_json::json!({})), set), Knockout::Off, "{id} on the {what}, {set:?}");
            }
        }
        if what != "blend" {
            assert_eq!(knockout(&kind, scaled(50.0), Knockout::On), Knockout::Off, "{what}");
        }
    }
}

/// A nested group's Pathfinder effect runs before the outer group's geometry effects: the back
/// square minus the front one is 50 pt wide, and offset by 10 pt it is 70 pt (offsetting the
/// squares first leaves 50 pt).
#[test]
fn a_nested_groups_pathfinder_runs_before_its_groups_effects() {
    let back = square_at_100();
    let front = Node::path(NodeId(2), shapes::rectangle(Rect::new(150.0, 100.0, 250.0, 200.0)), black());
    let nested = with_effect(Node::group(NodeId(5), vec![Arc::new(back), Arc::new(front)]), effect("pathfinder.subtract", serde_json::json!({})));
    let w = drawn_width(nested, offset_10());
    assert!((w - 70.0).abs() < 1e-6, "{w}");
}

/// The geometry effects of a member's own fill run before its group's: 60 pt, as for the
/// member's own effect.
#[test]
fn a_members_fill_effects_run_before_its_groups() {
    let mut member = square_at_100();
    member.appearance.items[0].effects_mut().push(offset_10());
    let w = drawn_width(member, scaled(50.0));
    assert!((w - 60.0).abs() < 1e-6, "{w}");
}

/// A member whose fills have geometry effects stays one element of a knockout group: its fills do
/// not knock each other out.
#[test]
fn a_member_drawn_as_its_fills_stays_one_knockout_element() {
    let mut member = square_at_100();
    member.appearance.items.push(AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)))));
    member.appearance.items[0].effects_mut().push(offset_10());
    let mut g = with_effect(Node::group(NodeId(10), vec![Arc::new(member)]), scaled(50.0));
    g.knockout = vectorcraft_doc::Knockout::On;
    let art = evaluate_container(None, &g).unwrap();
    let elements = Node::knockout_elements(art.children().unwrap());
    assert_eq!(elements.len(), 1, "{:?}", elements.iter().map(|e| (e.id, &e.kind)).collect::<Vec<_>>());
}

/// The art a Pathfinder operation or compound shape takes from a group with geometry effects has
/// the members' own effects applied first, as the canvas draws it.
#[test]
fn shape_art_of_a_group_applies_its_members_effects_first() {
    let g = with_effect(Node::group(NodeId(10), vec![Arc::new(with_effect(square_at_100(), offset_10()))]), scaled(50.0));
    let art = shape_art(None, &g, None).unwrap();
    let w = drawn_bounds(&art).unwrap().width();
    assert!((w - 60.0).abs() < 1e-6, "{w}");
    let leaves = member_leaves(None, &g, None);
    let w = leaves.iter().filter_map(drawn_bounds).reduce(|a, b| a.union(b)).unwrap().width();
    assert!((w - 60.0).abs() < 1e-6, "leaves: {w}");
}

/// A symbol instance's own geometry effects run after those of its symbol's members, as the canvas
/// draws it and in the art a Pathfinder operation takes from it.
#[test]
fn a_symbol_instances_effects_run_after_its_symbols_members_own() {
    let art = Node::group(NodeId(20), vec![Arc::new(with_effect(square_at_100(), offset_10()))]);
    let instance = with_effect(Node::new(NodeId(6), NodeKind::SymbolInstance { symbol: "s".into(), xf: craft_geom::Affine::IDENTITY }), scaled(50.0));
    let drawn = crate::reshape(None, &instance, Some(&art)).unwrap();
    let w = drawn_bounds(&drawn).unwrap().width();
    assert!((w - 60.0).abs() < 1e-6, "drawn: {w}");
    let hook = move |_: &Node| Some(art.clone());
    let w = drawn_bounds(&shape_art(None, &instance, Some(&hook)).unwrap()).unwrap().width();
    assert!((w - 60.0).abs() < 1e-6, "shape art: {w}");
}

/// Export bakes the group as the canvas draws it.
#[test]
fn a_baked_group_applies_its_members_effects_first() {
    let mut d = Document::new(800.0, 800.0);
    let layer = d.layers[0].id;
    let g = with_effect(Node::group(NodeId(10), vec![Arc::new(with_effect(square_at_100(), offset_10()))]), scaled(50.0));
    d.raise_next_id(10_000);
    d.insert(Some(layer), 0, g).unwrap();
    let baked = crate::bake_document(&d).unwrap();
    let w = baked.node(NodeId(10)).unwrap().geometric_bounds().unwrap().width();
    assert!((w - 60.0).abs() < 1e-6, "{w}");
}

/// Export bakes a live member's own effects as the canvas draws them.
#[test]
fn a_baked_group_applies_its_live_members_effects_first() {
    let mut d = Document::new(800.0, 800.0);
    let layer = d.layers[0].id;
    let g = with_effect(Node::group(NodeId(10), vec![Arc::new(with_effect(blend_of_squares(), offset_10()))]), scaled(50.0));
    d.raise_next_id(10_000);
    d.insert(Some(layer), 0, g).unwrap();
    let baked = crate::bake_document(&d).unwrap();
    let w = baked.node(NodeId(10)).unwrap().geometric_bounds().unwrap().width();
    assert!((w - 160.0).abs() < 1e-6, "{w}");
}

/// A group whose Transform effect only moves and copies keeps its type when baked; a nested
/// group's own Transform still runs before the copies: the nested square scaled by half to 50 pt
/// and copied 200 pt to the right spans 250 pt (copying first, then scaling both copies about
/// their middle, spans 150 pt).
#[test]
fn a_baked_group_that_keeps_its_type_applies_its_members_effects_first() {
    if skip_without_craft_fonts() {
        return;
    }
    let style = CharStyle { size: 24.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let text = Node::new(NodeId(3), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 60.0), "Type", style))));
    let nested = with_effect(Node::group(NodeId(5), vec![Arc::new(square_at_100())]), scaled(50.0));
    let g = with_effect(
        Node::group(NodeId(10), vec![Arc::new(text), Arc::new(nested)]),
        effect("distort.transform", serde_json::json!({"moveH": 200, "copies": 1})),
    );
    let mut d = Document::new(800.0, 800.0);
    let layer = d.layers[0].id;
    d.raise_next_id(10_000);
    d.insert(Some(layer), 0, g).unwrap();
    let baked = crate::bake_document(&d).unwrap();
    let mut text = 0;
    baked.walk(|n| text += usize::from(matches!(n.kind, NodeKind::Text(_))));
    assert_eq!(text, 2, "the type stays type, copied");
    let w = baked.node(NodeId(5)).unwrap().geometric_bounds().unwrap().width();
    assert!((w - 250.0).abs() < 1e-6, "{w}");
}

/// Type in a live object with only raster effects stays type when a group that only moves is baked.
#[test]
fn a_baked_group_keeps_the_type_of_a_live_member_with_raster_effects() {
    if skip_without_craft_fonts() {
        return;
    }
    let style = CharStyle { size: 24.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let text = Node::new(NodeId(3), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 60.0), "Type", style))));
    let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(text)], 0.0, 0.0);
    if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
        (*rows, *cols) = (1, 1);
    }
    let member = with_effect(Node::new(NodeId(20), NodeKind::Repeat(grid)), effect("stylize.dropShadow", serde_json::json!({})));
    let g = with_effect(Node::group(NodeId(10), vec![Arc::new(member)]), effect("distort.transform", serde_json::json!({"moveH": 200})));
    let mut d = Document::new(800.0, 800.0);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, g).unwrap();
    let baked = crate::bake_document(&d).unwrap();
    let (mut text, mut shadows) = (0, 0);
    baked.walk(|n| {
        text += usize::from(matches!(n.kind, NodeKind::Text(_)));
        shadows += n.appearance.effects.iter().filter(|e| e.id == "stylize.dropShadow").count();
    });
    assert_eq!((text, shadows), (1, 1), "the type stays type, with the shadow on the repeat's art");
}

/// A clip group's clipping path and the clipped members take their own effects first.
#[test]
fn a_clipping_path_takes_its_own_effects_before_a_groups_effects() {
    let mut clip = with_effect(square_at_100(), offset_10());
    clip.id = NodeId(2);
    if let NodeKind::Path { clipping, .. } = &mut clip.kind {
        *clipping = true;
    }
    let clipped =
        Node::new(NodeId(5), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(with_effect(square_at_100(), offset_10()))], clip: true });
    let g = with_effect(Node::group(NodeId(10), vec![Arc::new(clipped)]), scaled(50.0));
    let art = evaluate_container(None, &g).unwrap();
    let clip_group = art.children().unwrap()[0].clone();
    let ch = clip_group.children().unwrap();
    assert!(matches!(ch[0].kind, NodeKind::Path { clipping: true, .. }), "{:?}", ch[0].kind);
    assert!(crate::reshape::geometry_effects(&ch[0]).is_empty(), "the clipping path's Offset Path is applied");
    let w = ch[0].geometric_bounds().unwrap().width();
    assert!((w - 60.0).abs() < 0.5, "grown by 10 on each side, then scaled to 50 %: {w}");
    assert!(matches!(ch[1].kind, NodeKind::Group { .. }) && crate::reshape::geometry_effects(&ch[1]).is_empty(), "the member is drawn as its art");
}

/// Without a document, a member with a 3D effect keeps its own effects on it: its later geometry
/// effects apply to its 3D art.
#[test]
fn members_with_3d_effects_keep_their_own_effects() {
    let mut solid = with_effect(square_at_100(), effect(crate::solids::EXTRUDE, serde_json::json!({})));
    solid.appearance.effects.push(scaled(50.0));
    let moved = effect("distort.transform", serde_json::json!({"moveH": 50, "strokes": true}));
    let g = with_effect(Node::group(NodeId(10), vec![Arc::new(solid)]), moved);
    let art = evaluate_container(None, &g).unwrap();
    let [solid] = art.children().unwrap().as_slice() else { panic!("one member: {:?}", art.kind) };
    assert!(matches!(solid.kind, NodeKind::Path { .. }) && solid.appearance.effects.len() == 2, "{:?}", solid.kind);
}

/// `n` masked by a white square where [`square_at_100`] is.
fn masked_at_100(n: Node, linked: bool) -> Node {
    let white = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
    masked_by(n, Node::path(NodeId(4), shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)), white), linked)
}

/// The own geometry effects of a path or compound path with a linked opacity mask, or of its fill,
/// run before its group's, in a nested plain group too: offset by 10 pt and then scaled by half it
/// is 60 pt wide, and doubled and then offset by 10 pt it is 220 pt wide.
#[test]
fn a_masked_members_own_effects_run_before_its_groups() {
    let mut compound = Node::new(NodeId(1), NodeKind::Compound { children: vec![Arc::new(square_at_100())], rule: FillRule::NonZero });
    compound.appearance = black().into();
    let mut filled = square_at_100();
    filled.appearance.items[0].effects_mut().push(offset_10());
    let nested = Node::group(NodeId(5), vec![Arc::new(masked_at_100(with_effect(square_at_100(), offset_10()), true))]);
    for (what, member, e, want) in [
        ("path, offset then scaled", masked_at_100(with_effect(square_at_100(), offset_10()), true), scaled(50.0), 60.0),
        ("path, scaled then offset", masked_at_100(with_effect(square_at_100(), scaled(200.0)), true), offset_10(), 220.0),
        ("compound path", masked_at_100(with_effect(compound, offset_10()), true), scaled(50.0), 60.0),
        ("fill", masked_at_100(filled, true), scaled(50.0), 60.0),
        ("nested group", nested, scaled(50.0), 60.0),
    ] {
        let w = drawn_width(member, e);
        assert!((w - want).abs() < 1e-6, "{what}: {w}, not {want}");
    }
}

/// A masked member's own effect leaves its mask where it is, as it does outside a group. The group's
/// effect then moves a linked mask with the member and leaves an unlinked one in place.
#[test]
fn a_groups_transform_moves_a_masked_members_linked_mask_only_once() {
    for (linked, mask_x) in [(true, 150.0), (false, 100.0)] {
        let own = effect("distort.transform", serde_json::json!({"moveH": 7}));
        let moved = effect("distort.transform", serde_json::json!({"moveH": 50}));
        let g = with_effect(Node::group(NodeId(10), vec![Arc::new(masked_at_100(with_effect(square_at_100(), own), linked))]), moved);
        let art = evaluate_container(None, &g).unwrap();
        let [member] = art.children().unwrap().as_slice() else { panic!("one member: {:?}", art.kind) };
        assert!(crate::reshape::geometry_effects(member).is_empty(), "linked: {linked}: the member's own effect is applied");
        assert!((member.geometric_bounds().unwrap().x0 - 157.0).abs() < 1e-6, "linked: {linked}: {:?}", member.geometric_bounds());
        let mask = member.extras().mask.as_deref().unwrap();
        assert_eq!(mask.linked, linked);
        let x = mask.art.geometric_bounds().unwrap().x0;
        assert!((x - mask_x).abs() < 1e-6, "linked: {linked}: the mask is at {x}");
    }
}

/// A group's Transform copies of a masked path with an effect of its own, or of its fill, are objects
/// of their own, each with the mask moved with it and the raster effects of the path. That holds for
/// the only member of a group, and in a clip group for a path drawn as two pieces, its fill and its
/// stroke.
#[test]
fn each_transform_copy_of_a_masked_member_with_its_own_effect_carries_its_mask() {
    let moved_with_strokes = effect("distort.transform", serde_json::json!({"moveV": 5, "strokes": true}));
    for (what, own, in_fill, clipped) in [
        ("object", vec![offset_10()], vec![], false),
        ("fill", vec![], vec![offset_10()], false),
        ("fill moved with its strokes", vec![], vec![offset_10(), moved_with_strokes], false),
        ("fill beside a stroke in a clip group", vec![], vec![offset_10()], true),
    ] {
        let mut member = square_at_100();
        member.appearance.items[0].effects_mut().extend(in_fill);
        member.appearance.effects.extend(own);
        member.appearance.effects.push(effect("stylize.feather", serde_json::json!({"radius": 5})));
        let mut members = vec![];
        if clipped {
            member.appearance.items.push(AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 2.0)));
            let mut clip = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 700.0, 300.0)), Appearance::default());
            if let NodeKind::Path { clipping, .. } = &mut clip.kind {
                *clipping = true;
            }
            members.push(Arc::new(clip));
        }
        members.push(Arc::new(masked_at_100(member, true)));
        let g = Node::new(NodeId(10), NodeKind::Group { children: members, clip: clipped });
        let g = with_effect(g, effect("distort.transform", serde_json::json!({"moveH": 300, "copies": 1})));
        let art = evaluate_container(None, &g).unwrap();
        // Art drawn as several pieces is copied whole, so a copy can sit in a group of its own.
        let mut copies = vec![];
        art.walk(&mut |c| copies.extend(c.extras().mask.is_some().then_some(c)));
        // The member is on top of its copy.
        assert_eq!(copies.len(), 2, "{what}");
        for (c, x) in copies.into_iter().zip([400.0, 100.0]) {
            let mask = c.extras().mask.as_deref().unwrap().art.geometric_bounds().unwrap();
            assert!((mask.x0 - x).abs() < 1e-6 && (mask.width() - 100.0).abs() < 1e-6, "{what}: the mask is at {mask:?}");
            let drawn = c.geometric_bounds().unwrap();
            assert!((drawn.x0 - (x - 10.0)).abs() < 1e-6 && (drawn.width() - 120.0).abs() < 1e-6, "{what}: {drawn:?}");
            let ids: Vec<&str> = c.appearance.effects.iter().map(|e| e.id.as_str()).collect();
            assert_eq!(ids, ["stylize.feather"], "{what}");
        }
    }
}

/// The objects in a member's linked mask take their own effects before the group's effects reshape the
/// mask with the member: a path, a member of a group and the source of a Repeat, 100 pt wide, are
/// offset by 10 pt and then doubled to 240 pt, as the member is, and so is a hidden path or group that
/// is the whole mask, which draws and stays hidden. So is the mask of an image, 10 pt wide, with a
/// document. Without one, where an image keeps its own effects, its mask does too.
#[test]
fn the_objects_in_a_masked_members_mask_take_their_own_effects_first() {
    let offset = || with_effect(square_at_100(), offset_10());
    let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(offset())], 0.0, 0.0);
    if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
        (*rows, *cols) = (1, 1);
    }
    let group = || Node::group(NodeId(4), vec![Arc::new(offset())]);
    let hidden = |mut n: Node| {
        n.visible = false;
        n
    };
    for (what, mask_art) in [
        ("path", offset()),
        ("group", group()),
        ("Repeat", Node::new(NodeId(4), NodeKind::Repeat(grid))),
        ("hidden path", hidden(offset())),
        ("hidden group", hidden(group())),
    ] {
        let shown = mask_art.visible;
        let g = with_effect(Node::group(NodeId(10), vec![Arc::new(masked_by(offset(), mask_art, true))]), scaled(200.0));
        let art = evaluate_container(None, &g).unwrap();
        let member = &art.children().unwrap()[0];
        let mask = &member.extras().mask.as_deref().unwrap().art;
        assert_eq!(mask.visible, shown, "{what}: the mask keeps its visibility");
        for (of, n) in [("member", member), ("mask", mask)] {
            let w = n.geometric_bounds().unwrap().width();
            assert!((w - 240.0).abs() < 1e-6, "{what}: the {of} is {w} pt wide");
            let mut left = 0;
            n.walk(&mut |c| left += crate::reshape::geometry_effects(c).len());
            assert_eq!(left, 0, "{what}: the {of}'s own effects are applied");
        }
    }
    let image = masked_by(with_effect(image_node(1), offset_10()), with_effect(white_square(4), offset_10()), true);
    let g = with_effect(Node::group(NodeId(10), vec![Arc::new(image)]), scaled(200.0));
    let doc = Document::new(800.0, 800.0);
    for (doc, left, width) in [(Some(&doc), 0, 60.0), (None, 1, 20.0)] {
        let art = evaluate_container(doc, &g).unwrap();
        let member = &art.children().unwrap()[0];
        let mask = &member.extras().mask.as_deref().unwrap().art;
        for (of, n) in [("image", member), ("mask", mask)] {
            assert_eq!(crate::reshape::geometry_effects(n).len(), left, "the {of}");
            let w = n.geometric_bounds().unwrap().width();
            assert!((w - width).abs() < 1e-6, "the {of} is {w} pt wide");
        }
    }
}

/// An enabled linked mask draws its root also when that is hidden, so the root's own effect runs before
/// the group's as that of a visible root does. In a disabled mask a hidden root keeps its effect.
#[test]
fn the_hidden_root_of_a_masked_members_mask_takes_its_own_effect_first() {
    let mask_of = |visible: bool, disabled: bool| {
        let root = Node { visible, ..with_effect(white_square(4), offset_10()) };
        let mut member = masked_by(square_at_100(), root, true);
        member.extras_mut().mask.as_mut().unwrap().disabled = disabled;
        let g = with_effect(Node::group(NodeId(10), vec![Arc::new(member)]), scaled(200.0));
        let art = evaluate_container(None, &g).unwrap();
        (*art.children().unwrap()[0].extras().mask.as_deref().unwrap().art).clone()
    };
    let (shown, hidden) = (mask_of(true, false), mask_of(false, false));
    assert!(crate::reshape::geometry_effects(&shown).is_empty());
    assert!(shown.visible && !hidden.visible, "the root stays hidden");
    assert_eq!(Node { visible: true, ..hidden }, shown);
    assert_eq!(crate::reshape::geometry_effects(&mask_of(false, true)).len(), 1, "a disabled mask");
}

/// Every image under `n` in document order: its placement, and the box of the path that clips it.
fn clipped_images(n: &Node) -> Vec<(craft_geom::Affine, Option<Rect>)> {
    fn walk(n: &Node, clip: Option<Rect>, out: &mut Vec<(craft_geom::Affine, Option<Rect>)>) {
        if let NodeKind::Image(im) = &n.kind {
            out.push((im.xf, clip));
        }
        let members = n.children().map(Vec::as_slice).unwrap_or_default();
        let clip = if n.clips() { members.first().and_then(|c| c.geometric_bounds()) } else { clip };
        for c in members {
            walk(c, clip, out);
        }
    }
    let mut out = vec![];
    walk(n, None, &mut out);
    out
}

/// An image's own Offset Path runs before the Transform effect of the group around it, or around the
/// group it is in: the 10 pt image cut to 6 pt and then scaled by half shows 3 pt (1 pt the other
/// way round), and its pixels are scaled with it.
#[test]
fn an_images_own_effects_run_before_its_groups() {
    let doc = Document::new(100.0, 100.0);
    let image = with_effect(image_node(1), effect("path.offsetPath", serde_json::json!({"offset": -2})));
    for (what, member) in [("image", image.clone()), ("group", Node::group(NodeId(2), vec![Arc::new(image)]))] {
        let art = evaluate_container(Some(&doc), &with_effect(Node::group(NodeId(10), vec![Arc::new(member)]), scaled(50.0))).unwrap();
        let [(xf, Some(clip))] = clipped_images(&art)[..] else { panic!("{what}: one image in its frame") };
        assert!((clip.width() - 3.0).abs() < 1e-6 && (clip.x0 - 3.5).abs() < 1e-6, "{what}: {clip:?}");
        let [a, _, _, d, e, f] = xf.as_coeffs();
        assert!([a - 0.5, d - 0.5, e - 2.5, f - 2.5].iter().map(|v| v.abs()).sum::<f64>() < 1e-6, "{what}: {xf:?}");
        let mut left = 0;
        art.walk(&mut |c| left += crate::reshape::geometry_effects(c).len());
        assert_eq!(left, 0, "{what}: the effects are applied");
    }
}

/// The shape that Convert to Shape gives an image's own fill takes the group's effects after it:
/// 10 pt more than the image all around, then halved with the image.
#[test]
fn the_shape_of_an_images_own_fill_takes_its_groups_effects_after_its_own() {
    let doc = Document::new(100.0, 100.0);
    let mut image = image_node(1);
    let mut fill = FillLayer::new(Paint::solid(Color::BLACK));
    fill.effects = vec![effect("convertToShape.rectangle", serde_json::json!({"extraW": 20, "extraH": 20}))];
    image.appearance.items = vec![AppearanceItem::Fill(fill)];
    let art = evaluate_container(Some(&doc), &with_effect(Node::group(NodeId(10), vec![Arc::new(image)]), scaled(50.0))).unwrap();
    let mut shapes = vec![];
    art.walk(&mut |c| {
        if let NodeKind::Path { path, .. } = &c.kind {
            shapes.push((path.bounds().unwrap().width(), c.appearance.items.iter().map(|i| i.effects().len()).sum::<usize>()));
        }
    });
    let [(w, 0)] = shapes[..] else { panic!("one path without effects: {shapes:?}") };
    assert!((w - 15.0).abs() < 1e-6, "{w}");
    let [(xf, None)] = clipped_images(&art)[..] else { panic!("one image, not clipped") };
    assert!((xf.as_coeffs()[0] - 0.5).abs() < 1e-6, "{xf:?}");
}

/// Each copy that a group's Transform effect makes of an image with an effect of its own is the image
/// in its frame, with the opacity mask and the raster effects of the image, in a group and in a clip
/// group.
#[test]
fn each_transform_copy_of_an_image_with_its_own_effect_carries_its_mask_and_raster_effects() {
    let doc = Document::new(800.0, 800.0);
    for (clipped, masked) in [(false, false), (false, true), (true, false), (true, true)] {
        let what = format!("clipped: {clipped}, masked: {masked}");
        let mut image = with_effect(image_node(1), effect("path.offsetPath", serde_json::json!({"offset": -2})));
        image.appearance.effects.push(effect("stylize.feather", serde_json::json!({"radius": 5})));
        if masked {
            image = masked_by(image, white_square(4), true);
        }
        let mut members = vec![];
        if clipped {
            let mut clip = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 700.0, 300.0)), Appearance::default());
            if let NodeKind::Path { clipping, .. } = &mut clip.kind {
                *clipping = true;
            }
            members.push(Arc::new(clip));
        }
        members.push(Arc::new(image));
        let g = Node::new(NodeId(10), NodeKind::Group { children: members, clip: clipped });
        let copied = with_effect(g, effect("distort.transform", serde_json::json!({"moveH": 300, "copies": 1})));
        let art = evaluate_container(Some(&doc), &copied).unwrap();
        let mut copies = vec![];
        art.walk(&mut |c| {
            if crate::reshape::is_drawn_image(c) {
                copies.push(c.clone());
            }
        });
        // The image is on top of its copy.
        assert_eq!(copies.len(), 2, "{what}");
        for (c, x) in copies.iter().zip([300.0, 0.0]) {
            let [(xf, Some(frame))] = clipped_images(c)[..] else { panic!("{what}: one image in its frame") };
            assert!((xf.as_coeffs()[4] - x).abs() < 1e-6, "{what}: {xf:?}");
            assert!((frame.x0 - (x + 2.0)).abs() < 1e-6 && (frame.width() - 6.0).abs() < 1e-6, "{what}: {frame:?}");
            let mask = c.extras().mask.as_deref().map(|m| m.art.geometric_bounds().unwrap().x0);
            assert_eq!(mask.is_some(), masked, "{what}");
            assert!(mask.is_none_or(|at| (at - x).abs() < 1e-6), "{what}: the mask is at {mask:?}");
            let ids: Vec<&str> = c.appearance.effects.iter().map(|e| e.id.as_str()).collect();
            assert_eq!(ids, ["stylize.feather"], "{what}");
        }
    }
}

/// The objects in the art of images count toward one total for a group and everything in it: the
/// first image takes its own Warp, and the next, whose pieces would pass the total, keeps its effect
/// and the effect in its opacity mask. The paths after them still take their own effects first.
#[test]
fn the_art_of_a_groups_images_keeps_to_one_total() {
    let doc = Document::new(800.0, 800.0);
    let arc = || effect("warp.arc", serde_json::json!({"bend": 50, "version": 1}));
    let image = |id: u64| with_effect(image_node(id), arc());
    let nodes = crate::reshape::image_art_nodes(&image(1));
    assert_eq!(nodes, 602, "200 pieces of three objects, and the frame");
    let copied = with_effect(image(1), effect("distort.transform", serde_json::json!({"moveH": 5, "copies": 5})));
    assert_eq!(crate::reshape::image_art_nodes(&copied), 6 * nodes);
    assert_eq!(crate::reshape::image_art_nodes(&with_effect(image_node(1), offset_10())), 3);
    let second = masked_by(image(2), with_effect(white_square(4), offset_10()), true);
    let nested = Node::group(NodeId(3), vec![Arc::new(second)]);
    let path = with_effect(square_at_100(), offset_10());
    let g = with_effect(Node::group(NodeId(10), vec![Arc::new(image(1)), Arc::new(nested), Arc::new(path)]), scaled(50.0));
    // How many images each member draws, and how many own effects are left in them and their masks.
    let drawn = |left: u64| {
        let art = with_placed_room(left, || evaluate_container(Some(&doc), &g)).unwrap();
        let mut out = vec![];
        for c in art.children().unwrap() {
            let mut effects = 0;
            vectorcraft_doc::swatches::walk_with_masks(c, &mut |c| effects += crate::reshape::geometry_effects(c).len());
            out.push((clipped_images(c).len(), effects));
        }
        out
    };
    assert_eq!(drawn(crate::SYMBOL_ART_MAX_NODES), [(200, 0), (200, 0), (0, 0)]);
    assert_eq!(drawn(nodes + 10), [(200, 0), (1, 2), (0, 0)]);
    assert_eq!(drawn(nodes - 1), [(1, 1), (1, 2), (0, 0)], "the path's own effect still runs first");
}

/// The art of an image's opacity mask counts toward that total: before the image's art is made, and
/// after it with what the effects in the mask make. An image that does not fit keeps its effect and
/// those in its mask.
#[test]
fn the_masks_of_a_groups_images_count_toward_their_total() {
    let doc = Document::new(800.0, 800.0);
    let left = |room: u64, images: Vec<Node>| -> Vec<usize> {
        let g = with_effect(Node::group(NodeId(10), images.into_iter().map(Arc::new).collect()), scaled(50.0));
        let art = with_placed_room(room, || evaluate_container(Some(&doc), &g)).unwrap();
        let members = art.children().unwrap().iter().map(|c| {
            let mut effects = 0;
            vectorcraft_doc::swatches::walk_with_masks(c, &mut |c| effects += crate::reshape::geometry_effects(c).len());
            effects
        });
        members.collect()
    };
    // The frame, the image and their group, and a mask of a group of twenty squares.
    let squares = Node::group(NodeId(50), (30..50).map(|id| Arc::new(white_square(id))).collect());
    let masked = |id: u64| masked_by(with_effect(image_node(id), offset_10()), squares.clone(), true);
    let nodes = crate::reshape::image_art_nodes(&masked(1));
    assert_eq!(nodes, 3 + 21);
    assert_eq!(left(2 * nodes, vec![masked(1), masked(2)]), [0, 0]);
    assert_eq!(left(2 * nodes - 1, vec![masked(1), masked(2)]), [0, 1]);
    // Each of the six copies of the square in the mask carries its feathered edge, an object of its own.
    let mut copied = white_square(4);
    copied.appearance.effects =
        vec![effect("stylize.feather", serde_json::json!({"radius": 5})), effect("distort.transform", serde_json::json!({"moveH": 5, "copies": 5}))];
    let copied = masked_by(with_effect(image_node(1), offset_10()), copied, true);
    let before = crate::reshape::image_art_nodes(&copied);
    assert_eq!(before, 3 + 1);
    let plain = || with_effect(image_node(2), offset_10());
    assert_eq!(left(crate::SYMBOL_ART_MAX_NODES, vec![copied.clone(), plain()]), [0, 0]);
    assert_eq!(left(before + 1, vec![copied, plain()]), [2, 1], "the copies in the mask pass the total");
}

/// An image, symbol instance or path whose mask is not drawn, with no more members to visit, keeps its
/// own effect with the one in the mask: with visits left for both, both run first, and with one fewer
/// neither does.
#[test]
fn a_member_whose_mask_runs_out_of_visits_keeps_its_own_effect() {
    let doc = doc_with_symbols(vec![("s", square_at_100())]);
    for member in [image_node(1), instance_of(1, "s"), square_at_100()] {
        let member = masked_by(with_effect(member, offset_10()), with_effect(white_square(4), offset_10()), true);
        let g = with_effect(Node::group(NodeId(10), vec![Arc::new(member)]), scaled(50.0));
        let left = |visits: u64| {
            let art = with_members_left(visits, || evaluate_container(Some(&doc), &g)).unwrap();
            let mut effects = 0;
            for c in art.children().unwrap() {
                vectorcraft_doc::swatches::walk_with_masks(c, &mut |c| effects += crate::reshape::geometry_effects(c).len());
            }
            effects
        };
        assert_eq!((left(2), left(1)), (0, 2));
    }
}

/// An image whose linked mask holds an image keeps its own effect, as that mask cannot take a group's
/// Offset Path, and the path beside it takes the group's effect, also one after a Transform effect
/// that makes copies.
#[test]
fn an_image_whose_mask_holds_an_image_leaves_the_path_beside_it_its_groups_effect() {
    let doc = Document::new(400.0, 400.0);
    let image = masked_by(with_effect(image_node(1), offset_10()), image_node(4), true);
    let shadow = || effect("stylize.dropShadow", serde_json::json!({}));
    let copied = || effect("distort.transform", serde_json::json!({"moveH": 5, "copies": 1}));
    for (fx, images) in [(vec![offset_10()], 1), (vec![shadow(), copied(), offset_10()], 2)] {
        let mut g = Node::group(NodeId(10), vec![Arc::new(image.clone()), Arc::new(square_at_100())]);
        g.appearance.effects = fx;
        let art = evaluate_container(Some(&doc), &g).unwrap();
        let (mut left, mut widths) = (vec![], vec![]);
        art.walk(&mut |c| match &c.kind {
            NodeKind::Image(_) => left.push(crate::reshape::geometry_effects(c).len()),
            NodeKind::Path { path, .. } => widths.push(path.bounds().unwrap().width().round()),
            _ => {}
        });
        assert_eq!((left, widths), (vec![1; images], vec![120.0; images]));
    }
}

/// A symbol instance whose fill turns into a rectangle paints it with the fill of an image in the
/// symbol, which keeps its fill and its own effects under the instance's Transform. An image without
/// a fill, a stroke on it included, runs its own effects first.
#[test]
fn an_instances_fill_effects_reach_the_fill_of_an_image_with_its_own_effect() {
    let doc = Document::new(100.0, 100.0);
    let rectangle = || effect("convertToShape.rectangle", serde_json::json!({"extraW": 20, "extraH": 20}));
    let instance = Node::new(NodeId(6), NodeKind::SymbolInstance { symbol: "s".into(), xf: craft_geom::Affine::IDENTITY });
    let mut instance = with_effect(instance, scaled(50.0));
    let mut fill = FillLayer::new(Paint::None);
    fill.effects = vec![rectangle()];
    instance.appearance.items = vec![AppearanceItem::Fill(fill)];
    let fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)));
    let stroke = AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 2.0));
    for (items, kept) in [(vec![fill], (1, 1)), (vec![], (0, 0)), (vec![stroke], (0, 0))] {
        let mut image = with_effect(image_node(1), offset_10());
        image.appearance.items = items.clone();
        let art = Node::group(NodeId(20), vec![Arc::new(image)]);
        let drawn = crate::reshape(Some(&doc), &instance, Some(&art)).unwrap();
        let mut images = vec![];
        drawn.walk(&mut |c| {
            if matches!(c.kind, NodeKind::Image(_)) {
                let shaped = c.appearance.items.iter().filter(|i| crate::reshape::gives_image_shape(i.effects())).count();
                images.push((shaped, crate::reshape::geometry_effects(c).len()));
            }
        });
        assert_eq!(images, [kept], "{items:?}");
    }
}

/// An image drawn with its own effects adds no shape to the group around it, as one without effects
/// does.
#[test]
fn an_image_drawn_with_its_own_effects_adds_no_shape() {
    let doc = Document::new(100.0, 100.0);
    let image = crate::reshape::own_effects_art(Some(&doc), &with_effect(image_node(1), offset_10())).unwrap();
    assert!(crate::reshape::is_drawn_image(&image));
    let g = Node::group(NodeId(10), vec![Arc::new(image), Arc::new(white_square(2))]);
    assert_eq!(member_shapes(Some(&doc), &g).len(), 1);
    let leaves = member_leaves(Some(&doc), &g, None);
    assert_eq!(leaves.iter().map(|l| l.id).collect::<Vec<_>>(), [NodeId(2)]);
}

/// A document with a symbol of each name and art.
fn doc_with_symbols(symbols: Vec<(&str, Node)>) -> Document {
    let mut doc = Document::new(800.0, 800.0);
    doc.symbols.extend(symbols.into_iter().map(|(name, art)| vectorcraft_doc::Symbol { dynamic: true, name: name.into(), art: Arc::new(art) }));
    crate::tests::store_empty_files(&mut doc);
    doc
}

/// An instance, with id `id`, of the symbol named `symbol`.
fn instance_of(id: u64, symbol: &str) -> Node {
    Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: craft_geom::Affine::IDENTITY })
}

/// A group with `e` holding `members`, as `doc` draws it.
fn drawn_group(doc: &Document, members: Vec<Node>, e: Effect) -> Node {
    evaluate_container(Some(doc), &with_effect(Node::group(NodeId(10), members.into_iter().map(Arc::new).collect()), e)).unwrap()
}

/// Art that is drawn only to measure where marks go takes no members from the drawing around it, also when
/// that has little room left.
#[test]
fn measuring_for_marks_leaves_the_members_of_the_drawing() {
    let _frame = DrawnFrame::enter().unwrap();
    let running = (DRAWN.get().0, crate::SYMBOL_ART_MAX_NODES - 1);
    DRAWN.set(running);
    let moved = |_: usize| Arc::new(with_effect(square_at_100(), offset_10()));
    let mut group = Node::group(NodeId(10), (0..3).map(moved).collect());
    crate::marks::outside_copy_room(|| members_as_drawn(None, &mut group));
    let widths = group.children().unwrap().iter().map(|c| c.geometric_bounds().unwrap().width()).collect::<Vec<_>>();
    assert_eq!(widths, [120.0; 3], "all of them are drawn for the measurement");
    assert_eq!(DRAWN.get(), running);
}

/// The box of each path under `n` in document order, and how many symbol instances and geometry
/// effects are under it.
fn paths_and_rest(n: &Node) -> (Vec<Rect>, usize, usize) {
    let (mut paths, mut instances, mut effects) = (vec![], 0, 0);
    n.walk(&mut |c| {
        match &c.kind {
            NodeKind::Path { path, .. } => paths.extend(path.bounds()),
            NodeKind::SymbolInstance { .. } => instances += 1,
            _ => {}
        }
        effects += crate::reshape::geometry_effects(c).len();
    });
    (paths, instances, effects)
}

/// A symbol instance's own geometry effects, and those of its fill, run before those of the group
/// around it, or around the group it is in: a 100 pt square offset by 10 pt and then halved is 60 pt
/// wide, and doubled and then offset it is 220 pt wide. The fill also colors the art.
#[test]
fn a_symbol_instances_own_effects_run_before_its_groups() {
    let doc = doc_with_symbols(vec![("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())]))]);
    let mut filled = instance_of(6, "s");
    let mut fill = FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
    fill.effects = vec![offset_10()];
    filled.appearance.items = vec![AppearanceItem::Fill(fill)];
    let red = vectorcraft_doc::symbol_overrides::instance_art(&square_at_100(), &filled).appearance.fill_paint().color().unwrap();
    assert_ne!(red, Color::BLACK);
    let own = || with_effect(instance_of(6, "s"), offset_10());
    for (what, member, e, want, color) in [
        ("offset then scaled", own(), scaled(50.0), 60.0, Color::BLACK),
        ("scaled then offset", with_effect(instance_of(6, "s"), scaled(200.0)), offset_10(), 220.0, Color::BLACK),
        ("nested group", Node::group(NodeId(5), vec![Arc::new(own())]), scaled(50.0), 60.0, Color::BLACK),
        ("fill", filled, scaled(50.0), 60.0, red),
    ] {
        let art = drawn_group(&doc, vec![member], e);
        let (paths, instances, effects) = paths_and_rest(&art);
        let [path] = paths[..] else { panic!("{what}: one path, not {paths:?}") };
        assert!((path.width() - want).abs() < 1e-6, "{what}: {path:?}");
        assert_eq!((instances, effects), (0, 0), "{what}: the instance is drawn with its effects");
        let mut colors = vec![];
        art.walk(&mut |c| {
            if matches!(c.kind, NodeKind::Path { .. }) {
                let fills = c.appearance.items.iter().filter(|i| matches!(i, AppearanceItem::Fill(_)));
                colors.extend(fills.filter_map(|i| i.paint().color()));
            }
        });
        assert_eq!(colors, [color], "{what}");
    }
}

/// An effect of a group that reshapes paths reshapes what a symbol instance without effects of its own
/// draws, also in a group in it and in an instance with that effect: a 100 pt square offset by 10 pt is
/// 120 pt wide. A Transform effect moves the instance whole.
#[test]
fn a_groups_offset_reshapes_the_art_of_a_plain_symbol_instance() {
    let outer = Node::group(NodeId(21), vec![Arc::new(instance_of(22, "s"))]);
    let doc = doc_with_symbols(vec![("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())])), ("outer", outer)]);
    let nested = || Node::group(NodeId(5), vec![Arc::new(instance_of(6, "s"))]);
    let own = || with_effect(instance_of(6, "outer"), offset_10());
    for (what, member, e, want) in [
        ("a member", instance_of(6, "s"), offset_10(), 120.0),
        ("in a member group", nested(), offset_10(), 120.0),
        ("in a member group with a Transform effect", with_effect(nested(), scaled(200.0)), offset_10(), 220.0),
        ("in another symbol", instance_of(6, "outer"), offset_10(), 120.0),
        ("in an instance with the effect", own(), scaled(50.0), 60.0),
    ] {
        let art = drawn_group(&doc, vec![member], e);
        let (paths, instances, effects) = paths_and_rest(&art);
        let [path] = paths[..] else { panic!("{what}: one path, not {paths:?}") };
        assert!((path.width() - want).abs() < 1e-6, "{what}: {path:?}");
        assert_eq!((instances, effects), (0, 0), "{what}");
    }
    let (paths, instances, _) = paths_and_rest(&drawn_group(&doc, vec![instance_of(6, "s")], scaled(50.0)));
    assert_eq!((paths.len(), instances), (0, 1), "a Transform effect keeps the instance");
}

/// Under an effect that reshapes paths, a symbol instance stays when no art is left to place it with. One
/// whose symbol holds an object with a 3D effect becomes the art of that effect. In the symbol of an
/// instance with a Transform effect in it, the 3D effect runs after the others, as it does when that
/// instance is placed in the group.
#[test]
fn a_plain_symbol_instance_that_cannot_be_drawn_stays_under_a_groups_offset() {
    let solid = with_effect(square_at_100(), effect("threeD.extrude", serde_json::json!({"depth": 10})));
    assert!(crate::has_solid(&solid));
    let moved = |symbol: &str| Node::group(NodeId(21), vec![Arc::new(with_effect(instance_of(7, symbol), scaled(50.0)))]);
    let doc = doc_with_symbols(vec![
        ("s", square_at_100()),
        ("solid", Node::group(NodeId(20), vec![Arc::new(solid)])),
        ("moved", moved("s")),
        ("moved solid", moved("solid")),
    ]);
    // The instances and the geometry and 3D effects that are left.
    let left_of = |member: Node| {
        let art = drawn_group(&doc, vec![member], offset_10());
        let mut three_d = 0;
        art.walk(&mut |n| three_d += n.appearance.effects.iter().filter(|e| crate::is_three_d(&e.id)).count());
        let (paths, instances, effects) = paths_and_rest(&art);
        (paths, (instances, effects, three_d))
    };
    let left = |symbol: &str| left_of(instance_of(6, symbol)).1;
    for symbol in ["s", "solid", "moved"] {
        assert_eq!(left(symbol), (0, 0, 0), "{symbol}");
    }
    let (paths, rest) = left_of(instance_of(6, "moved solid"));
    assert_eq!((paths.len(), rest), (1, (0, 0, 1)), "one symbol deeper");
    assert_eq!((paths, rest), left_of(with_effect(instance_of(7, "solid"), scaled(50.0))), "as placed directly");
    assert_eq!(starting_with_placed_room(0, || left("s")), (1, 0, 0), "no room");
}

/// Under an effect that reshapes paths, a symbol instance stays when its symbol shows itself, in its own
/// art, through another symbol, in an opacity mask or in a line of type. An instance of a symbol that only
/// shows such a symbol is drawn, with the instance in it left, and so is one of a symbol that holds itself
/// hidden, in a disabled mask that is not linked, or in type past the end of its frame. Inside a drawing, which keeps what it finds, the
/// answers are the same in any order.
#[test]
fn a_plain_instance_of_a_symbol_that_shows_itself_stays_under_a_groups_offset() {
    let holding = |members: Vec<Node>| Node::group(NodeId(20), members.into_iter().map(Arc::new).collect());
    let disabled = |mut masked: Node| {
        if let Some(mask) = masked.extras_mut().mask.as_deref_mut() {
            mask.disabled = true;
        }
        masked
    };
    // Type at a point, or in a frame that ends before its graphic.
    let typed = |symbol: &str, overset: bool| {
        let mut text = TextObject::point(Point::ZERO, if overset { "\n\n\n\n" } else { "" }, CharStyle::default());
        if overset {
            text.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 30.0)) };
        }
        text.runs.push(vectorcraft_doc::text::TextRun::inline(vectorcraft_doc::text::InlineArt::new(symbol), CharStyle::default()));
        Node::new(NodeId(8), NodeKind::Text(Box::new(text)))
    };
    let doc = doc_with_symbols(vec![
        ("itself", holding(vec![square_at_100(), instance_of(7, "itself")])),
        ("first", holding(vec![square_at_100(), instance_of(7, "second")])),
        ("second", holding(vec![instance_of(7, "first")])),
        ("masked", holding(vec![masked_by(square_at_100(), instance_of(7, "masked"), true)])),
        ("unlinked", holding(vec![masked_by(square_at_100(), instance_of(7, "unlinked"), false)])),
        ("disabled", holding(vec![disabled(masked_by(square_at_100(), instance_of(7, "disabled"), true))])),
        ("undrawn", holding(vec![disabled(masked_by(square_at_100(), instance_of(7, "undrawn"), false))])),
        ("typed", holding(vec![square_at_100(), typed("typed", false)])),
        ("overset", holding(vec![square_at_100(), typed("overset", true)])),
        ("around", holding(vec![square_at_100(), instance_of(7, "itself")])),
        ("twice", holding(vec![instance_of(7, "s"), instance_of(8, "s")])),
        ("hidden", holding(vec![square_at_100(), Node { visible: false, ..instance_of(7, "hidden") }])),
        ("s", square_at_100()),
    ]);
    let itself = [
        ("itself", true),
        ("first", true),
        ("second", true),
        ("masked", true),
        ("unlinked", true),
        ("disabled", true),
        ("undrawn", false),
        ("typed", true),
        ("overset", false),
        ("around", false),
        ("twice", false),
        ("hidden", false),
    ];
    let found = |(name, _): (&'static str, bool)| (name, symbol_shows_itself(&doc, doc.symbols.iter().find(|s| s.name == name).unwrap()));
    assert_eq!(itself.map(found), itself);
    // The transfer of effects to the art of an instance finds a cycle through type too, and none that is not drawn.
    let boxes = doc.symbol_boxes();
    let transfer = crate::InstanceEffectTransfer::new(&boxes);
    let cyclic = ["itself", "typed", "twice", "overset", "hidden"].map(|name| transfer.shows_a_symbol_in_itself(name, &|_| true));
    assert_eq!(cyclic, [Some(true), Some(true), Some(false), Some(false), Some(false)]);
    let mut backward = itself;
    backward.reverse();
    for order in [itself, backward] {
        let _frame = DrawnFrame::enter().unwrap();
        assert_eq!(order.map(found), order);
        assert_eq!(order.map(found), order, "from what was kept");
    }
    let drawn = |symbol: &str| paths_and_rest(&drawn_group(&doc, vec![instance_of(6, symbol)], offset_10()));
    for (symbol, itself) in itself {
        let (paths, instances, _) = drawn(symbol);
        assert_eq!(paths.is_empty(), itself, "{symbol}: {paths:?}");
        assert!(paths.iter().all(|b| (b.width() - 120.0).abs() < 1e-6), "{symbol}: {paths:?}");
        assert!(!itself || instances == 1, "{symbol}: {instances} instances");
    }
    assert_eq!(drawn("around").1, 1, "the instance in the drawn art stays");
}

/// Drawing the instances in a group reads the list of symbols once, however many different symbols they
/// show.
#[test]
fn a_group_of_instances_reads_the_list_of_symbols_once() {
    let holder = |i: u64| Node::group(NodeId(20 + i), vec![Arc::new(square_at_100()), Arc::new(instance_of(7, "s"))]);
    let names: Vec<String> = (0..20).map(|i| format!("holder {i}")).collect();
    let mut symbols: Vec<(&str, Node)> = names.iter().map(String::as_str).zip((0..20).map(holder)).collect();
    symbols.push(("s", square_at_100()));
    let doc = doc_with_symbols(symbols);
    let read = |count: usize| {
        let members = names.iter().take(count).map(|name| Arc::new(instance_of(6, name))).collect();
        let mut group = Node::group(NodeId(10), members);
        let _reshaped = crate::reshape::ReshapedInstances::enter(&[offset_10()]);
        let before = SYMBOL_LISTS_READ.get();
        members_as_drawn(Some(&doc), &mut group);
        let (paths, instances, _) = paths_and_rest(&group);
        assert_eq!((paths.len(), instances), (2 * count, 0), "each instance is its two squares");
        SYMBOL_LISTS_READ.get() - before
    };
    assert_eq!([read(2), read(20)], [1, 1]);
}

/// The effects listed after a stage add nothing to the instances that are reshaped: the members they run on
/// are drawn already. The live objects in the art of a mask keep the instances without effects of their own,
/// whatever effects are around the masked object.
#[test]
fn instances_in_masks_and_later_stages_stay_under_an_offset() {
    let doc = doc_with_symbols(vec![("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())]))]);
    let live = with_effect(one_cell(instance_of(6, "s")), scaled(50.0));
    {
        let _later = crate::raster::LaterGroups::enter_listed(&[&offset_10()], 1);
        assert!(!crate::reshape::ReshapedInstances::on());
    }
    let _instances = crate::reshape::ReshapedInstances::enter(&[offset_10()]);
    let drawn = crate::reshape::outlined_mask_art(Some(&doc), &live, None);
    assert_eq!(paths_and_rest(&drawn).1, 1, "the instance stays");
    assert!(crate::reshape::ReshapedInstances::on());
}

/// The effects after a Transform effect that copies a group or an instance with its shadow reshape the
/// plain instances in each copy, also when another Transform effect comes before the shadow: a 100 pt
/// square is 120 pt wide in both copies.
#[test]
fn an_offset_after_copies_with_shadows_reshapes_the_plain_instances_in_them() {
    let outer = Node::group(NodeId(21), vec![Arc::new(instance_of(22, "s"))]);
    let doc = doc_with_symbols(vec![("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())])), ("outer", outer)]);
    let moved = |copies: usize| effect("distort.transform", serde_json::json!({"moveH": 200, "copies": copies}));
    let shadow = || effect("stylize.dropShadow", serde_json::json!({}));
    for first in [vec![], vec![moved(0)]] {
        let effects: Vec<Effect> = first.into_iter().chain([shadow(), moved(1), offset_10()]).collect();
        let mut group = Node::group(NodeId(10), vec![Arc::new(instance_of(6, "s"))]);
        group.appearance.effects = effects.clone();
        let mut instance = instance_of(6, "outer");
        instance.appearance.effects = effects.clone();
        let art = [evaluate_container(Some(&doc), &group).unwrap(), crate::reshape::own_effects_art(Some(&doc), &instance).unwrap()];
        for (what, art) in ["group", "instance"].into_iter().zip(art) {
            let (paths, instances, _) = paths_and_rest(&art);
            let widths: Vec<f64> = paths.iter().map(|b| b.width().round()).collect();
            assert_eq!((widths, instances), (vec![120.0; 2], 0), "{what}, {} effects", effects.len());
        }
    }
}

/// Symbol instances in a symbol that stay instances for a mask do not count toward the art that an instance
/// of that symbol makes under an effect that reshapes paths. Those that show a 3D effect do.
#[test]
fn instances_that_stay_do_not_count_as_art() {
    let solid = with_effect(square_at_100(), effect("threeD.extrude", serde_json::json!({"depth": 10})));
    let nodes = |nested: Node| {
        let own = nested.count_with_masks() as u64;
        let outer = Node::group(NodeId(21), vec![Arc::new(square_at_100()), Arc::new(nested)]);
        let doc = doc_with_symbols(vec![
            ("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())])),
            ("solid", Node::group(NodeId(20), vec![Arc::new(solid.clone())])),
            ("moved solid", Node::group(NodeId(23), vec![Arc::new(with_effect(instance_of(24, "solid"), scaled(50.0)))])),
            ("outer", outer),
        ]);
        let _instances = crate::reshape::ReshapedInstances::enter(&[offset_10()]);
        crate::reshape::nested_art_nodes(&doc, &instance_of(6, "outer")) - own
    };
    // The group and the square of the outer symbol, and of the one inside it.
    assert_eq!(nodes(instance_of(22, "s")), 4);
    assert_eq!(nodes(instance_of(22, "solid")), 4);
    assert_eq!(nodes(instance_of(22, "moved solid")), 6, "and the group and the instance between them");
    assert_eq!(nodes(masked_by(instance_of(22, "s"), image_node(90), true)), 2);
}

/// Under an effect that reshapes plain instances, an instance with effects of its own adds no art inside its
/// own symbol, and a plain one of a symbol that shows itself adds none anywhere, as it stays an instance.
#[test]
fn recursive_instances_count_only_outside_their_own_symbols() {
    for own in [true, false] {
        let instance = |id, symbol| if own { with_effect(instance_of(id, symbol), scaled(50.0)) } else { instance_of(id, symbol) };
        let a = Node::group(NodeId(20), vec![Arc::new(instance(21, "a")), Arc::new(instance(22, "b"))]);
        let b = Node::group(NodeId(30), vec![Arc::new(instance(31, "a"))]);
        let bridge = Node::group(NodeId(40), vec![Arc::new(instance(41, "b"))]);
        let outer = Node::group(NodeId(50), vec![Arc::new(instance(51, "a")), Arc::new(instance(52, "bridge"))]);
        let [in_a, in_b] = [&a, &b].map(|art| art.count_with_masks() as u64);
        let other_nodes = (outer.count_with_masks() + bridge.count_with_masks()) as u64;
        let doc = doc_with_symbols(vec![("a", a), ("b", b), ("bridge", bridge), ("outer", outer)]);
        let _instances = crate::reshape::ReshapedInstances::enter(&[offset_10()]);
        let nodes = |symbol| crate::reshape::nested_art_nodes(&doc, &instance_of(6, symbol));
        let (from_a, from_outer) = if own { (in_a + in_b, other_nodes + 2 * (in_a + in_b)) } else { (in_a, other_nodes) };
        assert_eq!(nodes("a"), from_a, "own effects {own}: the instance of a stays inside a");
        assert_eq!(nodes("outer"), from_outer, "own effects {own}: each branch counts the symbols that become art once");
    }
}

/// The art made to find the places of images does not count toward the limit on placed art.
#[test]
fn a_probe_takes_no_room_for_placed_art() {
    with_placed_room(5, || {
        let made = probing_art(|| {
            DrawnPlaced::take(5);
            DrawnPlaced::has_room(1)
        });
        assert_eq!((made, DrawnPlaced::has_room(5), DrawnPlaced::has_room(6)), (false, true, false));
    });
}

/// The art made to find the places of images leaves the work and effects of the enclosing evaluation alone.
#[test]
fn a_probe_returns_work_and_leaves_effects_complete() {
    use vectorcraft_doc::live::{reserve_placement_work, with_placement_work};

    let mut left = 5;
    let made = crate::try_whole_effects(|| {
        with_placement_work(&mut left, || {
            let measured = probing_art(|| {
                assert!(reserve_placement_work(|| 5));
                assert!(!reserve_placement_work(|| 1));
                crate::note_incomplete_effect();
                3
            });
            assert!(reserve_placement_work(|| 5));
            (measured, 0)
        })
    });
    assert_eq!(made, Ok(Some((3, 0))));

    let doc = Document::new(800.0, 800.0);
    let solid = with_effect(square_at_100(), effect("threeD.extrude", serde_json::json!({"depth": 10})));
    let group = with_effect(Node::group(NodeId(20), vec![Arc::new(solid)]), offset_10());
    with_placed_room(5, || {
        let before = three_d::MembersArt::now();
        let measured = probing_art(|| {
            with_three_d_members_drawn(Some(&doc), &group, |_| ());
            three_d::MembersArt::now()
        });
        assert!(measured != before, "the solid spends work inside the probe");
        assert!(three_d::MembersArt::now() == before, "the probe returns the 3D work");
    });
}

/// A shadow around the rasterized art of a placed instance or image takes one more object from the limit on
/// placed art, and that of an instance from the limit of an export too.
#[test]
fn a_placed_member_needs_room_for_the_group_with_its_raster_effect() {
    let doc = doc_with_symbols(vec![("s", square_at_100())]);
    let turned = |member: Node| {
        let raster = with_effect(member, effect("rasterize", serde_json::json!({})));
        with_effect(raster, effect("distort.transform", serde_json::json!({"rotate": 30})))
    };
    let shadow = |member: &Node| with_effect(member.clone(), effect("stylize.dropShadow", serde_json::json!({"x": 3, "y": 1, "blur": 2})));
    let (instance, image) = (turned(instance_of(6, "s")), turned(image_node(6)));
    let shadowed = shadow(&instance);
    // Is the art of `member` made while images keep their places?
    let draws = |member: &Node, room: u64| {
        let made = Cell::new(None);
        with_placed_room(room, || {
            crate::member_images::placing_images(|| {
                let mut drawn = Arc::new(member.clone());
                draw_placed_member(Some(&doc), &mut drawn, true);
                made.set(made.get().or(Some(matches!(drawn.kind, NodeKind::Group { .. }))));
                Some((*drawn).clone())
            })
        });
        made.get() == Some(true)
    };
    let least = |member: &Node| (0..100).find(|&room| draws(member, room));
    for member in [&instance, &image] {
        let alone = least(member).unwrap();
        assert_eq!(least(&shadow(member)), Some(alone + 1));
    }

    let exported = |member| {
        let (drawn, counted) = crate::bake::counting_nested(|| in_symbols(&["outer".into()], || draws(member, 100)));
        assert!(drawn);
        counted
    };
    let (nodes, dropped) = exported(&instance);
    assert!(nodes > 0);
    assert_eq!(exported(&shadowed), (nodes + 1, dropped));
}

/// The copies of an instance's image under a group effect that reshapes its art count toward the limit of
/// an export on the art of symbols, whether the evaluation or the instance names the symbols it is in.
#[test]
fn the_places_of_an_instances_reshaped_art_count_in_an_export() {
    let doc = doc_with_symbols(vec![("s", square_at_100())]);
    let instance = |copies: u32| {
        let raster = with_effect(instance_of(6, "s"), effect("rasterize", serde_json::json!({})));
        with_effect(raster, effect("distort.transform", serde_json::json!({"moveH": 200, "copies": copies})))
    };
    let counted = |member: &Node| {
        let (images, (nodes, _)) = crate::bake::counting_nested(|| {
            let made = Cell::new(0);
            with_placed_room(1000, || {
                crate::member_images::placing_images(|| {
                    let _reshaping = crate::reshape::ReshapedInstances::enter(&[offset_10()]);
                    let mut drawn = Arc::new(member.clone());
                    draw_placed_member(Some(&doc), &mut drawn, true);
                    made.set(drawn.children().map_or(0, Vec::len));
                    Some((*drawn).clone())
                })
            });
            made.get()
        });
        (images, nodes)
    };
    let inside = |copies: u32| {
        let mut n = instance(copies);
        n.extras_mut().inside_symbols = Some(vec!["outer".to_string()].into());
        n
    };
    let [one, two, three] = [0, 1, 2].map(|copies| counted(&inside(copies)));
    assert_eq!([one.0, two.0, three.0], [1, 2, 3], "the places of the image");
    assert!(one.1 < two.1, "{} objects, then {}", one.1, two.1);
    assert_eq!(three.1 - two.1, two.1 - one.1, "each copy counts as many objects");
    assert_eq!(in_symbols(&["outer".into()], || counted(&instance(2))), three);
}

/// Measuring an instance requires room for its symbol's art, masks, and enclosing group.
#[test]
fn an_instance_probe_checks_room_without_spending_or_refusing_work() {
    use vectorcraft_doc::live::{generation_refusals, reserve_placement_work, with_inner_placement_work};

    let art = masked_by(square_at_100(), white_square(4), true);
    let needed = art.count_with_masks() + 1;
    let doc = doc_with_symbols(vec![("s", art)]);
    let instance = with_effect(instance_of(6, "s"), offset_10());
    for (remaining, fits) in [(needed - 1, false), (needed, true)] {
        let mut left = remaining + 1;
        let made = with_inner_placement_work(&mut left, || {
            assert!(reserve_placement_work(|| 1));
            let refusals = generation_refusals();
            assert_eq!(placed_member_has_room(Some(&doc), &instance), fits);
            assert_eq!(generation_refusals(), refusals);
            assert!(reserve_placement_work(|| remaining));
            ((), 0)
        });
        assert_eq!(made, Some(((), 0)));
    }
}

/// An instance with effects of its own is drawn with the changes it makes to its dynamic symbol: the
/// second square of the symbol is red in it.
#[test]
fn an_instance_drawn_with_its_own_effects_keeps_its_changes_to_a_dynamic_symbol() {
    let mut second = square_at_100();
    second.id = NodeId(2);
    let doc = doc_with_symbols(vec![("s", Node::group(NodeId(20), vec![Arc::new(square_at_100()), Arc::new(second)]))]);
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let mut instance = with_effect(instance_of(6, "s"), offset_10());
    instance.extras_mut().symbol_overrides = vec![vectorcraft_doc::SymbolOverride { path: vec![1], fill: Some(red.clone()), ..Default::default() }];
    let art = drawn_group(&doc, vec![instance], scaled(50.0));
    let mut fills = vec![];
    art.walk(&mut |c| {
        if let NodeKind::Path { path, .. } = &c.kind {
            fills.push((path.bounds().unwrap().width().round(), c.appearance.fill_paint().clone()));
        }
    });
    assert_eq!(fills, [(60.0, Paint::solid(Color::BLACK)), (60.0, red)]);
}

/// The effects of an instance inside a symbol run first, then those of the instance that shows the
/// symbol, then the group's: 100 pt offset by 10 pt, doubled and offset by 10 pt again is 260 pt.
#[test]
fn a_nested_instances_effects_run_before_those_of_the_instance_and_the_group() {
    let nested = with_effect(instance_of(7, "inner"), offset_10());
    let doc = doc_with_symbols(vec![
        ("inner", Node::group(NodeId(20), vec![Arc::new(square_at_100())])),
        ("outer", Node::group(NodeId(21), vec![Arc::new(nested)])),
    ]);
    let art = drawn_group(&doc, vec![with_effect(instance_of(6, "outer"), scaled(200.0))], offset_10());
    let (paths, instances, effects) = paths_and_rest(&art);
    let [path] = paths[..] else { panic!("one path, not {paths:?}") };
    assert!((path.width() - 260.0).abs() < 1e-6, "{path:?}");
    assert_eq!((instances, effects), (0, 0));
}

/// The symbols "s", the square in a group, "outer", an instance of "s" in a group, and "outermost", an
/// instance of "outer" in a group with an instance of itself.
fn doc_with_nested_symbols() -> Document {
    doc_with_symbols(vec![
        ("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())])),
        ("outer", Node::group(NodeId(21), vec![Arc::new(instance_of(7, "s"))])),
        ("outermost", Node::group(NodeId(22), vec![Arc::new(instance_of(8, "outer")), Arc::new(instance_of(9, "outermost"))])),
    ])
}

/// An Offset Path and a Warp of a group reshape the art of a symbol instance without effects of its own,
/// at any depth of symbols and groups, as they reshape that art placed in the group. An instance of a
/// symbol that shows itself stays an instance.
#[test]
fn a_groups_offset_and_warp_reach_the_art_of_plain_and_nested_instances() {
    let doc = doc_with_nested_symbols();
    let in_group = Node::group(NodeId(5), vec![Arc::new(instance_of(6, "outer"))]);
    for e in [offset_10(), effect("warp.arc", serde_json::json!({"bend": 50}))] {
        let (direct, ..) = paths_and_rest(&drawn_group(&doc, vec![Node::group(NodeId(20), vec![Arc::new(square_at_100())])], e.clone()));
        let [want] = direct[..] else { panic!("{}: one path, not {direct:?}", e.id) };
        assert!(!near(want, square_at_100().geometric_bounds().unwrap()), "{}: {want:?}", e.id);
        for (what, member) in
            [("an instance", instance_of(6, "s")), ("a nested one", instance_of(6, "outer")), ("a nested one in a group", in_group.clone())]
        {
            let (paths, instances, effects) = paths_and_rest(&drawn_group(&doc, vec![member], e.clone()));
            let [path] = paths[..] else { panic!("{}, {what}: one path, not {paths:?}", e.id) };
            assert!(near(path, want), "{}, {what}: {path:?}, not {want:?}", e.id);
            assert_eq!((instances, effects), (0, 0), "{}, {what}", e.id);
        }
    }
    let (paths, instances, effects) = paths_and_rest(&drawn_group(&doc, vec![instance_of(6, "outermost")], offset_10()));
    assert_eq!((paths.len(), instances, effects), (0, 1, 0), "an instance of a symbol that shows itself");
}

/// Under a group's Offset Path, an instance without effects of its own stays one when its symbol shows
/// itself through another symbol, in an opacity mask or in a line of type. The instance of a symbol that
/// only holds such an instance is reshaped, with that instance left in it, and so is that of a symbol that
/// holds itself hidden.
#[test]
fn a_groups_offset_leaves_the_instances_of_symbols_that_show_themselves() {
    let holding = |members: Vec<Node>| Node::group(NodeId(20), members.into_iter().map(Arc::new).collect());
    let mut text = TextObject::point(Point::ZERO, "", CharStyle::default());
    text.runs = vec![vectorcraft_doc::text::TextRun::inline(vectorcraft_doc::text::InlineArt::new("typed"), CharStyle::default())];
    let doc = doc_with_symbols(vec![
        ("first", holding(vec![square_at_100(), instance_of(7, "second")])),
        ("second", holding(vec![instance_of(7, "first")])),
        ("masked", holding(vec![masked_by(square_at_100(), instance_of(7, "masked"), true)])),
        ("typed", holding(vec![square_at_100(), Node::new(NodeId(8), NodeKind::Text(Box::new(text)))])),
        ("around", holding(vec![square_at_100(), instance_of(7, "first")])),
        ("hidden", holding(vec![square_at_100(), Node { visible: false, ..instance_of(7, "hidden") }])),
    ]);
    let widths = |symbol: &str| {
        let art = drawn_group(&doc, vec![instance_of(6, symbol)], offset_10());
        paths_and_rest(&art).0.iter().map(|b| b.width().round()).collect::<Vec<_>>()
    };
    for symbol in ["first", "second", "masked", "typed"] {
        assert_eq!(widths(symbol), Vec::<f64>::new(), "{symbol}");
    }
    for symbol in ["around", "hidden"] {
        assert_eq!(widths(symbol), [120.0], "{symbol}");
    }
}

/// An Offset Path of an instance reshapes the art of the instances without effects nested in its symbol,
/// before the effects of the group around it: a 100 pt square offset by 10 pt and then halved is 60 pt
/// wide. A Transform effect moves such an instance as one object, so it stays an instance.
#[test]
fn an_instances_offset_reaches_the_symbols_nested_in_its_art_and_its_transform_moves_them() {
    let doc = doc_with_nested_symbols();
    for symbol in ["outer", "outermost"] {
        let art = drawn_group(&doc, vec![with_effect(instance_of(6, symbol), offset_10())], scaled(50.0));
        let widths: Vec<f64> = paths_and_rest(&art).0.iter().map(|b| b.width().round()).collect();
        assert_eq!(widths, [60.0], "{symbol}");
    }
    let (paths, instances, effects) = paths_and_rest(&drawn_group(&doc, vec![instance_of(6, "outer")], scaled(50.0)));
    assert_eq!((paths.len(), instances, effects), (0, 1, 0), "a Transform effect of the group");
    let (paths, instances, effects) = paths_and_rest(&drawn_group(&doc, vec![with_effect(instance_of(6, "outer"), scaled(50.0))], scaled(50.0)));
    assert_eq!((paths.len(), instances, effects), (0, 1, 0), "a Transform effect of the instance too");
}

/// The art that a group's Offset Path makes of an instance is stained with the instance's fill as a color
/// adjustment of that fill changes it.
#[test]
fn an_offset_keeps_the_adjusted_stain_of_a_plain_instance() {
    let doc = doc_with_nested_symbols();
    let fills = |stain: Color, adjustments: Vec<Effect>| {
        let mut instance = instance_of(6, "s");
        instance.appearance = Appearance::basic(Paint::solid(stain), Paint::None, 0.0).into();
        instance.appearance.fill_mut().unwrap().effects = adjustments;
        let mut fills = vec![];
        drawn_group(&doc, vec![instance], offset_10()).walk(&mut |n| {
            if matches!(n.kind, NodeKind::Path { .. }) {
                fills.push(n.appearance.fill_paint().color().unwrap().to_hex());
            }
        });
        fills
    };
    let green = fills(Color::rgb(0.0, 1.0, 0.0), vec![]);
    assert_ne!(green, fills(Color::rgb(1.0, 0.0, 0.0), vec![]), "the fill stains the art");
    let turn = effect("adjust.hueSaturation", serde_json::json!({"hue": 120}));
    assert_eq!(fills(Color::rgb(1.0, 0.0, 0.0), vec![turn]), green);
}

/// An instance without effects that shows a symbol with an instance that has an Offset Path of its own, in
/// a group with an Offset Path too, takes part in a Pathfinder operation as the canvas draws it: the 100 pt
/// square offset twice by 10 pt is 140 pt wide.
#[test]
fn an_instance_in_an_offset_group_takes_part_with_the_effects_of_the_one_nested_in_it() {
    let doc = doc_with_symbols(vec![
        ("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())])),
        ("holder", Node::group(NodeId(21), vec![Arc::new(with_effect(instance_of(7, "s"), offset_10()))])),
    ]);
    let widths = |boxes: Vec<Rect>| boxes.iter().map(|b| b.width().round()).collect::<Vec<_>>();
    let canvas = drawn_group(&doc, vec![instance_of(6, "holder")], offset_10());
    assert_eq!(widths(paths_and_rest(&canvas).0), [140.0], "the canvas");
    let operand = with_effect(Node::group(NodeId(10), vec![Arc::new(instance_of(6, "holder"))]), offset_10());
    assert_eq!(widths(leaf_boxes(&doc, &operand)), [140.0], "the operation");
}

/// Instances without effects that an effect around them reaches keep to the total for symbol art: with
/// room for one, the other stays an instance, and one whose nested symbols place more than the total is
/// not made in part.
#[test]
fn plain_instances_that_an_effect_reaches_keep_to_the_total_for_symbol_art() {
    let doc = doc_with_symbols(vec![("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())]))]);
    let nodes = crate::reshape::instance_art_nodes(&doc, &instance_of(6, "s")).unwrap();
    let left = |room: u64| {
        let art = with_placed_room(room, || drawn_group(&doc, vec![instance_of(6, "s"), instance_of(7, "s")], offset_10()));
        art.children().unwrap().iter().map(|c| paths_and_rest(c).1).collect::<Vec<_>>()
    };
    assert_eq!(left(crate::SYMBOL_ART_MAX_NODES), [0, 0], "room for both");
    assert_eq!(left(2 * nodes - 1), [0, 1], "room for one");
    assert_eq!(left(nodes - 1), [1, 1], "room for neither");

    // Each symbol shows the next one twice, so the first one shows 2^30 squares.
    let names: Vec<String> = (0..=30).map(|i| format!("s{i}")).collect();
    let mut symbols = vec![("s30", Node::group(NodeId(99), vec![Arc::new(square_at_100())]))];
    for (i, pair) in (0_u64..).zip(names.windows(2)) {
        let twice = [100, 200].map(|id| Arc::new(instance_of(id + i, &pair[1])));
        symbols.push((pair[0].as_str(), Node::group(NodeId(300 + i), twice.into())));
    }
    let doc = doc_with_symbols(symbols);
    let (paths, instances, _) = paths_and_rest(&drawn_group(&doc, vec![instance_of(6, "s0")], offset_10()));
    assert_eq!((paths.len(), instances), (0, 1), "the instance stays whole");
}

/// Each copy that a group's Transform effect makes of a symbol instance with an effect of its own is
/// all of its art, with the opacity mask and the raster effects of the instance.
#[test]
fn each_transform_copy_of_an_instance_with_its_own_effect_carries_its_mask_and_raster_effects() {
    let mut second = square_at_100();
    second.id = NodeId(2);
    let doc = doc_with_symbols(vec![("s", Node::group(NodeId(20), vec![Arc::new(square_at_100()), Arc::new(second)]))]);
    for masked in [false, true] {
        let mut instance = with_effect(instance_of(6, "s"), offset_10());
        instance.appearance.effects.push(effect("stylize.feather", serde_json::json!({"radius": 5})));
        if masked {
            instance = masked_at_100(instance, true);
        }
        let art = drawn_group(&doc, vec![instance], effect("distort.transform", serde_json::json!({"moveH": 300, "copies": 1})));
        let mut copies = vec![];
        art.walk(&mut |c| copies.extend(c.extras().drawn_instance.then_some(c)));
        // The instance is on top of its copy.
        assert_eq!(copies.len(), 2, "masked: {masked}");
        for (c, x) in copies.into_iter().zip([400.0, 100.0]) {
            let (paths, ..) = paths_and_rest(c);
            assert_eq!(paths.len(), 2, "masked: {masked}: both squares");
            for path in paths {
                assert!((path.x0 - (x - 10.0)).abs() < 1e-6 && (path.width() - 120.0).abs() < 1e-6, "masked: {masked}: {path:?}");
            }
            let mask = c.extras().mask.as_deref().map(|m| m.art.geometric_bounds().unwrap().x0);
            assert_eq!(mask.is_some(), masked);
            assert!(mask.is_none_or(|at| (at - x).abs() < 1e-6), "the mask is at {mask:?}");
            let ids: Vec<&str> = c.appearance.effects.iter().map(|e| e.id.as_str()).collect();
            assert_eq!(ids, ["stylize.feather"], "masked: {masked}");
        }
    }
}

/// The art of the instances in a group counts toward one total: the first instance is drawn with its
/// effect, and the one whose art would pass the total keeps its effect, as does all placed art after
/// it, also an image there is room for. The path after them still takes its own effect first.
#[test]
fn the_art_of_a_groups_instances_keeps_to_one_total() {
    let squares = |ids: std::ops::Range<u64>| {
        ids.map(|id| {
            let mut n = square_at_100();
            n.id = NodeId(id);
            Arc::new(n)
        })
    };
    let doc = doc_with_symbols(vec![
        ("s", Node::group(NodeId(20), squares(21..29).collect())),
        ("one", Node::group(NodeId(30), squares(31..32).collect())),
        ("image", image_node(40)),
    ]);
    let instance = |id: u64| with_effect(instance_of(id, "s"), offset_10());
    let nodes = crate::reshape::instance_art_nodes(&doc, &instance(6)).unwrap();
    assert_eq!(nodes, 10, "the eight squares, their group and the art's");
    // Five copies of the art of several objects are groups of it all, as the original is; those of one
    // path are subpaths of it, and those of an image are images.
    for (symbol, want) in [("s", 61), ("one", 3), ("image", 7)] {
        let copied = with_effect(instance_of(6, symbol), effect("distort.transform", serde_json::json!({"moveH": 5, "copies": 5})));
        assert_eq!(crate::reshape::instance_art_nodes(&doc, &copied), Some(want), "{symbol}");
        let made = crate::reshape::own_effects_art(Some(&doc), &copied).unwrap().count_with_masks() as u64;
        assert!(made >= want, "{symbol}: {made} objects made");
    }
    assert_eq!(crate::reshape::instance_art_nodes(&doc, &instance_of(6, "missing")), None);
    let made = crate::reshape::own_effects_art(Some(&doc), &instance(6)).unwrap().count_with_masks() as u64;
    let taken = made.max(nodes);
    let image = with_effect(image_node(8), offset_10());
    let path = with_effect(square_at_100(), offset_10());
    let members = || vec![instance(6), instance(7), image.clone(), path.clone()];
    // For each member, how many instances and geometry effects are left in it.
    let left = |room: u64| {
        let art = with_placed_room(room, || drawn_group(&doc, members(), scaled(50.0)));
        art.children()
            .unwrap()
            .iter()
            .map(|c| {
                let (_, instances, effects) = paths_and_rest(c);
                (instances, effects)
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(left(crate::SYMBOL_ART_MAX_NODES), [(0, 0), (0, 0), (0, 0), (0, 0)]);
    assert_eq!(left(taken + nodes - 1), [(0, 0), (1, 1), (0, 1), (0, 0)]);
    assert_eq!(left(nodes - 1), [(1, 1), (1, 1), (0, 1), (0, 0)]);
    // An operation whose own count refuses an instance leaves the group around it the rest of its room.
    let own = SymbolNodes::default();
    own.restart_with(5);
    let mut member = Node::group(NodeId(9), vec![Arc::new(instance(6))]);
    let made = with_placed_room(100, || {
        counted_in(&own, || members_as_drawn(Some(&doc), &mut member));
        DrawnPlaced::state().0
    });
    assert_eq!((paths_and_rest(&member).1, own.spent()), (1, true));
    assert_eq!(made, crate::SYMBOL_ART_MAX_NODES - 95);
}

/// An instance that keeps its effect for a masked image in its symbol is found without making its art,
/// so it takes nothing from the total: the instance after it has the room it needs.
#[test]
fn an_instance_that_keeps_its_effect_for_a_mask_takes_no_room() {
    let masked_image = masked_by(image_node(3), white_square(4), true);
    let doc = doc_with_symbols(vec![("image", masked_image), ("plain", square_at_100())]);
    let own = |id: u64, symbol: &str| with_effect(instance_of(id, symbol), offset_10());
    let plain = own(7, "plain");
    let nodes = crate::reshape::instance_art_nodes(&doc, &plain).unwrap();
    let room = nodes.max(crate::reshape::own_effects_art(Some(&doc), &plain).unwrap().count_with_masks() as u64);
    let art = with_placed_room(room, || drawn_group(&doc, vec![own(6, "image"), plain.clone()], scaled(50.0)));
    let left: Vec<usize> = art.children().unwrap().iter().map(|c| paths_and_rest(c).1).collect();
    assert_eq!(left, [1, 0]);
}

/// The instances in the repeats with effects of a group with an effect share one total: with room for
/// the art of one of them, the other stays an instance. The same goes for a group whose Transform effect
/// copies it with a raster effect, and for a repeat with an effect that holds both repeats.
#[test]
fn the_instances_in_a_groups_live_members_with_effects_share_one_total() {
    let doc = doc_with_symbols(vec![("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())]))]);
    let instance = |id: u64| with_effect(instance_of(id, "s"), offset_10());
    let nodes = crate::reshape::instance_art_nodes(&doc, &instance(6)).unwrap();
    let made = crate::reshape::own_effects_art(Some(&doc), &instance(6)).unwrap().count_with_masks() as u64;
    assert!(nodes > 0);
    let repeats = || vec![with_effect(one_cell(instance(6)), scaled(50.0)), with_effect(one_cell(instance(7)), scaled(50.0))];
    let group = || Node::group(NodeId(10), repeats().into_iter().map(Arc::new).collect());
    let scaled_group = || drawn_group(&doc, repeats(), scaled(50.0));
    let copied_group = || {
        let feathered = with_effect(group(), effect("stylize.feather", serde_json::json!({"radius": 5})));
        let copied = with_effect(feathered, effect("distort.transform", serde_json::json!({"moveH": 300, "copies": 1})));
        let t = crate::reshape::copied_container_raster_at(&copied).expect("the copies carry the feather");
        copied_container_source(Some(&doc), &copied, t, paints).2
    };
    let repeat = || crate::reshape(Some(&doc), &with_effect(one_cell(group()), scaled(50.0)), None).unwrap();
    let cases: [(&str, &dyn Fn() -> Node); 3] = [("scaled group", &scaled_group), ("copied group", &copied_group), ("repeat", &repeat)];
    for (what, drawn) in cases {
        // How many squares are drawn and how many instances are left.
        let with_room = |room: u64| {
            let (paths, instances, _) = paths_and_rest(&starting_with_placed_room(room, drawn));
            (paths.len(), instances)
        };
        assert_eq!(with_room(crate::SYMBOL_ART_MAX_NODES), (2, 0), "{what}: room for both");
        assert_eq!(with_room(made.max(nodes) + nodes - 1), (1, 1), "{what}: room for one");
    }
}

/// The same goes for a repeat, with an effect or without, that holds both repeats in the art of an instance
/// whose fill has an effect, on the canvas and in print.
#[test]
fn the_instances_in_live_objects_in_an_instances_art_share_one_total_on_the_canvas_and_in_print() {
    let own = |id: u64| with_effect(instance_of(id, "s"), offset_10());
    let repeats = [6, 7].map(|id| Arc::new(with_effect(one_cell(own(id)), scaled(50.0))));
    let plain = one_cell(Node::group(NodeId(10), repeats.into()));
    one_total_on_the_canvas_and_in_print("repeat with an effect", one_cell(with_effect(plain.clone(), scaled(50.0))));
    one_total_on_the_canvas_and_in_print("repeat without effects", plain);
}

/// Check that the two instances of symbol "s" in `art`, the art of an instance whose fill has an effect,
/// share one total.
fn one_total_on_the_canvas_and_in_print(holder: &str, art: Node) {
    let own = |id: u64| with_effect(instance_of(id, "s"), offset_10());
    let doc = doc_with_symbols(vec![("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())])), ("outer", art.clone())]);
    let mut host = instance_of(8, "outer");
    let mut fill = FillLayer::new(Paint::None);
    fill.effects = vec![offset_10()];
    host.appearance.items.push(AppearanceItem::Fill(fill));
    let canvas = || {
        let mut art = art.clone();
        crate::add_instance_row_effects(Some(&doc), &host, &mut art);
        art
    };
    let symbols = doc.symbol_boxes().quick();
    let print = || {
        let mut art = art.clone();
        let transfer = crate::InstanceEffectTransfer::new(&symbols);
        assert!(transfer.transfer_instance(&host, &mut art, &|_| true, &|_, _, _, _| None, &std::collections::HashSet::new()).is_some());
        art
    };
    let nodes = crate::reshape::instance_art_nodes(&doc, &own(6)).unwrap();
    let made = crate::reshape::own_effects_art(Some(&doc), &own(6)).unwrap().count_with_masks() as u64;
    assert!(nodes > 0);
    let cases: [(&str, &dyn Fn() -> Node); 2] = [("canvas", &canvas), ("print", &print)];
    for (what, drawn) in cases {
        // How many squares are drawn and how many instances are left.
        let with_room = |room: u64| {
            let (paths, instances, _) = paths_and_rest(&starting_with_placed_room(room, drawn));
            (paths.len(), instances)
        };
        assert_eq!(with_room(crate::SYMBOL_ART_MAX_NODES), (2, 0), "{holder}, {what}: room for both");
        assert_eq!(with_room(made.max(nodes) + nodes - 1), (1, 1), "{holder}, {what}: room for one");
    }
}

/// The images in the repeats of a repeat, with an effect or without, share one total too when an instance
/// of the symbol that holds it takes part in a Pathfinder operation: with room for the art of one image,
/// the other keeps its own effect.
#[test]
fn the_images_in_live_objects_in_a_symbol_share_one_total() {
    let plain = one_cell(Node::group(NodeId(10), images_in_repeats()));
    for (what, repeat) in [("with an effect", with_effect(plain.clone(), scaled(50.0))), ("without effects", plain)] {
        let doc = doc_with_symbols(vec![("outer", Node::group(NodeId(20), vec![Arc::new(repeat)]))]);
        let hook = |c: &Node| crate::outline_object(Some(&doc), c);
        let left = |room: u64| {
            let draw = || plain_instance_art(Some(&doc), &instance_of(8, "outer"), &hook, &SymbolNodes::default()).unwrap();
            images_and_effects(&starting_with_placed_room(room, draw))
        };
        assert_eq!(left(crate::SYMBOL_ART_MAX_NODES), (2, 0), "{what}: room for both");
        assert_eq!(left(room_for_one_image()), (2, 1), "{what}: room for one");
    }
}

/// The images in the repeats with effects of a repeat without geometry effects share one total when that
/// repeat has a raster effect, on the canvas, and when it is the art of an opacity mask that the effects
/// around the mask reshape, whether or not a limit is charged for the mask: with room for the art of one
/// image, the other keeps its own effect.
#[test]
fn the_images_in_the_live_members_of_a_plain_live_object_share_one_total() {
    let doc = doc_with_symbols(vec![]);
    let plain = one_cell(Node::group(NodeId(10), images_in_repeats()));
    let feathered = with_effect(plain.clone(), effect("stylize.feather", serde_json::json!({"radius": 5})));
    let raster = || crate::outline_art(Some(&doc), &feathered, None).unwrap();
    let mask = || crate::reshape::outlined_mask_art(Some(&doc), &plain, None);
    let charged_mask = || crate::reshape::outlined_mask_art(Some(&doc), &plain, Some(&|_| true));
    let cases: [(&str, &dyn Fn() -> Node); 3] = [("raster effect", &raster), ("mask", &mask), ("charged mask", &charged_mask)];
    for (what, drawn) in cases {
        let left = |room: u64| images_and_effects(&starting_with_placed_room(room, drawn));
        assert_eq!(left(crate::SYMBOL_ART_MAX_NODES), (2, 0), "{what}: room for both");
        assert_eq!(left(room_for_one_image()), (2, 1), "{what}: room for one");
    }
}

/// Images 6 and 7, each with an effect of its own in a repeat with an effect.
fn images_in_repeats() -> Vec<Arc<Node>> {
    let image = |id: u64| with_effect(image_node(id), offset_10());
    [6, 7].map(|id| Arc::new(with_effect(one_cell(image(id)), scaled(50.0)))).into()
}

/// How many images `n` holds, and how many geometry effects are left on objects in it.
fn images_and_effects(n: &Node) -> (usize, usize) {
    let mut images = 0;
    n.walk(&mut |c| images += usize::from(matches!(c.kind, NodeKind::Image(_))));
    (images, paths_and_rest(n).2)
}

/// Room for the art of one of [`images_in_repeats`] and not of a second.
fn room_for_one_image() -> u64 {
    let image = with_effect(image_node(6), offset_10());
    let nodes = crate::reshape::image_art_nodes(&image);
    assert!(nodes > 0);
    let made = crate::reshape::own_effects_art(Some(&doc_with_symbols(vec![])), &image).unwrap().count_with_masks() as u64;
    made.max(nodes) + nodes - 1
}

/// The images in the repeats with effects of a group with an effect share one total when the group takes
/// part in a Pathfinder operation, and so do those in a repeat without effects, those in the symbol of an
/// instance with an effect, and those in the symbols of the instances with effects in such a symbol: with
/// room for the art of one image, the other keeps its own effect.
#[test]
fn the_images_in_the_live_members_of_a_pathfinder_operand_share_one_total() {
    let image = |id: u64| with_effect(image_node(id), offset_10());
    let instance = |id: u64, symbol: &str| with_effect(instance_of(id, symbol), scaled(50.0));
    let doc = doc_with_symbols(vec![
        ("outer", Node::group(NodeId(20), images_in_repeats())),
        ("one", image(21)),
        ("two", image(22)),
        ("nested", Node::group(NodeId(23), vec![Arc::new(instance(24, "one")), Arc::new(instance(25, "two"))])),
    ]);
    let members = Node::group(NodeId(10), images_in_repeats());
    let cases = [
        ("repeat without effects", one_cell(members.clone())),
        ("group", with_effect(members, scaled(50.0))),
        ("instance", instance(8, "outer")),
        ("nested instances", instance(9, "nested")),
    ];
    let hook = |c: &Node| crate::outline_object(Some(&doc), c);
    for (what, operand) in &cases {
        let left = |room: u64| images_and_effects(&starting_with_placed_room(room, || shape_art(Some(&doc), operand, Some(&hook)).unwrap()));
        assert_eq!(left(crate::SYMBOL_ART_MAX_NODES), (2, 0), "{what}: room for both");
        assert_eq!(left(room_for_one_image()), (2, 1), "{what}: room for one");
    }
}

/// The same goes for the symbol instances with effects that evaluation leaves for a masked image in their
/// symbols, which run their effects after those around them: in the symbol of an instance, with an effect
/// or without, and in a group with an effect. The masked image has no effect of its own.
#[test]
fn the_images_in_the_instances_left_for_a_mask_share_one_total() {
    let instance = |id: u64, symbol: &str| with_effect(instance_of(id, symbol), scaled(50.0));
    let masked_beside = |id: u64| {
        let masked = masked_by(image_node(id), white_square(id + 1), true);
        Node::group(NodeId(id + 2), vec![Arc::new(masked), Arc::new(with_effect(image_node(id + 3), offset_10()))])
    };
    let pair = Node::group(NodeId(23), vec![Arc::new(instance(24, "one")), Arc::new(instance(25, "two"))]);
    let doc = doc_with_symbols(vec![("one", masked_beside(30)), ("two", masked_beside(40)), ("nested", pair.clone())]);
    let hook = |c: &Node| crate::outline_object(Some(&doc), c);
    for id in [24, 25] {
        let symbol = if id == 24 { "one" } else { "two" };
        assert!(stays_with_effects(Some(&doc), &instance(id, symbol), &mut HashMap::new()), "{symbol} stays for its mask");
    }
    let plain = || plain_instance_art(Some(&doc), &instance_of(9, "nested"), &hook, &SymbolNodes::default()).unwrap();
    let outer = || shape_art(Some(&doc), &instance(9, "nested"), Some(&hook)).unwrap();
    let group = || shape_art(Some(&doc), &with_effect(pair.clone(), scaled(50.0)), Some(&hook)).unwrap();
    let cases: [(&str, &dyn Fn() -> Node); 3] = [("instance without effects", &plain), ("instance", &outer), ("group", &group)];
    for (what, drawn) in cases {
        let left = |room: u64| images_and_effects(&starting_with_placed_room(room, drawn));
        assert_eq!(left(crate::SYMBOL_ART_MAX_NODES), (4, 0), "{what}: room for both");
        assert_eq!(left(room_for_one_image()), (4, 1), "{what}: room for one");
    }
}

/// The live objects that give the shapes for the own fill of a group share one total: with room for the
/// art of one image, no other is made. The compound shapes among them, whose areas the fill paints, count
/// apart: each has room for its image, and the live objects around one still share theirs.
#[test]
fn the_images_in_the_live_members_of_a_painted_group_share_one_total() {
    let doc = doc_with_symbols(vec![]);
    let image = |id: u64| with_effect(image_node(id), offset_10());
    let [first, second] = [6, 7].map(|id| Arc::new(one_cell(with_effect(one_cell(image(id)), scaled(50.0)))));
    let compound = |id: u64| {
        let member = with_effect(Node::group(NodeId(id), vec![Arc::new(image(id + 1))]), scaled(50.0));
        let mut shape = Node::group(NodeId(id + 2), vec![Arc::new(member)]);
        shape.extras_mut().compound_shape = true;
        Arc::new(shape)
    };
    let one = crate::reshape::own_effects_art(Some(&doc), &image(6)).unwrap().count_with_masks() as u64;
    assert!(one > 0);
    for (what, members, both, with_room_for_one) in [
        ("live objects", vec![first.clone(), second.clone()], 2, 1),
        ("compound shapes", vec![compound(40), compound(50)], 2, 2),
        ("live objects around a compound shape", vec![first, compound(40), second], 3, 2),
    ] {
        let mut group = Node::group(NodeId(11), members);
        group.appearance = black().into();
        // How many objects the art of the images has.
        let made = |room: u64| {
            let before = PlacedTotal::placed().1;
            starting_with_placed_room(room, || member_shapes(Some(&doc), &group));
            PlacedTotal::placed().1 - before
        };
        assert_eq!(made(crate::SYMBOL_ART_MAX_NODES), both * one, "{what}: room for all");
        assert_eq!(made(room_for_one_image()), with_room_for_one * one, "{what}: room for one");
    }
}

/// A compound shape with an effect whose area is refused is drawn as a group instead, and the images that
/// the refused area drew give their room back: with room for the art of one image, the image in a repeat
/// takes its effect. The area is refused for the symbol art of the instance above the repeat.
#[test]
fn the_images_of_a_refused_compound_area_give_their_room_back() {
    let doc = doc_with_symbols(vec![("s", square_at_100())]);
    let repeat = with_effect(one_cell(with_effect(image_node(6), offset_10())), scaled(50.0));
    let mut shape = with_effect(Node::group(NodeId(10), vec![Arc::new(repeat), Arc::new(instance_of(7, "s"))]), scaled(50.0));
    shape.extras_mut().compound_shape = true;
    let hook = |c: &Node| crate::outline_object(Some(&doc), c);
    let nodes = SymbolNodes::default();
    nodes.restart_with(0);
    let art = starting_with_placed_room(room_for_one_image(), || shape_art_in(Some(&doc), &shape, Some(&hook), &nodes)).unwrap();
    assert!(nodes.spent(), "the area is refused");
    assert_eq!(images_and_effects(&art), (1, 0));
}

/// The images in the live objects that a distorted Repeater with a raster effect copies share one total
/// with the art its boundary's effects reshape, on the canvas and in a symbol whose instance takes part in
/// a Pathfinder operation: with room for the art of one image, the others keep their own effect.
#[test]
fn the_images_in_the_live_members_of_a_distorted_repeater_share_one_total() {
    let copied = Node::group(NodeId(10), images_in_repeats());
    let boundary = Node::path(NodeId(31), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), black());
    let mut spec = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(copied)], Arc::new(boundary));
    let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    grid.distorted = true;
    let effects = vec![effect("distort.transform", serde_json::json!({"moveH": 20}))];
    grid.boundary_distortion = Some(Box::new(vectorcraft_doc::repeater::BoundaryDistortion { outline: None, effects }));
    let repeater = Node::new(NodeId(30), NodeKind::Repeat(spec));
    let feathered = with_effect(repeater, effect("stylize.feather", serde_json::json!({"radius": 5})));
    let doc = doc_with_symbols(vec![("outer", Node::group(NodeId(20), vec![Arc::new(feathered.clone())]))]);
    let hook = |c: &Node| crate::outline_object(Some(&doc), c);
    let canvas = || crate::outline_art(Some(&doc), &feathered, None).unwrap();
    let operand = || plain_instance_art(Some(&doc), &instance_of(8, "outer"), &hook, &SymbolNodes::default()).unwrap();
    let cases: [(&str, &dyn Fn() -> Node); 2] = [("canvas", &canvas), ("Pathfinder operand", &operand)];
    for (what, drawn) in cases {
        let (images, left) = images_and_effects(&starting_with_placed_room(crate::SYMBOL_ART_MAX_NODES, drawn));
        assert!(images >= 2, "{what}: {images} images");
        assert_eq!(left, 0, "{what}: room for all");
        assert_eq!(images_and_effects(&starting_with_placed_room(room_for_one_image(), drawn)), (images, images - 1), "{what}: room for one");
    }
}

/// Groups that share one total of placed art count the members they visit apart: a group drawn after
/// others have visited as many members as one may still applies its member's own effect.
#[test]
fn groups_that_share_one_total_of_placed_art_count_their_members_apart() {
    let _total = PlacedTotal::enter().unwrap();
    DRAWN.with(|d| d.set((d.get().0, crate::SYMBOL_ART_MAX_NODES)));
    let mut group = Node::group(NodeId(10), vec![Arc::new(with_effect(square_at_100(), offset_10()))]);
    members_as_drawn(None, &mut group);
    assert_eq!(paths_and_rest(&group).2, 0, "the member's own effect is applied");
}

/// The members of an instance's art do not count toward the members that a group's effects visit: with
/// visits left for the instance and the path after it, both take their own effects first, and with
/// one fewer the path does not.
#[test]
fn the_members_of_an_instances_art_are_counted_apart_from_its_groups() {
    let squares = (21..29).map(|id| {
        let mut n = square_at_100();
        n.id = NodeId(id);
        Arc::new(n)
    });
    let doc = doc_with_symbols(vec![("s", Node::group(NodeId(20), squares.collect()))]);
    let members = || vec![with_effect(instance_of(6, "s"), offset_10()), with_effect(square_at_100(), offset_10())];
    let left = |visits: u64| {
        let art = with_members_left(visits, || drawn_group(&doc, members(), scaled(50.0)));
        art.children()
            .unwrap()
            .iter()
            .map(|c| {
                let (paths, instances, effects) = paths_and_rest(c);
                (paths.len(), instances, effects)
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(left(2), [(8, 0, 0), (1, 0, 0)]);
    assert_eq!(left(1), [(8, 0, 0), (1, 0, 1)]);
}

/// An instance's own effects reshape the objects and the raised part of an Intertwine group in its
/// symbol, itself the symbol's art or in groups, also in another Intertwine group, as those of the plain
/// group of its art, after the group's own effects and without its Pathfinder effect. So does a
/// Transform effect that copies the art with the shadow listed before it. An Intertwine group that is
/// hidden stays.
#[test]
fn an_instances_own_effect_reaches_an_intertwine_group_in_its_symbol() {
    let moved = |x: f64, y: f64| effect("distort.transform", serde_json::json!({"moveH": x, "moveV": y}));
    let mut back = square_at_100();
    back.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(150.0, 150.0, 200.0, 200.0))));
    let front = Node::path(NodeId(2), shapes::rectangle(Rect::new(150.0, 150.0, 250.0, 250.0)), black());
    let mut woven = Node::new(NodeId(3), NodeKind::Intertwine { children: vec![Arc::new(back), Arc::new(front)] });
    woven.appearance.effects = vec![moved(0.0, 40.0), effect("pathfinder.add", serde_json::json!({}))];
    let grouped = Node::group(NodeId(4), vec![Arc::new(Node::group(NodeId(5), vec![Arc::new(woven.clone())]))]);
    let nested = Node::new(NodeId(6), NodeKind::Intertwine { children: vec![Arc::new(woven.clone())] });
    let drawn_with = |art: &Node, own: Vec<Effect>| {
        let doc = doc_with_symbols(vec![("s", art.clone())]);
        let art = crate::reshape(Some(&doc), &own.into_iter().fold(instance_of(7, "s"), with_effect), Some(art)).unwrap();
        let mut live = 0;
        art.walk(&mut |c| live += usize::from(vectorcraft_doc::live::is_live(c)));
        (paths_and_rest(&art).0, live)
    };
    let drawn = |art: &Node| drawn_with(art, vec![moved(30.0, 0.0)]);
    // The two squares, the area of the raised part and the copy of the first square that it clips.
    let at = |x: f64, y: f64, size: f64| Rect::new(x + 30.0, y + 40.0, x + size + 30.0, y + size + 40.0);
    let want = [at(100.0, 100.0, 100.0), at(150.0, 150.0, 100.0), at(150.0, 150.0, 50.0), at(100.0, 100.0, 100.0)];
    for (what, art) in [("the symbol's art", &woven), ("in groups", &grouped), ("in another one", &nested)] {
        let (paths, live) = drawn(art);
        assert_eq!((paths.len(), live), (4, 0), "{what}");
        for (path, want) in paths.iter().zip(want) {
            let off = [path.x0 - want.x0, path.y0 - want.y0, path.x1 - want.x1, path.y1 - want.y1];
            assert!(off.iter().all(|d| d.abs() < 1e-6), "{what}: {path:?}, not {want:?}");
        }
    }
    // The copy, 30 pt to the right, draws the same four paths there as the original does in place.
    let copying = effect("distort.transform", serde_json::json!({"moveH": 30, "copies": 1}));
    let (paths, live) = drawn_with(&woven, vec![effect("stylize.dropShadow", serde_json::json!({})), copying]);
    assert_eq!((paths.len(), live), (8, 0), "copies");
    let copies = |want: Rect| paths.iter().filter(|p| (p.origin() - want.origin()).hypot() + (p.width() - want.width()).abs() < 1e-6).count();
    let in_place = want.map(|r| r - craft_geom::Vec2::new(30.0, 0.0));
    assert_eq!((want.map(copies), in_place.map(copies)), ([2, 1, 1, 2], [2, 1, 1, 2]), "{paths:?}");
    let hidden = Node::group(NodeId(4), vec![Arc::new(Node { visible: false, ..woven })]);
    assert_eq!(drawn(&hidden).1, 1, "a hidden one");
}

/// Under an instance's own effect, an Intertwine group in its symbol keeps its URL, knocks out none of
/// its parts and no solids of its 3D effect, as it draws as one element whatever its Knockout Group
/// is, and takes part in the compound shape that holds it as its members.
#[test]
fn an_intertwine_group_under_an_instances_effect_stays_what_it_is() {
    use vectorcraft_doc::Knockout;
    let front = Node::path(NodeId(2), shapes::rectangle(Rect::new(150.0, 100.0, 250.0, 200.0)), black());
    let mut woven = Node::new(NodeId(3), NodeKind::Intertwine { children: vec![Arc::new(front)] });
    woven.edit_attrs(|a| a.url = "https://example.com/".into());
    woven.knockout = Knockout::On;
    let drawn = |art: Node| {
        let moved = effect("distort.transform", serde_json::json!({"moveH": 30}));
        crate::reshape(Some(&doc_with_symbols(vec![("s", art.clone())])), &with_effect(instance_of(7, "s"), moved), Some(&art)).unwrap()
    };
    let kept = |art: Node| {
        let mut found = None;
        drawn(art).walk(&mut |c| {
            if c.id == NodeId(3) && found.is_none() {
                found = Some((c.extras().attrs.as_ref().map(|a| a.url.clone()), c.knockout));
            }
        });
        found.unwrap()
    };
    let url = Some("https://example.com/".to_string());
    assert_eq!(kept(woven.clone()), (url.clone(), Knockout::Off), "without effects");
    assert_eq!(kept(with_effect(woven.clone(), scaled(50.0))), (url.clone(), Knockout::Off), "with a Transform effect");
    assert_eq!(kept(with_effect(woven.clone(), effect(crate::solids::EXTRUDE, serde_json::json!({})))), (url, Knockout::Off), "with a solid");

    let mut shape = Node::group(NodeId(4), vec![Arc::new(square_at_100()), Arc::new(woven)]);
    shape.extras_mut().compound_shape = true;
    let (paths, _, _) = paths_and_rest(&drawn(shape));
    // The square, 100 pt wide, united with the group's object.
    assert_eq!(paths.len(), 1, "{paths:?}");
    assert!((paths[0].x0 - 130.0).abs() < 1e-6 && (paths[0].width() - 150.0).abs() < 1e-6, "{paths:?}");
}

/// A group's Transform effect moves and scales what a blend in an instance's symbol draws with the rest
/// of the instance's art. The instance's own Offset Path reshapes the square beside the blend and each of
/// the blend's steps first.
#[test]
fn a_groups_effect_reaches_a_blend_in_the_symbol_of_an_instance_with_its_own_effect() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec};
    let key = |id: u64, x: f64| {
        let rect = Rect::new(x, 300.0, x + 40.0, 340.0);
        Arc::new(Node::path(NodeId(id), shapes::rectangle(rect), black()))
    };
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
    let blend = Node::new(NodeId(30), NodeKind::Blend { children: vec![key(31, 100.0), key(32, 300.0)], spec });
    let doc = doc_with_symbols(vec![("s", Node::group(NodeId(20), vec![Arc::new(square_at_100()), Arc::new(blend)]))]);
    let art = drawn_group(&doc, vec![with_effect(instance_of(6, "s"), offset_10())], scaled(50.0));
    art.walk(&mut |c| assert!(!vectorcraft_doc::live::is_live(c), "the blend is evaluated"));
    let (mut paths, instances, effects) = paths_and_rest(&art);
    assert_eq!((instances, effects), (0, 0));
    assert_eq!(paths.len(), 4);
    // The square, offset to 120 pt, comes first in the art. The three steps, each offset to 60 pt, are 100
    // pt apart.
    let square = paths.remove(0);
    assert!((square.width() - 60.0).abs() < 1e-6, "{square:?}");
    paths.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    let [first, step, last] = paths[..] else { panic!("three steps, not {paths:?}") };
    for key in [first, step, last] {
        assert!((key.width() - 30.0).abs() < 1e-6, "{key:?}");
    }
    let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
    assert!(near(first.x0, square.x0) && near(step.x0 - first.x0, 50.0) && near(last.x0 - step.x0, 50.0), "{square:?}, {paths:?}");
}

/// Two 40 pt squares 200 pt apart, with one step between them.
fn squares_blend(id: u64) -> Node {
    use vectorcraft_doc::{BlendSpacing, BlendSpec};
    let key = |id: u64, x: f64| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 300.0, x + 40.0, 340.0)), black()));
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
    Node::new(NodeId(id), NodeKind::Blend { children: vec![key(id + 1, 100.0), key(id + 2, 300.0)], spec })
}

/// How many live objects `n` holds, itself included.
fn live_objects(n: &Node) -> usize {
    let mut live = 0;
    n.walk(&mut |c| live += usize::from(vectorcraft_doc::live::is_live(c)));
    live
}

/// `n`, an instance of the symbol "s" with `art`, as the canvas draws it.
fn drawn_instance_of(art: &Node, n: &Node) -> Node {
    crate::reshape(Some(&doc_with_symbols(vec![("s", art.clone())])), n, Some(art)).unwrap()
}

/// The region of the single clip group in `art`, with its live objects evaluated.
fn drawn_clip_region(art: &Node) -> (BezPath, FillRule) {
    let mut groups = vec![];
    art.walk(&mut |c| groups.extend(c.clips().then(|| c.children().unwrap()[0].clone())));
    let [clip] = &groups[..] else { panic!("one clip group, not {groups:?}") };
    assert_eq!(live_objects(clip), 0);
    crate::clip_outline(clip).unwrap()
}

/// An instance's Offset Path, Warp or Transform reshapes a blend, an envelope, a repeat and a gradient
/// mesh in its symbol as it does in a group with the same effect, after their own effects, also in a
/// group of the symbol, and the instance is as large as that group.
#[test]
fn an_instances_own_effect_reaches_the_live_objects_in_its_symbol() {
    use vectorcraft_doc::live::{GradientMesh, MeshAppearance};

    let moved = || effect("distort.transform", serde_json::json!({"moveH": 30}));
    let square = shapes::rectangle(Rect::new(300.0, 300.0, 340.0, 340.0));
    let mesh = GradientMesh::for_path(&square, 1, 1, Color::BLACK, MeshAppearance::Flat, 0.0).unwrap();
    let live = [
        ("a blend", squares_blend(30)),
        ("a blend with its own effect", with_effect(squares_blend(30), offset_10())),
        ("an envelope", arc_envelope(41, square_at_100())),
        ("a repeat", one_cell(square_at_100())),
        ("a blend in a repeat", one_cell(squares_blend(30))),
        ("a gradient mesh", Node::new(NodeId(30), NodeKind::Mesh(mesh))),
    ];
    for (what, live) in live {
        let art = Node::group(NodeId(20), vec![Arc::new(square_at_100()), Arc::new(live.clone())]);
        for e in [offset_10(), effect("warp.arc", serde_json::json!({"bend": 40.0})), scaled(50.0), moved()] {
            let id = e.id.clone();
            let want = drawn_group(&doc_with_symbols(vec![]), vec![art.clone()], e.clone());
            let plain = crate::reshape::outlined_members(None, &Node::group(NodeId(10), vec![Arc::new(art.clone())]));
            let nested = Node::group(NodeId(23), vec![Arc::new(art.clone())]);
            for (place, symbol) in [("in the symbol", &art), ("in a group of the symbol", &nested)] {
                let got = drawn_instance_of(symbol, &with_effect(instance_of(6, "s"), e.clone()));
                assert_eq!(live_objects(&got), 0, "{what} {place}, {id}");
                let (got, want, plain) = (paths_and_rest(&got).0, paths_and_rest(&want).0, paths_and_rest(&plain).0);
                assert_eq!((got.len(), plain.len()), (want.len(), want.len()), "{what} {place}, {id}");
                assert!(want.len() > 1, "{what}: {want:?}");
                for ((got, want), plain) in got.iter().zip(&want).zip(&plain) {
                    assert!(near(*got, *want), "{what} {place}, {id}: {got:?}, not {want:?}");
                    assert!(!near(*got, *plain), "{what} {place}, {id}: {got:?} is reshaped");
                }
            }
            let doc = doc_with_symbols(vec![("s", art.clone())]);
            let bounds = |n: &Node| crate::preview::visual_bounds(&doc.symbol_boxes(), n).unwrap();
            let instance = bounds(&with_effect(instance_of(6, "s"), e.clone()));
            let group = bounds(&with_effect(Node::group(NodeId(9), vec![Arc::new(art.clone())]), e));
            assert!(near(instance, group), "{what}, {id}: {instance:?}, not {group:?}");
        }
    }
}

/// An instance without effects keeps the live objects in its symbol, and under an instance's Offset Path
/// a hidden one stays, one in a compound shape is for that shape to evaluate, and a clipping path that
/// is a blend clips to its steps, each offset, as in a group with the same effect.
#[test]
fn an_instances_own_effect_leaves_hidden_live_objects_and_shapes_clipping_ones() {
    let doc = doc_with_symbols(vec![("s", squares_blend(30))]);
    assert!(crate::reshape(Some(&doc), &instance_of(6, "s"), Some(&squares_blend(30))).is_none());
    let offset = |art: Node| drawn_instance_of(&art, &with_effect(instance_of(6, "s"), offset_10()));
    let hidden = Node { visible: false, ..squares_blend(30) };
    let art = offset(Node::group(NodeId(20), vec![Arc::new(square_at_100()), Arc::new(hidden)]));
    assert_eq!(live_objects(&art), 1);

    let mut shape = Node::group(NodeId(20), vec![Arc::new(square_at_100()), Arc::new(squares_blend(30))]);
    shape.extras_mut().compound_shape = true;
    let area = offset(shape).geometric_bounds().unwrap();
    assert!(near(area, Rect::new(90.0, 90.0, 350.0, 350.0)), "{area:?}");

    let under = Node::path(NodeId(5), shapes::rectangle(Rect::new(100.0, 250.0, 200.0, 400.0)), black());
    let clipped = Node::new(NodeId(20), NodeKind::Group { children: vec![Arc::new(squares_blend(30)), Arc::new(under)], clip: true });
    let (group_clip, _) = drawn_clip_region(&drawn_group(&doc_with_symbols(vec![]), vec![clipped.clone()], offset_10()));
    let (symbol_clip, rule) = drawn_clip_region(&offset(clipped));
    let in_group = craft_geom::Shape::bounding_box(&group_clip);
    let in_symbol = craft_geom::Shape::bounding_box(&symbol_clip);
    assert!(near(in_symbol, in_group), "{in_symbol:?}, not {in_group:?}");
    // The steps, from x 100 to 340 and y 300 to 340, each offset by 10 pt.
    assert!(near(in_symbol, Rect::new(90.0, 290.0, 350.0, 350.0)), "{in_symbol:?}");

    // The clip includes the middle step's offset margin and leaves both gaps open.
    let contains = |x| craft_geom::hit::fill_contains(&symbol_clip, rule, Point::new(x, 320.0));
    assert!(contains(195.0), "the clip includes the middle step's offset margin");
    assert!(!contains(170.0), "the clip leaves the gap before the middle step open");
    assert!(!contains(270.0), "the clip leaves the gap after the middle step open");
}

/// Under an instance's Offset Path, a clipping path that groups a compound shape with a blend clips to
/// both: the hole of the shape shrinks, and each step of the blend grows.
#[test]
fn a_blend_beside_a_compound_shape_in_a_clipping_path_takes_an_instances_effect() {
    let mut front = Node::path(NodeId(2), shapes::rectangle(Rect::new(125.0, 125.0, 175.0, 175.0)), black());
    front.extras_mut().shape_mode = ShapeMode::Subtract;
    let ring = compound_of(22, vec![Arc::new(square_at_100()), Arc::new(front)]);
    let clip = Node::group(NodeId(23), vec![Arc::new(ring), Arc::new(squares_blend(30))]);
    let under = Node::path(NodeId(5), shapes::rectangle(Rect::new(80.0, 80.0, 360.0, 360.0)), black());
    let clipped = Node::new(NodeId(20), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(under)], clip: true });
    let (path, rule) = drawn_clip_region(&drawn_instance_of(&clipped, &with_effect(instance_of(6, "s"), offset_10())));
    let contains = |x, y| craft_geom::hit::fill_contains(&path, rule, Point::new(x, y));
    assert!(contains(130.0, 150.0) && !contains(150.0, 150.0), "the hole shrinks by 10 pt on each side");
    assert!(contains(195.0, 320.0) && !contains(170.0, 320.0), "the middle step grows by 10 pt on each side");
}

/// Under an instance's Offset Path, a blend that subtracts in a compound shape still cuts holes in the
/// region when that shape is a clipping path.
#[test]
fn a_compound_clip_under_an_instances_effect_keeps_its_subtracting_blend() {
    let back = Node::path(NodeId(21), shapes::rectangle(Rect::new(90.0, 290.0, 350.0, 350.0)), black());
    let mut front = squares_blend(30);
    front.extras_mut().shape_mode = ShapeMode::Subtract;
    let clip = compound_of(22, vec![Arc::new(back), Arc::new(front)]);
    let under = Node::path(NodeId(5), shapes::rectangle(Rect::new(80.0, 280.0, 360.0, 360.0)), black());
    let clipped = Node::new(NodeId(20), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(under)], clip: true });
    let offset = effect("path.offsetPath", serde_json::json!({"offset": 2}));
    let (path, rule) = drawn_clip_region(&drawn_instance_of(&clipped, &with_effect(instance_of(6, "s"), offset)));
    let contains = |x| craft_geom::hit::fill_contains(&path, rule, Point::new(x, 320.0));
    assert!(!contains(220.0), "the middle step cuts a hole");
    assert!(contains(170.0), "the gap before the middle step stays inside");
}

/// Image `id` of 10 by 10 pixels, with its corners at the corners of a quadrilateral from (100, 100) to
/// (200, 200) that is no parallelogram.
fn distorted_image(id: u64) -> Node {
    let mut image = image_node(id);
    let corners = [(100.0, 100.0), (200.0, 120.0), (180.0, 200.0), (110.0, 190.0)].map(|(x, y)| Point::new(x, y));
    image.set_image_corners(corners).unwrap();
    assert!(image.is_distorted_image());
    image
}

/// Clip group 20, in which `clip` clips a black square.
fn clipped_by(clip: Node) -> Node {
    let under = Node::path(NodeId(5), shapes::rectangle(Rect::new(80.0, 80.0, 360.0, 360.0)), black());
    Node::new(NodeId(20), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(under)], clip: true })
}

/// The clipping path of the outermost clip group in `art`.
fn outer_clip(art: &Node) -> Node {
    let mut clip = None;
    art.walk(&mut |c| {
        if clip.is_none() && c.clips() {
            clip = c.clipping_path().map(|clip| Node::clone(clip));
        }
    });
    clip.expect("a clip group")
}

/// The bounds and the area of the region that the outermost clip group in `art` clips to.
fn outer_region(art: &Node) -> (Rect, f64) {
    let (path, _) = crate::clip_outline(&outer_clip(art)).unwrap();
    (craft_geom::Shape::bounding_box(&path), craft_geom::Shape::area(&path).abs())
}

/// A distorted image in the clipping path of a symbol's art gives the region that it gives in a group with
/// the instance's effect: alone, beside a compound shape, inside a nested clip group, and in a clip group
/// that is itself the clipping path.
#[test]
fn a_distorted_image_that_clips_takes_an_instances_effect_as_in_a_group() {
    let ring = || {
        let mut front = Node::path(NodeId(2), shapes::rectangle(Rect::new(325.0, 125.0, 335.0, 175.0)), black());
        front.extras_mut().shape_mode = ShapeMode::Subtract;
        let back = Node::path(NodeId(1), shapes::rectangle(Rect::new(300.0, 100.0, 360.0, 200.0)), black());
        compound_of(22, vec![Arc::new(back), Arc::new(front)])
    };
    let beside = Node::group(NodeId(23), vec![Arc::new(ring()), Arc::new(distorted_image(30))]);
    let nested = Node::group(NodeId(24), vec![Arc::new(clipped_by(distorted_image(30)))]);
    let doc = doc_with_symbols(vec![]);
    let alone = clipped_by(distorted_image(30));
    let mut clip = clipped_by(distorted_image(30));
    clip.id = NodeId(25);
    let cases = [("alone", alone), ("beside a compound shape", clipped_by(beside)), ("nested", nested), ("a clip group clips", clipped_by(clip))];
    for (what, art) in cases {
        let (frame, _) = outer_region(&art);
        for e in [offset_10(), effect("warp.arc", serde_json::json!({"bend": 40.0}))] {
            let (bounds, area) = outer_region(&drawn_instance_of(&art, &with_effect(instance_of(6, "s"), e.clone())));
            let (group_bounds, group_area) = outer_region(&drawn_group(&doc, vec![art.clone()], e.clone()));
            assert!(near(bounds, group_bounds), "{what}, {}: {bounds:?}, not {group_bounds:?}", e.id);
            assert!((area - group_area).abs() < 1e-3 * group_area, "{what}, {}: {area}, not {group_area}", e.id);
            assert!(!near(bounds, frame), "{what}, {}: the effect reshapes the frame", e.id);
        }
    }
}

/// A distorted image that does not clip stays an image under an instance's Offset Path, and so does one that
/// clips when the generation budget has no room for the art that draws it.
#[test]
fn other_distorted_images_stay_images_under_an_instances_effect() {
    use vectorcraft_doc::live::with_generation_budget;

    let instance = with_effect(instance_of(6, "s"), offset_10());
    let member = Node::group(NodeId(20), vec![Arc::new(square_at_100()), Arc::new(distorted_image(30))]);
    let mut images = 0;
    drawn_instance_of(&member, &instance).walk(&mut |c| images += usize::from(c.is_distorted_image()));
    assert_eq!(images, 1);

    let refused = with_generation_budget(0, || drawn_instance_of(&clipped_by(distorted_image(30)), &instance));
    assert!(outer_clip(&refused).is_distorted_image());
}

/// Under an instance's Offset Path, a distorted image that is a clipping path, or a member of one at any
/// depth, keeps its URL, slice options and text wrap options once, on the art that takes its place. So
/// does one in a group with an Offset Path of its own.
#[test]
fn a_distorted_image_that_clips_keeps_its_url_and_text_wrap_once() {
    let url = "https://example.com/";
    let wrap = vectorcraft_doc::TextWrap { offset: 9.0, invert: true };
    let mut image = distorted_image(30);
    image.edit_attrs(|a| a.url = url.into());
    image.extras_mut().wrap = Some(wrap);
    image.extras_mut().slice = Some(Box::new(SliceOptions { alt: "A mark".into(), ..Default::default() }));
    let member = Node::group(NodeId(23), vec![Arc::new(image.clone())]);
    let offset = with_effect(member.clone(), offset_10());
    let nested = with_effect(Node::group(NodeId(24), vec![Arc::new(member.clone())]), offset_10());
    let instance = with_effect(instance_of(6, "s"), offset_10());
    let cases = [
        ("a clipping path", 0, image),
        ("a member of one", 1, member),
        ("a member of a group with an effect", 1, offset),
        ("a member of a group in a group with an effect", 2, nested),
    ];
    for (what, depth, clip) in cases {
        let art = drawn_instance_of(&clipped_by(clip), &instance);
        let mut images = 0;
        let mut urls = vec![];
        let mut wraps = vec![];
        let mut slices = vec![];
        art.walk(&mut |c| {
            images += usize::from(c.is_distorted_image());
            urls.extend(c.url().map(str::to_owned));
            wraps.extend(c.extras().wrap);
            slices.extend(c.extras().slice.as_ref().map(|slice| slice.alt.clone()));
        });
        assert_eq!(slices, ["A mark"], "{what}");
        assert_eq!(images, 0, "{what}");
        assert_eq!(urls, [url], "{what}");
        assert_eq!(wraps, [wrap], "{what}");
        let clip = outer_clip(&art);
        let mut place = &clip;
        for _ in 0..depth {
            place = &place.children().unwrap()[0];
        }
        assert_eq!(place.url(), Some(url), "{what}");
        assert_eq!(place.extras().wrap, Some(wrap), "{what}");
    }
}

/// A group with an Offset Path of its own in a symbol stays whole when the generation budget refuses the
/// distorted image that clips in it.
#[test]
fn a_groups_own_effect_in_a_symbol_keeps_a_refused_distorted_image() {
    use vectorcraft_doc::live::{MAX_GENERATED, with_generation_budget};

    let offset = with_effect(Node::group(NodeId(21), vec![Arc::new(clipped_by(distorted_image(30)))]), offset_10());
    let symbol = Node::group(NodeId(22), vec![Arc::new(offset)]);
    let instance = with_effect(instance_of(6, "s"), offset_10());
    for (limit, kept) in [(0, 1), (MAX_GENERATED, 0)] {
        let art = with_generation_budget(limit, || drawn_instance_of(&symbol, &instance));
        let (mut images, mut effects) = (0, 0);
        art.walk(&mut |c| {
            images += usize::from(c.is_distorted_image());
            effects += c.appearance.effects.len();
        });
        assert_eq!((images, effects), (kept, kept), "a limit of {limit} objects");
    }
}

/// A blend inside a nested clip group takes the instance's Offset Path with either clipping shape.
#[test]
fn a_blend_inside_a_nested_clip_group_takes_an_instances_effect() {
    let left = Node::path(NodeId(21), shapes::rectangle(Rect::new(80.0, 280.0, 250.0, 360.0)), black());
    let right = Node::path(NodeId(22), shapes::rectangle(Rect::new(200.0, 280.0, 360.0, 360.0)), black());
    let shape = compound_of(23, vec![Arc::new(left), Arc::new(right)]);
    let rect = Node::path(NodeId(23), shapes::rectangle(Rect::new(80.0, 280.0, 360.0, 360.0)), black());
    for clip in [shape, rect] {
        let nested = Node::new(NodeId(24), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(squares_blend(30))], clip: true });
        let under = Node::path(NodeId(25), shapes::rectangle(Rect::new(60.0, 260.0, 380.0, 380.0)), black());
        let clipped = Node::new(NodeId(20), NodeKind::Group { children: vec![Arc::new(nested), Arc::new(under)], clip: true });
        let art = drawn_instance_of(&clipped, &with_effect(instance_of(6, "s"), offset_10()));
        assert_eq!(live_objects(&art), 0);
        let paths = paths_and_rest(&art).0;
        assert_eq!(paths.iter().filter(|p| (p.width() - 60.0).abs() < 1e-6).count(), 3, "{paths:?}");
    }
}

/// A hidden blend in a plain group used as a clipping path leaves the generation budget for the visible blend.
#[test]
fn a_hidden_blend_in_a_clipping_path_leaves_room_for_the_visible_blend() {
    use vectorcraft_doc::live::{MAX_GENERATED, generation_left, is_live, with_generation_budget};

    let instance = with_effect(instance_of(6, "s"), offset_10());
    let visible = squares_blend(30);
    let one_blend = with_generation_budget(MAX_GENERATED, || {
        drawn_instance_of(&visible, &instance);
        MAX_GENERATED - generation_left().unwrap()
    });

    let mut hidden = squares_blend(40);
    hidden.visible = false;
    let clip = Node::group(NodeId(23), vec![Arc::new(hidden), Arc::new(visible)]);
    let under = Node::path(NodeId(25), shapes::rectangle(Rect::new(60.0, 260.0, 380.0, 380.0)), black());
    let clipped = Node::new(NodeId(20), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(under)], clip: true });
    let art = with_generation_budget(one_blend, || drawn_instance_of(&clipped, &instance));
    let mut live = vec![];
    art.walk(&mut |c| {
        if is_live(c) {
            live.push((c.id, c.visible));
        }
    });
    assert_eq!(live, [(NodeId(40), false)]);
    let paths = paths_and_rest(&art).0;
    assert_eq!(paths.iter().filter(|p| (p.width() - 60.0).abs() < 1e-6).count(), 3, "{paths:?}");
}

/// Under an instance's own effect or its perspective, and the effects of its fill and stroke, the stroke that
/// an envelope with Distort Appearance outlines takes the effect of the stroke, also in an Intertwine group.
/// A repeat keeps its URL.
#[test]
fn an_instances_stroke_effect_reaches_the_strokes_that_an_envelope_outlines() {
    let mut square = square_at_100();
    square.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 4.0)));
    let mut envelope = arc_envelope(41, square);
    let NodeKind::Envelope { options, .. } = &mut envelope.kind else { panic!("an envelope") };
    options.distort_appearance = true;
    let moved = |x: f64, y: f64| effect("distort.transform", serde_json::json!({"moveH": x, "moveV": y}));
    let drawn = |holder: NodeKind, stroke_by: f64, plane: bool| {
        let mut n = if plane { on_plane(instance_of(6, "s")) } else { with_effect(instance_of(6, "s"), moved(5.0, 0.0)) };
        let mut fill = FillLayer::new(Paint::None);
        fill.effects.push(moved(0.0, 30.0));
        let mut stroke = StrokeLayer::new(Paint::None, 1.0);
        stroke.effects.push(moved(0.0, stroke_by));
        n.appearance.items = vec![AppearanceItem::Fill(fill), AppearanceItem::Stroke(stroke)];
        // The vertical moves that each path takes from the fill and the stroke of the instance. The outline
        // of the stroke is a compound path, whose members have no fill or stroke of their own.
        let mut moves = vec![];
        let symbol = Node::new(NodeId(20), holder);
        crate::reshape::as_art(Some(&doc_with_symbols(vec![("s", symbol.clone())])), &n, Some(&symbol)).unwrap().walk(&mut |c| {
            assert!(!c.extras().outlined_text_stroke, "no mark is left");
            if matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && !c.appearance.items.is_empty() {
                let effects = c.appearance.items.iter().flat_map(|i| i.effects());
                moves.push(effects.filter_map(|e| e.params["moveV"].as_f64()).sum::<f64>());
            }
        });
        moves
    };
    let holders = [
        ("a group", NodeKind::Group { children: vec![Arc::new(envelope.clone())], clip: false }),
        ("an Intertwine group", NodeKind::Intertwine { children: vec![Arc::new(envelope)] }),
    ];
    for (what, holder) in holders {
        for plane in [false, true] {
            let moves = drawn(holder.clone(), 70.0, plane);
            // The square that sizes the envelope has only a fill.
            assert_eq!(moves, [30.0, 30.0, 70.0], "{what}, in perspective: {plane}");
        }
    }

    let mut repeat = one_cell(square_at_100());
    repeat.edit_attrs(|a| a.url = "https://example.com/".into());
    let art = drawn_instance_of(&Node::group(NodeId(20), vec![Arc::new(repeat)]), &with_effect(instance_of(6, "s"), offset_10()));
    let mut urls = vec![];
    art.walk(&mut |c| urls.extend(c.extras().attrs.as_ref().map(|a| a.url.clone())));
    assert_eq!(urls, ["https://example.com/"]);
}

/// Outlining unevenly stretched type for the canvas keeps the instance's fill and stroke effects
/// on their respective character outlines, with or without a geometry effect on the instance itself.
#[test]
fn an_instances_canvas_effects_follow_the_fill_and_stroke_of_stretched_type() {
    if skip_without_craft_fonts() {
        return;
    }
    let mut stretched = type_h();
    let NodeKind::Text(text) = &mut stretched.kind else { panic!("type fixture") };
    text.xf = craft_geom::Affine::scale_non_uniform(2.0, 1.0);
    text.runs[0].style.stroke = Paint::solid(Color::BLACK);
    text.runs[0].style.stroke_width = 2.0;
    let art = Node::group(NodeId(20), vec![Arc::new(stretched)]);
    let move_by = |x| effect("distort.transform", serde_json::json!({"moveH": x}));
    let mut instance = with_effect(instance_of(6, "s"), effect("distort.transform", serde_json::json!({"moveV": 5.0})));
    let mut fill = FillLayer::new(Paint::None);
    fill.effects.push(move_by(3.0));
    let mut stroke = StrokeLayer::new(Paint::None, 1.0);
    stroke.effects.push(move_by(7.0));
    instance.appearance.items = vec![AppearanceItem::Fill(fill), AppearanceItem::Stroke(stroke)];

    for own_effect in [true, false] {
        if !own_effect {
            instance.appearance.effects.clear();
        }
        let drawn = drawn_instance_of(&art, &instance);
        let mut fill_moves = vec![];
        let mut stroke_moves = vec![];
        drawn.walk(&mut |n| {
            assert!(!n.extras().outlined_text_stroke, "stroke markers must stay out of returned artwork");
            for paint in n.appearance.items.iter().filter(|item| crate::paints(item)) {
                let moves = if paint.paint().color() == Some(Color::BLACK) { &mut stroke_moves } else { &mut fill_moves };
                moves.extend(paint.effects().iter().filter_map(|effect| effect.params["moveH"].as_f64()));
            }
        });
        assert_eq!(fill_moves, [3.0], "character fill with instance geometry effect set to {own_effect}");
        assert_eq!(stroke_moves, [7.0], "character stroke with instance geometry effect set to {own_effect}");
    }
}

/// The horizontal moves on the painted fills and strokes of `art` in `color`. The returned art
/// carries neither temporary mark.
fn moves_on(art: &Node, color: Color) -> Vec<f64> {
    let mut moves = vec![];
    art.walk(&mut |n| {
        assert!(!n.extras().outlined_text_stroke && !n.extras().clip_type_paint, "markers must stay out of returned artwork");
        for item in n.appearance.items.iter().filter(|item| crate::paints(item) && item.paint().color() == Some(color)) {
            moves.extend(item.effects().iter().filter_map(|effect| effect.params["moveH"].as_f64()));
        }
    });
    moves
}

/// Unevenly stretched type in a symbol takes part in an operation with the instance's fill effects on
/// its characters' fills and the stroke effects on their strokes, with and without an effect on the
/// instance itself, and through an instance inside the symbol. Type that clips takes neither, also in
/// an instance inside the symbol whose own fill has a shadow. The same rules apply to type bent
/// by an envelope.
#[test]
fn stretched_type_takes_part_with_the_fill_and_stroke_effects_of_its_instance() {
    if skip_without_craft_fonts() {
        return;
    }
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let (stretched, clip) = stretched_type_and_clip();
    let empty_clip = painted_frame_clip(Appearance::basic(Paint::solid(blue), Paint::solid(Color::BLACK), 2.0));
    let up = || effect("distort.transform", serde_json::json!({"moveV": 5.0}));
    let mut shadow = FillLayer::new(Paint::None);
    shadow.effects.push(effect("stylize.dropShadow", serde_json::json!({})));
    let mut shadowed = instance_of(9, "clip");
    let mut shadowed_bent = instance_of(10, "bent type");
    shadowed_bent.appearance.items = vec![AppearanceItem::Fill(shadow.clone())];
    shadowed.appearance.items = vec![AppearanceItem::Fill(shadow)];
    let doc = doc_with_symbols(vec![
        ("nested clip", Node::group(NodeId(26), vec![Arc::new(shadowed)])),
        ("nested bent type", Node::group(NodeId(27), vec![Arc::new(shadowed_bent)])),
        ("bent type", in_an_envelope(Arc::new(stretched.clone()))),
        ("bent clip", in_an_envelope(Arc::new(clip.clone()))),
        ("type", Node::group(NodeId(20), vec![Arc::new(stretched)])),
        ("clip", Node::group(NodeId(23), vec![Arc::new(clip)])),
        ("empty clip", Node::group(NodeId(30), vec![Arc::new(empty_clip)])),
        ("nested", Node::group(NodeId(24), vec![Arc::new(instance_of(7, "type"))])),
        ("nested effect", Node::group(NodeId(25), vec![Arc::new(with_effect(instance_of(8, "type"), up()))])),
    ]);
    let hook = |n: &Node| crate::outline_object(Some(&doc), n);
    let moved = |symbol: &str| {
        let move_by = |x| effect("distort.transform", serde_json::json!({"moveH": x}));
        let mut fill = FillLayer::new(Paint::None);
        fill.effects.push(move_by(3.0));
        let mut stroke = StrokeLayer::new(Paint::None, 1.0);
        stroke.effects.push(move_by(7.0));
        let mut instance = instance_of(6, symbol);
        instance.appearance.items = vec![AppearanceItem::Fill(fill), AppearanceItem::Stroke(stroke)];
        instance
    };
    for symbol in ["type", "nested", "nested effect", "nested bent type"] {
        for instance in [moved(symbol), with_effect(moved(symbol), up())] {
            let own = !instance.appearance.effects.is_empty();
            let art = instance_as_drawn(Some(&doc), &instance, &hook, &SymbolNodes::default()).unwrap();
            assert_eq!(moves_on(&art, blue), [3.0], "fill in {symbol:?}, own effect: {own}");
            assert_eq!(moves_on(&art, Color::BLACK), [7.0], "stroke in {symbol:?}, own effect: {own}");
        }
    }
    for symbol in ["clip", "nested clip", "bent clip", "empty clip"] {
        for instance in [moved(symbol), with_effect(moved(symbol), up())] {
            let own = !instance.appearance.effects.is_empty();
            let art = instance_as_drawn(Some(&doc), &instance, &hook, &SymbolNodes::default()).unwrap();
            assert_eq!(moves_on(&art, blue), Vec::<f64>::new(), "fill of clipping type in {symbol:?}, own effect: {own}");
            assert_eq!(moves_on(&art, Color::BLACK), Vec::<f64>::new(), "stroke of clipping type in {symbol:?}, own effect: {own}");
            if matches!(symbol, "bent clip" | "empty clip") {
                for color in [blue, Color::BLACK] {
                    let mut painted = false;
                    art.walk(&mut |n| {
                        painted |= n.appearance.items.iter().any(|item| crate::paints(item) && item.paint().color() == Some(color));
                    });
                    assert!(painted, "{symbol:?} keeps its paint in {color:?}, own effect: {own}");
                }
            }
        }
    }
}

/// Unevenly stretched type "H" with a blue fill and a black stroke, and a clip group that it is the
/// clipping path of.
fn stretched_type_and_clip() -> (Node, Node) {
    let mut stretched = type_h();
    let NodeKind::Text(text) = &mut stretched.kind else { panic!("type fixture") };
    text.xf = craft_geom::Affine::scale_non_uniform(2.0, 1.0);
    text.runs[0].style.stroke = Paint::solid(Color::BLACK);
    text.runs[0].style.stroke_width = 2.0;
    let mut clipping = stretched.clone();
    clipping.set_clipping_path(true);
    let clip = Node::new(NodeId(22), NodeKind::Group { children: vec![Arc::new(clipping)], clip: true });
    (stretched, clip)
}

/// A clip group whose clipping path is type without characters, in a frame with the paint `frame`. It clips
/// to nothing.
fn painted_frame_clip(frame: Appearance) -> Node {
    let mut empty = TextObject::point(Point::ZERO, "", CharStyle::default());
    empty.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 60.0)) };
    empty.type_path_paint = Some(Box::new(frame));
    let mut empty = Node::new(NodeId(28), NodeKind::Text(Box::new(empty)));
    empty.set_clipping_path(true);
    assert!(crate::clip_outline(&empty).is_some_and(|(region, _)| region.elements().is_empty()), "no characters give an empty glyph region");
    Node::new(NodeId(29), NodeKind::Group { children: vec![Arc::new(empty)], clip: true })
}

/// An instance of `symbol` whose fill has effect `id` with a mark of 3, and its stroke with one of 7.
fn instance_with_rows(symbol: &str, id: &str) -> Node {
    let marked = |by: f64| effect(id, serde_json::json!({"moveH": by}));
    let mut fill = FillLayer::new(Paint::None);
    fill.effects.push(marked(3.0));
    let mut stroke = StrokeLayer::new(Paint::None, 1.0);
    stroke.effects.push(marked(7.0));
    let mut instance = instance_of(9, symbol);
    instance.appearance.items = vec![AppearanceItem::Fill(fill), AppearanceItem::Stroke(stroke)];
    instance
}

/// A plain instance whose symbol holds an instance with a Drop Shadow on its fill and stroke, in a
/// group or a repeat, draws the shadows on the characters of a repeat in that symbol. Type that clips
/// in the repeat keeps its paint without them. The same goes when the hook that places the symbol's art
/// already evaluates the repeat in it.
#[test]
fn clipping_type_in_a_live_object_takes_no_shadow_of_a_nested_instance() {
    if skip_without_craft_fonts() {
        return;
    }
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let (stretched, clip) = stretched_type_and_clip();
    for (symbol, fill, stroke) in [("live type", vec![3.0], vec![7.0]), ("live clip", vec![], vec![])] {
        let shadowed = instance_with_rows(symbol, "stylize.dropShadow");
        let doc = doc_with_symbols(vec![
            ("live type", one_cell(stretched.clone())),
            ("live clip", one_cell(clip.clone())),
            ("in a group", Node::group(NodeId(26), vec![Arc::new(shadowed.clone())])),
            ("in a repeat", Node::group(NodeId(27), vec![Arc::new(one_cell(shadowed))])),
        ]);
        for (holder, evaluates) in [("in a group", false), ("in a repeat", false), ("in a group", true)] {
            let hook = |n: &Node| {
                let art = crate::outline_object(Some(&doc), n)?;
                let live = matches!(&n.kind, NodeKind::SymbolInstance { symbol: shown, .. } if shown == symbol);
                Some(if evaluates && live { crate::reshape::outlined_members(Some(&doc), &art) } else { art })
            };
            let art = instance_as_drawn(Some(&doc), &instance_of(6, holder), &hook, &SymbolNodes::default()).unwrap();
            for (color, moves) in [(blue, &fill), (Color::BLACK, &stroke)] {
                let mut painted = false;
                art.walk(&mut |n| {
                    painted |= n.appearance.items.iter().any(|item| crate::paints(item) && item.paint().color() == Some(color));
                });
                assert!(painted, "{symbol} {holder}, evaluated by the hook: {evaluates}, keeps its paint in {color:?}");
                assert_eq!(&moves_on(&art, color), moves, "{symbol} {holder}, evaluated by the hook: {evaluates}, paint in {color:?}");
            }
        }
    }
}

/// How many fills and strokes in `art` paint `color`, and the horizontal moves on them.
fn paints_and_moves(art: &Node, color: Color) -> (usize, Vec<f64>) {
    let (mut painted, mut moves) = (0, vec![]);
    art.walk(&mut |n| {
        for item in n.appearance.items.iter().filter(|item| crate::paints(item) && item.paint().color() == Some(color)) {
            painted += 1;
            moves.extend(item.effects().iter().filter_map(|effect| effect.params["moveH"].as_f64()));
        }
    });
    (painted, moves)
}

/// `art`, the art of symbol "s", with the effects of the fill and stroke of `instance`, on the canvas and
/// in print.
fn with_rows_on_canvas_and_in_print(art: Node, instance: &Node) -> [(&'static str, Node); 2] {
    let doc = doc_with_symbols(vec![("s", art.clone())]);
    let mut canvas = art.clone();
    crate::add_instance_row_effects(Some(&doc), instance, &mut canvas);
    let symbols = doc.symbol_boxes().quick();
    let transfer = crate::InstanceEffectTransfer::new(&symbols);
    let outline = |n: &Node, _: usize, _: usize, clipping: bool| {
        // Type without characters clips to an empty group.
        if clipping { crate::clipping_text_outline(n).or_else(|| Some(Node::group(n.id, vec![]))) } else { crate::outline_text(n) }
    };
    let mut print = art;
    assert!(transfer.transfer_instance(instance, &mut print, &|_| true, &outline, &std::collections::HashSet::new()).is_some());
    [("canvas", canvas), ("print", print)]
}

/// What clipping type paints, its characters or only its frame, takes none of the effects of the fill and
/// stroke of the instance around it: in a repeat, in a repeat with an effect of its own and in an envelope,
/// on the canvas and in print. The art that the type clips, or that is beside it, takes them.
#[test]
fn clipping_type_in_live_objects_takes_no_row_effects_on_the_canvas_or_in_print() {
    if skip_without_craft_fonts() {
        return;
    }
    let (blue, green, red) = (Color::rgb(0.0, 0.0, 1.0), Color::rgb(0.0, 1.0, 0.0), Color::rgb(1.0, 0.0, 0.0));
    let up = || effect("distort.transform", serde_json::json!({"moveV": 5.0}));
    let contents = || {
        let paint = Appearance::basic(Paint::solid(green), Paint::solid(red), 2.0);
        Arc::new(Node::path(NodeId(31), shapes::rectangle(Rect::new(100.0, 20.0, 300.0, 60.0)), paint))
    };
    let (_, mut characters) = stretched_type_and_clip();
    characters.children_mut().unwrap().push(contents());
    let mut paint = Appearance::basic(Paint::solid(blue), Paint::solid(Color::BLACK), 2.0);
    paint.items[0].effects_mut().push(up());
    let frame = Node::group(NodeId(32), vec![contents(), Arc::new(painted_frame_clip(paint))]);
    let instance = instance_with_rows("s", "distort.transform");
    for (what, clip) in [("characters", characters), ("a frame", frame)] {
        let lives = [
            ("a repeat", one_cell(clip.clone())),
            ("a repeat with an effect", one_cell(with_effect(one_cell(clip.clone()), up()))),
            ("an envelope", in_an_envelope(Arc::new(clip))),
        ];
        for (live, art) in lives {
            for (place, art) in with_rows_on_canvas_and_in_print(art, &instance) {
                for color in [blue, Color::BLACK] {
                    let (painted, moves) = paints_and_moves(&art, color);
                    // In print, type that only a repeat without effects holds stays type.
                    assert!(painted > 0 || (place, live) == ("print", "a repeat"), "{what} in {live}, {place}: {color:?} stays");
                    assert_eq!(moves, Vec::<f64>::new(), "{what} in {live}, {place}: {color:?}");
                }
                let [fill, stroke] = [green, red].map(|color| paints_and_moves(&art, color).1);
                assert_eq!((fill, stroke), (vec![3.0], vec![7.0]), "the other art of {what} in {live}, {place}");
            }
        }
    }
}

/// Under an instance's Offset Path, a blend's drawn art keeps its URL and text wrap once, including as a clipping path.
#[test]
fn an_instances_effect_keeps_a_blends_url_and_text_wrap() {
    let url = "https://example.com/";
    let wrap = vectorcraft_doc::TextWrap { offset: 9.0, invert: true };
    let mut blend = squares_blend(30);
    blend.edit_attrs(|a| a.url = url.into());
    blend.extras_mut().wrap = Some(wrap);
    let blend = Arc::new(blend);
    let under = Node::path(NodeId(5), shapes::rectangle(Rect::new(80.0, 280.0, 360.0, 360.0)), black());
    let holders = [
        ("a group member", Node::group(NodeId(20), vec![Arc::clone(&blend)])),
        ("a clipping path", Node::new(NodeId(20), NodeKind::Group { children: vec![blend, Arc::new(under)], clip: true })),
    ];
    let instance = with_effect(instance_of(6, "s"), offset_10());
    for (what, holder) in holders {
        let art = drawn_instance_of(&holder, &instance);
        assert_eq!(live_objects(&art), 0, "{what}");
        let mut urls = vec![];
        let mut wraps = vec![];
        art.walk(&mut |c| {
            urls.extend(c.url());
            wraps.extend(c.extras().wrap);
        });
        assert_eq!(urls, [url], "{what}");
        assert_eq!(wraps, [wrap], "{what}");
    }
}

/// A Transform effect that copies an instance with the shadow listed before it copies the steps of a blend
/// in its symbol, and an Offset Path after it reshapes each of them.
#[test]
fn an_instances_copies_with_a_shadow_draw_the_blend_in_its_symbol() {
    let copying = effect("distort.transform", serde_json::json!({"moveV": 100, "copies": 1}));
    let effects = [effect("stylize.dropShadow", serde_json::json!({})), copying, offset_10()];
    let n = effects.into_iter().fold(instance_of(6, "s"), with_effect);
    let art = drawn_instance_of(&squares_blend(30), &n);
    assert_eq!(live_objects(&art), 0);
    let paths = paths_and_rest(&art).0;
    assert_eq!(paths.len(), 6, "{paths:?}");
    for path in paths {
        assert!((path.width() - 60.0).abs() < 1e-6, "{path:?}");
    }
}

/// Symbols that each show the one before twice, with a blend in the first, keep to the total of placed art:
/// an instance of the last draws 12 steps, and with room for 20 objects the instances in its symbol keep
/// their effects.
#[test]
fn live_objects_in_nested_symbols_keep_to_the_total_of_placed_art() {
    let twice = |id: u64, symbol: &str| {
        let instances = [id, id + 1].map(|id| Arc::new(with_effect(instance_of(id, symbol), offset_10())));
        Node::group(NodeId(id + 2), instances.into())
    };
    let last = twice(50, "b");
    let doc = doc_with_symbols(vec![("a", squares_blend(20)), ("b", twice(40, "a")), ("s", last.clone())]);
    let instance = with_effect(instance_of(6, "s"), offset_10());
    let drawn = || paths_and_rest(&crate::reshape(Some(&doc), &instance, Some(&last)).unwrap());
    let (paths, instances, effects) = drawn();
    assert_eq!((paths.len(), instances, effects), (12, 0, 0));
    for path in paths {
        // Three offsets of 10 pt on each side.
        assert!((path.width() - 100.0).abs() < 1e-6, "{path:?}");
    }
    let (paths, instances, _) = with_placed_room(20, drawn);
    assert!(paths.len() < 12 && instances > 0, "{} steps, {instances} instances", paths.len());
}

/// The live objects in an instance's symbol share one generation limit, including members of an
/// Intertwine group. A blend that does not fit stays live on the canvas, and Expand Appearance
/// keeps the instance.
#[test]
fn the_live_objects_that_an_instances_effect_reaches_keep_to_the_generation_limit() {
    use vectorcraft_doc::live::{MAX_GENERATED, generation_left, with_generation_budget};

    let instance = with_effect(instance_of(6, "s"), offset_10());
    let blend = squares_blend(30);
    let (drawn, one_blend) = with_generation_budget(MAX_GENERATED, || {
        let drawn = drawn_instance_of(&blend, &instance);
        (drawn, MAX_GENERATED - generation_left().unwrap())
    });
    assert_eq!(live_objects(&drawn), 0);
    assert_eq!(paths_and_rest(&drawn).0.len(), 3);
    let drawn = with_generation_budget(0, || drawn_instance_of(&blend, &instance));
    assert_eq!(live_objects(&drawn), 1);

    let pair = Node::group(NodeId(21), vec![Arc::new(blend.clone()), Arc::new(squares_blend(40))]);
    let drawn = with_generation_budget(one_blend, || drawn_instance_of(&pair, &instance));
    assert_eq!(live_objects(&drawn), 1);
    let (paths, _, _) = paths_and_rest(&drawn);
    // The walk includes the two unchanged keys inside the live blend.
    assert_eq!(paths.len(), 5, "{paths:?}");
    assert_eq!(paths.iter().filter(|p| (p.width() - 40.0).abs() < 1e-6).count(), 2, "{paths:?}");
    assert_eq!(paths.iter().filter(|p| (p.width() - 60.0).abs() < 1e-6).count(), 3, "{paths:?}");

    let woven = Node::new(NodeId(20), NodeKind::Intertwine { children: vec![Arc::new(blend.clone())] });
    for symbol in [&blend, &woven] {
        let doc = doc_with_symbols(vec![("s", symbol.clone())]);
        let expanded = |limit| with_generation_budget(limit, || crate::expand_outlined(Some(&doc), &instance, Some(symbol)));
        assert!(expanded(0).is_none());
        assert!(expanded(MAX_GENERATED).is_some());
    }
}

/// A blend in a group with a geometry effect stays live when the generation budget refuses it, and draws
/// without that effect. The blend before it, which fits, takes the effect. As the operand of a Pathfinder
/// effect, in a piece that a Transform effect copies, or when taking only shapes, a refused blend gives no art.
#[test]
fn a_refused_blend_in_a_group_with_an_effect_stays_live() {
    use vectorcraft_doc::live::{MAX_GENERATED, generation_left, with_generation_budget};

    let one = Node::group(NodeId(20), vec![Arc::new(squares_blend(30))]);
    let pair = Node::group(NodeId(21), vec![Arc::new(squares_blend(30)), Arc::new(squares_blend(40))]);
    let art = |group: &Node, effect: Effect, limit| {
        with_generation_budget(limit, || {
            let art = evaluate_container(None, &with_effect(group.clone(), effect)).unwrap();
            (art, limit - generation_left().unwrap())
        })
    };
    // How many live objects are left, and how many paths are as wide as the keys and as the offset ones.
    let counts = |art: &Node| {
        let wide = |width: f64| paths_and_rest(art).0.iter().filter(|p| (p.width() - width).abs() < 1e-6).count();
        (live_objects(art), wide(40.0), wide(60.0))
    };
    let (whole, one_blend) = art(&one, offset_10(), MAX_GENERATED);
    assert_eq!(counts(&whole), (0, 0, 3));
    assert_eq!(counts(&art(&pair, offset_10(), 0).0), (2, 4, 0));
    assert_eq!(counts(&art(&pair, offset_10(), one_blend).0), (1, 2, 3));
    assert_eq!(counts(&art(&pair, offset_10(), MAX_GENERATED).0), (0, 0, 6));

    let subtracting = effect("pathfinder.subtract", serde_json::json!({}));
    assert_eq!(live_objects(&art(&with_effect(pair.clone(), subtracting), offset_10(), 0).0), 0);

    {
        let _paths = crate::reshape::PathShapes::enter();
        assert_eq!(live_objects(&art(&pair, offset_10(), 0).0), 0);
    }

    // The copies carry a shadow listed before the Transform effect, so they are copies of one piece.
    let shadowed = with_effect(with_effect(pair.clone(), offset_10()), effect("stylize.dropShadow", serde_json::json!({})));
    let copying = || effect("distort.transform", serde_json::json!({"moveV": 100, "copies": 2}));
    assert_eq!(live_objects(&art(&shadowed, copying(), 0).0), 0);
    assert_eq!(live_objects(&art(&pair, copying(), 0).0), 0);
    let around = |inner: Node| Node::group(NodeId(22), vec![Arc::new(inner)]);
    assert_eq!(live_objects(&art(&around(with_effect(pair, copying())), offset_10(), 0).0), 0);

    // The square beside a refused blend in an inner group takes the effects of both groups.
    let beside = Node::group(NodeId(23), vec![Arc::new(square_at_100()), Arc::new(squares_blend(30))]);
    let nested = art(&around(with_effect(beside, offset_10())), offset_10(), 0).0;
    assert_eq!(counts(&nested), (1, 2, 0));
    assert_eq!(paths_and_rest(&nested).0.iter().filter(|p| (p.width() - 140.0).abs() < 1e-6).count(), 1);

    // An empty group in another group that has the id of the blend stays empty.
    let same_id = Node::group(NodeId(24), vec![Arc::new(Node::group(NodeId(30), vec![]))]);
    let beside = Node::group(NodeId(25), vec![Arc::new(same_id.clone()), Arc::new(squares_blend(30))]);
    let kept = art(&beside, offset_10(), 0).0;
    assert_eq!(kept.children().unwrap().as_slice(), [Arc::new(same_id), Arc::new(squares_blend(30))]);
}

/// An envelope or a repeat in a group with a geometry effect stays as it is when the generation budget
/// refuses it, and the square beside it takes the effect. With room, neither stays live.
#[test]
fn a_refused_envelope_or_repeat_in_a_group_with_an_effect_stays_live() {
    use vectorcraft_doc::live::{MAX_GENERATED, with_generation_budget};

    let mut kinds = 0;
    for (what, live) in live_kinds(300.0) {
        if !matches!(live.kind, NodeKind::Envelope { .. } | NodeKind::Repeat(_)) {
            continue;
        }
        kinds += 1;
        let group = with_effect(Node::group(NodeId(20), vec![Arc::new(square_at_100()), Arc::new(live.clone())]), offset_10());
        let art = |limit| with_generation_budget(limit, || evaluate_container(None, &group).unwrap());
        let refused = art(0);
        let [square, kept] = refused.children().unwrap().as_slice() else { panic!("{what}: a square and the live object") };
        assert_eq!(kept.as_ref(), &live, "{what}");
        assert!((square.geometric_bounds().unwrap().width() - 120.0).abs() < 1e-6, "{what}: the square is offset");
        assert_eq!(live_objects(&art(MAX_GENERATED)), 0, "{what}");
    }
    assert_eq!(kinds, 2);
}

/// A blend that the generation budget refuses keeps the type and symbol instances it blends, also where
/// the group around it clips to type with a fill or stroke.
#[test]
fn a_refused_blend_keeps_the_objects_it_blends() {
    use vectorcraft_doc::live::{is_live, with_generation_budget};

    if skip_without_craft_fonts() {
        return;
    }
    let mut blend = squares_blend(30);
    let NodeKind::Blend { children, .. } = &mut blend.kind else { panic!("a blend") };
    children[0] = Arc::new(effect_order_type(false));
    children[1] = Arc::new(instance_of(31, "s"));
    let doc = doc_with_symbols(vec![("s", square_at_100())]);
    let plain = Node::group(NodeId(20), vec![Arc::new(square_at_100()), Arc::new(blend.clone())]);
    let mut clip = type_h();
    clip.set_clipping_path(true);
    let clipped = |clip| Node::new(NodeId(21), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(blend.clone())], clip: true });
    let filled = clipped(clip.clone());
    let NodeKind::Text(text) = &mut clip.kind else { panic!("clipping type") };
    for run in &mut text.runs {
        (run.style.stroke, run.style.stroke_width) = (Paint::solid(Color::BLACK), 2.0);
    }
    for (what, group) in [("a group", plain), ("a filled clip", filled), ("a stroked clip", clipped(clip))] {
        let art = with_generation_budget(0, || evaluate_container(Some(&doc), &with_effect(group, offset_10())).unwrap());
        let mut kept = vec![];
        art.walk(&mut |c| {
            if is_live(c) {
                kept.push(c.clone());
            }
        });
        assert_eq!(kept, std::slice::from_ref(&blend), "{what}");
    }
}

/// A Transform effect that moves a group leaves a blend that the generation budget refuses, and the symbol
/// instances it blends, where they are.
#[test]
fn a_group_transform_moves_the_square_but_keeps_a_refused_blend_in_place() {
    use vectorcraft_doc::live::with_generation_budget;

    let doc = doc_with_symbols(vec![("s", square_at_100())]);
    let mut blend = squares_blend(30);
    let NodeKind::Blend { children, .. } = &mut blend.kind else { panic!("a blend") };
    children[0] = Arc::new(instance_of(31, "s"));
    let mut other = instance_of(32, "s");
    other.transform(craft_geom::Affine::translate((200.0, 0.0)), vectorcraft_doc::Scaling::default());
    children[1] = Arc::new(other);
    let square = square_at_100();
    let group = Node::group(NodeId(20), vec![Arc::new(square.clone()), Arc::new(blend.clone())]);
    let group = with_effect(group, effect("distort.transform", serde_json::json!({"moveH": 50, "copies": 0})));

    let art = with_generation_budget(0, || evaluate_container(Some(&doc), &group).unwrap());
    let [moved, kept] = art.children().unwrap().as_slice() else { panic!("a square and a blend") };
    assert_eq!(kept.as_ref(), &blend);
    let dx = moved.geometric_bounds().unwrap().x0 - square.geometric_bounds().unwrap().x0;
    assert!((dx - 50.0).abs() < 1e-6, "the square moves by 50 pt, got {dx}");
}

/// A blend refused inside a nested instance stays live in the outer instance's drawn art.
#[test]
fn a_nested_instances_refused_blend_stays_live_in_the_outer_instance() {
    use vectorcraft_doc::live::{MAX_GENERATED, with_generation_budget};

    let symbol = Node::group(NodeId(20), vec![Arc::new(with_effect(instance_of(7, "a"), offset_10()))]);
    let doc = doc_with_symbols(vec![("a", squares_blend(30)), ("s", symbol.clone())]);
    let instance = with_effect(instance_of(6, "s"), offset_10());
    let drawn = |limit| with_generation_budget(limit, || crate::reshape(Some(&doc), &instance, Some(&symbol)).unwrap());

    let art = drawn(0);
    assert_eq!(live_objects(&art), 1);
    let (paths, _, _) = paths_and_rest(&art);
    assert_eq!(paths.len(), 2, "{paths:?}");
    assert!(paths.iter().all(|p| (p.width() - 40.0).abs() < 1e-6), "{paths:?}");

    let art = drawn(MAX_GENERATED);
    assert_eq!(live_objects(&art), 0);
    let (paths, _, _) = paths_and_rest(&art);
    assert_eq!(paths.len(), 3, "{paths:?}");
    assert!(paths.iter().all(|p| (p.width() - 80.0).abs() < 1e-6), "{paths:?}");

    assert!(with_generation_budget(0, || crate::expand_outlined(Some(&doc), &instance, Some(&symbol))).is_none());
}

/// A group's blend stays live if its Offset Path exceeds the budget, and the instance offsets the sibling's Pathfinder result.
#[test]
fn a_groups_own_effect_in_a_symbol_keeps_a_refused_blend_live() {
    use vectorcraft_doc::live::{MAX_GENERATED, with_generation_budget};

    let blend = with_effect(Node::group(NodeId(20), vec![Arc::new(squares_blend(30))]), offset_10());
    let front = Node::path(NodeId(2), shapes::rectangle(Rect::new(125.0, 125.0, 175.0, 175.0)), black());
    let ring = Node::group(NodeId(21), vec![Arc::new(square_at_100()), Arc::new(front)]);
    let ring = with_effect(ring, effect("pathfinder.subtract", serde_json::json!({})));
    let symbol = Node::group(NodeId(22), vec![Arc::new(blend), Arc::new(ring)]);
    let instance = with_effect(instance_of(6, "s"), offset_10());
    let doc = doc_with_symbols(vec![("s", symbol.clone())]);
    let drawn = |limit| with_generation_budget(limit, || drawn_instance_of(&symbol, &instance));
    let expanded = |limit| with_generation_budget(limit, || crate::expand_outlined(Some(&doc), &instance, Some(&symbol)));
    let art = drawn(0);
    assert_eq!(live_objects(&art), 1);
    // The offset ring is a compound path, with its outline and its hole as members.
    let (mut outline, mut hole) = (false, false);
    art.walk(&mut |c| {
        if let NodeKind::Compound { children, .. } = &c.kind {
            for bounds in children.iter().filter_map(|c| c.path_data()?.bounds()) {
                outline |= near(bounds, Rect::new(90.0, 90.0, 210.0, 210.0));
                hole |= near(bounds, Rect::new(135.0, 135.0, 165.0, 165.0));
            }
        }
    });
    assert!(outline && hole, "Offset Path grows the ring and shrinks its hole");
    assert!(expanded(0).is_none());
    assert_eq!(live_objects(&drawn(MAX_GENERATED)), 0);
    assert!(expanded(MAX_GENERATED).is_some());
}

/// Blends that exceed the generation budget keep their key paths even when the instance's fill has an effect.
#[test]
fn an_instances_fill_effect_keeps_blends_live_when_generation_refuses_them() {
    use vectorcraft_doc::live::{MAX_GENERATED, with_generation_budget};

    let mut instance = with_effect(instance_of(6, "s"), offset_10());
    let mut fill = FillLayer::new(Paint::None);
    fill.effects.push(effect("distort.transform", serde_json::json!({"moveH": 30})));
    instance.appearance.items.push(AppearanceItem::Fill(fill));
    let symbol = Node::group(NodeId(21), vec![Arc::new(squares_blend(30)), Arc::new(squares_blend(40))]);

    let drawn = with_generation_budget(0, || drawn_instance_of(&symbol, &instance));
    assert_eq!(live_objects(&drawn), 2);
    let (paths, _, _) = paths_and_rest(&drawn);
    assert_eq!(paths.len(), 4);
    assert_eq!(paths, paths_and_rest(&symbol).0);

    let drawn = with_generation_budget(MAX_GENERATED, || drawn_instance_of(&symbol, &instance));
    assert_eq!(live_objects(&drawn), 0);
    assert_eq!(paths_and_rest(&drawn).0.len(), 6);
}

/// Expand Appearance keeps an instance whose fill has an effect when generation refuses a blend in its
/// symbol. A hidden blend counts too, as it would show without that effect once it is shown again.
#[test]
fn expanding_keeps_an_instance_whose_fill_effect_a_refused_blend_would_lose() {
    use vectorcraft_doc::live::{MAX_GENERATED, with_generation_budget};

    let mut instance = instance_of(6, "s");
    let mut fill = FillLayer::new(Paint::None);
    fill.effects.push(effect("distort.transform", serde_json::json!({"moveH": 30})));
    instance.appearance.items.push(AppearanceItem::Fill(fill));
    for visible in [true, false] {
        let blend = Node { visible, ..squares_blend(30) };
        let symbol = Node::group(NodeId(21), vec![Arc::new(square_at_100()), Arc::new(blend)]);
        let doc = doc_with_symbols(vec![("s", symbol.clone())]);
        let expanded = |limit| with_generation_budget(limit, || crate::expand_outlined(Some(&doc), &instance, Some(&symbol)));
        assert!(expanded(0).is_none(), "visible: {visible}");
        let art = expanded(MAX_GENERATED).unwrap();
        assert_eq!(live_objects(&art), 0, "visible: {visible}");
        let [placed] = art.children().unwrap().as_slice() else { panic!("expected one placed symbol group") };
        let [square, blend_art] = placed.children().unwrap().as_slice() else { panic!("expected a square and the blend art") };
        let NodeKind::Path { path, .. } = &square.kind else { panic!("expected the companion square") };
        assert!(square.visible && near(path.bounds().unwrap(), Rect::new(100.0, 100.0, 200.0, 200.0)));
        assert_eq!(blend_art.visible, visible);

        let steps = blend_art.children().unwrap();
        assert_eq!(steps.len(), 3, "visible: {visible}");
        // The move stays on each step's fill. The underlying paths keep their original positions.
        let mut bounds = Vec::new();
        for step in steps {
            let NodeKind::Path { path, .. } = &step.kind else { panic!("expected a blend step path") };
            bounds.push(path.bounds().unwrap());
            let fill = step.appearance.fill().unwrap();
            let effects: Vec<_> = fill.effects.iter().map(|effect| (effect.id.as_str(), effect.params["moveH"].as_f64())).collect();
            assert_eq!(effects, [("distort.transform", Some(30.0))], "blend visible: {visible}");
            assert!(fill.effects[0].visible, "fill move is hidden, blend visible: {visible}");
        }
        bounds.sort_by(|a, b| a.x0.total_cmp(&b.x0));
        for (bounds, x) in bounds.into_iter().zip([100.0, 200.0, 300.0]) {
            assert!(near(bounds, Rect::new(x, 300.0, x + 40.0, 340.0)), "{bounds:?}");
        }
    }
}

/// A blend's own Transform copies count against the generation budget when an instance's fill takes its art.
#[test]
fn a_blends_own_copies_count_toward_the_budget_under_an_instances_fill_effect() {
    use vectorcraft_doc::live::{MAX_GENERATED, generation_left, with_generation_budget};

    let mut instance = instance_of(6, "s");
    let mut fill = FillLayer::new(Paint::None);
    fill.effects.push(effect("distort.transform", serde_json::json!({"moveH": 30})));
    instance.appearance.items.push(AppearanceItem::Fill(fill));
    let blend = squares_blend(30);
    let one_blend = with_generation_budget(MAX_GENERATED, || {
        drawn_instance_of(&blend, &instance);
        MAX_GENERATED - generation_left().unwrap()
    });

    let copying = with_effect(blend, effect("distort.transform", serde_json::json!({"moveV": 100, "copies": 5})));
    let art = with_generation_budget(one_blend, || drawn_instance_of(&copying, &instance));
    assert_eq!(live_objects(&art), 1);

    let art = with_generation_budget(MAX_GENERATED, || drawn_instance_of(&copying, &instance));
    assert_eq!(live_objects(&art), 0);
    let paths = paths_and_rest(&art).0;
    assert!(paths.len() > 3, "{paths:?}");
}

/// Instances nested in symbols count toward the same total, so symbols that each show the one before
/// twice do not multiply past it: three levels draw eight squares, and with room for 20 objects the
/// instance keeps its effect.
#[test]
fn instances_nested_in_symbols_keep_to_the_total_of_the_group() {
    let twice = |id: u64, symbol: &str| {
        let instances = [id, id + 1].map(|id| Arc::new(with_effect(instance_of(id, symbol), offset_10())));
        Node::group(NodeId(id + 2), instances.into())
    };
    let doc = doc_with_symbols(vec![
        ("a", Node::group(NodeId(20), vec![Arc::new(square_at_100())])),
        ("b", twice(30, "a")),
        ("c", twice(40, "b")),
        ("d", twice(50, "c")),
    ]);
    let instance = || vec![with_effect(instance_of(6, "d"), offset_10())];
    let (paths, instances, effects) = paths_and_rest(&drawn_group(&doc, instance(), scaled(50.0)));
    assert_eq!((paths.len(), instances, effects), (8, 0, 0));
    for path in paths {
        // Four offsets of 10 pt on each side, then half.
        assert!((path.width() - 90.0).abs() < 1e-6, "{path:?}");
    }
    let small = with_placed_room(20, || drawn_group(&doc, instance(), scaled(50.0)));
    let (paths, instances, effects) = paths_and_rest(&small);
    assert_eq!((paths.len(), instances, effects), (0, 1, 1));
}

/// The art of a symbol that shows the symbol itself, alone or through another symbol, is drawn once: the
/// instance inside it stays as it is. An instance of a symbol the document does not have, or drawn
/// without a document, keeps its effect.
#[test]
fn an_instance_of_a_symbol_in_itself_or_of_no_symbol_ends() {
    let shows = |id: u64, symbol: &str| Arc::new(with_effect(instance_of(id, symbol), offset_10()));
    let doc = doc_with_symbols(vec![
        ("s", Node::group(NodeId(20), vec![Arc::new(square_at_100()), shows(7, "s")])),
        ("a", Node::group(NodeId(21), vec![Arc::new(square_at_100()), shows(8, "b")])),
        ("b", Node::group(NodeId(22), vec![shows(9, "a")])),
    ]);
    for symbol in ["s", "a"] {
        let (paths, instances, effects) = paths_and_rest(&drawn_group(&doc, vec![with_effect(instance_of(6, symbol), offset_10())], scaled(50.0)));
        assert_eq!((paths.len(), instances, effects), (1, 1, 1), "{symbol}");
    }
    for (what, doc, symbol) in [("missing symbol", Some(&doc), "missing"), ("no document", None, "s")] {
        let g = with_effect(Node::group(NodeId(10), vec![Arc::new(with_effect(instance_of(6, symbol), offset_10()))]), scaled(50.0));
        assert_eq!(paths_and_rest(&evaluate_container(doc, &g).unwrap()), (vec![], 1, 1), "{what}");
    }
}

/// An instance keeps its own effect when an effect of the group could not reach all it shows: when its
/// linked mask, or that of an image or a path in its symbol, holds what an Offset Path does not
/// reshape. The path beside it still takes the group's Offset Path. A disabled mask does the same, as
/// the group's effects reshape it with the instance too.
#[test]
fn an_instance_with_a_mask_an_effect_cannot_reshape_leaves_the_path_beside_it_its_groups_effect() {
    let masked_path = masked_by(square_at_100(), image_node(4), true);
    let masked_image = masked_by(image_node(3), white_square(4), true);
    let doc = doc_with_symbols(vec![("plain", square_at_100()), ("path", masked_path), ("image", masked_image)]);
    let own = |symbol: &str| with_effect(instance_of(6, symbol), offset_10());
    let mut disabled = masked_by(own("plain"), image_node(4), true);
    disabled.extras_mut().mask.as_mut().unwrap().disabled = true;
    for (what, member) in [
        ("its mask", masked_by(own("plain"), image_node(4), true)),
        ("its disabled mask", disabled),
        ("a path's mask", own("path")),
        ("an image's mask", own("image")),
    ] {
        let art = drawn_group(&doc, vec![member, square_at_100()], offset_10());
        let (paths, instances, effects) = paths_and_rest(&art);
        let [path] = paths[..] else { panic!("{what}: one path, not {paths:?}") };
        assert!((path.width() - 120.0).abs() < 1e-6, "{what}: {path:?}");
        assert_eq!((instances, effects), (1, 1), "{what}");
    }
}

/// An instance drawn with its own effects adds no shape to the fills and strokes of the group around
/// it, as one without effects does, and its paths take part in a Pathfinder operation.
#[test]
fn an_instance_drawn_with_its_own_effects_adds_no_shape_to_its_groups_fill() {
    let doc = doc_with_symbols(vec![("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())]))]);
    let instance = crate::reshape::own_effects_art(Some(&doc), &with_effect(instance_of(6, "s"), offset_10())).unwrap();
    assert!(instance.extras().drawn_instance && !crate::reshape::is_drawn_image(&instance));
    let g = Node::group(NodeId(10), vec![Arc::new(instance), Arc::new(white_square(2))]);
    assert_eq!(member_shapes(Some(&doc), &g).len(), 1);
    let widths: Vec<f64> = member_leaves(Some(&doc), &g, None).iter().map(|l| l.geometric_bounds().unwrap().width().round()).collect();
    assert_eq!(widths, [120.0, 10.0]);
}

/// The art a Pathfinder operation takes from a group with effects has the own effects of its symbol
/// instances applied first, as the canvas draws it, also of one inside another instance's symbol. What
/// that makes counts toward the symbol art of the operation, which is refused when it does not fit. The
/// art of an image does not count toward it.
#[test]
fn shape_art_applies_the_effects_of_symbol_instances_first_within_its_symbol_art() {
    let nested = with_effect(instance_of(7, "s"), offset_10());
    let doc = doc_with_symbols(vec![
        ("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())])),
        ("outer", Node::group(NodeId(21), vec![Arc::new(nested)])),
    ]);
    let hook = |n: &Node| {
        let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return None };
        doc.symbols.iter().find(|s| s.name == *symbol).map(|s| vectorcraft_doc::symbol_overrides::instance_art(&s.art, n))
    };
    let group = with_effect(Node::group(NodeId(10), vec![Arc::new(with_effect(instance_of(6, "s"), offset_10()))]), scaled(50.0));
    let instance = with_effect(instance_of(6, "outer"), scaled(50.0));
    for (what, n) in [("group", group), ("instance", instance)] {
        let nodes = SymbolNodes::default();
        let art = shape_art_in(Some(&doc), &n, Some(&hook), &nodes).unwrap();
        let (paths, instances, effects) = paths_and_rest(&art);
        let [path] = paths[..] else { panic!("{what}: one path, not {paths:?}") };
        assert!((path.width() - 60.0).abs() < 1e-6, "{what}: {path:?}");
        assert_eq!((instances, effects), (0, 0), "{what}");
        let used = crate::SYMBOL_ART_MAX_NODES - nodes.left();
        assert!(used >= 3, "{what}: the art of the instance is counted: {used}");
        nodes.restart_with(used);
        shape_art_in(Some(&doc), &n, Some(&hook), &nodes).unwrap();
        assert!(!nodes.spent(), "{what}: room for all of it");
        nodes.restart_with(used - 1);
        let _ = shape_art_in(Some(&doc), &n, Some(&hook), &nodes);
        assert!(nodes.spent(), "{what}: one object too many");
    }
    let image = with_effect(Node::group(NodeId(10), vec![Arc::new(with_effect(image_node(8), offset_10()))]), scaled(50.0));
    // An image is drawn with its effects also when the symbol art has no room left.
    for left in [crate::SYMBOL_ART_MAX_NODES, 0] {
        let nodes = SymbolNodes::default();
        nodes.restart_with(left);
        let (_, _, effects) = paths_and_rest(&shape_art_in(Some(&doc), &image, Some(&hook), &nodes).unwrap());
        assert_eq!((effects, nodes.left(), nodes.spent()), (0, left, false), "{left} left");
    }
}

/// The calls that share a [`SymbolArtBudget`] count their symbol art together: art that fits alone is
/// refused where the calls before it left too little room.
#[test]
fn shape_art_calls_share_a_symbol_art_budget() {
    let doc = doc_with_symbols(vec![("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())]))]);
    let hook = |n: &Node| crate::outline_object(Some(&doc), n);
    let group = |id: u64| with_effect(Node::group(NodeId(id), vec![Arc::new(instance_of(id + 1, "s"))]), offset_10());
    let make = |id: u64, budget: &SymbolArtBudget| shape_art_with_raised_copies(Some(&doc), &group(id), Some(&hook), budget);
    let budget = SymbolArtBudget::default();
    make(30, &budget).unwrap();
    let one = crate::SYMBOL_ART_MAX_NODES - budget.0.left();
    assert!(one > 0, "the art of the instance is counted");
    for (room, spent) in [(2 * one, false), (2 * one - 1, true)] {
        let budget = SymbolArtBudget::default();
        budget.0.restart_with(room);
        let _ = make(30, &budget);
        assert!(!budget.spent(), "room {room}: the first group fits");
        let _ = make(40, &budget);
        assert_eq!(budget.spent(), spent, "room {room}: the second group");
    }
}

/// An empty group with the mark of an object's art gets no area from the effects of the group around it.
#[test]
fn shape_art_leaves_a_marked_empty_member_empty() {
    let mut gone = Node::group(NodeId(31), vec![]);
    gone.extras_mut().drawn_object = true;
    let to_shape = effect("convertToShape.rectangle", serde_json::json!({"relative": true, "extraW": 0.0, "extraH": 0.0}));
    let group = with_effect(Node::group(NodeId(30), vec![Arc::new(gone), Arc::new(square_at_100())]), to_shape);
    let art = shape_art_with_raised_copies(None, &group, None, &SymbolArtBudget::default()).unwrap();
    let [gone, square] = &art.children().unwrap()[..] else { panic!("two members") };
    assert_eq!((gone.id, gone.extras().drawn_object, gone.children().map(Vec::len)), (NodeId(31), true, Some(0)));
    assert!(square.geometric_bounds().is_some());
}

/// The boxes of the shapes that `n` takes part in a Pathfinder operation as in `doc`.
fn leaf_boxes(doc: &Document, n: &Node) -> Vec<Rect> {
    let hook = |c: &Node| crate::outline_object(Some(doc), c);
    member_leaves(Some(doc), n, Some(&hook)).iter().filter_map(Node::geometric_bounds).collect()
}

/// The area and box of what a Pathfinder effect and a compound shape make of `member` and a 10 pt
/// square at the origin.
fn united(doc: &Document, member: &Node) -> [(f64, Rect); 2] {
    let hook = |c: &Node| crate::outline_object(Some(doc), c);
    let shapes = vec![Arc::new(white_square(90)), Arc::new(member.clone())];
    let group = with_effect(Node::group(NodeId(91), shapes.clone()), effect("pathfinder.add", serde_json::json!({})));
    let made = pathfinder_children(Some(doc), &group, Some(&hook)).unwrap();
    let [made] = &made[..] else { panic!("one result, not {}", made.len()) };
    let mut shape = Node::group(NodeId(92), shapes);
    shape.extras_mut().compound_shape = true;
    let shape = compound_shape_area(Some(doc), &shape, Some(&hook)).unwrap();
    [geometry(made).unwrap().0, shape].map(|p| (po::area(&p, FillRule::NonZero).abs(), p.bounds().unwrap()))
}

fn near(a: Rect, b: Rect) -> bool {
    [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() < 1e-3)
}

/// A symbol instance with a geometry effect inside another symbol gives a Pathfinder effect and a
/// compound shape the outline of its art placed directly with that effect, one and two symbols deep,
/// also when the outer instance and the group in its symbol have effects of their own.
#[test]
fn an_instance_in_a_symbol_takes_part_with_its_own_effects_as_its_art_placed_directly_does() {
    let effects = [offset_10(), scaled(50.0), effect("warp.arc", serde_json::json!({"bend": 40.0}))];
    for (i, e) in effects.into_iter().enumerate() {
        let nested = with_effect(instance_of(7, "s"), e.clone());
        let doc = doc_with_symbols(vec![
            ("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())])),
            ("outer", Node::group(NodeId(21), vec![Arc::new(nested.clone())])),
            ("deep", Node::group(NodeId(22), vec![Arc::new(instance_of(8, "outer"))])),
            ("scaled", with_effect(Node::group(NodeId(23), vec![Arc::new(nested)]), scaled(200.0))),
        ]);
        let direct = with_effect(Node::group(NodeId(9), vec![Arc::new(square_at_100())]), e);
        let twice = with_effect(Node::group(NodeId(11), vec![Arc::new(direct.clone())]), scaled(200.0));
        for (what, member, want) in [
            ("one deep", instance_of(6, "outer"), &direct),
            ("two deep", instance_of(6, "deep"), &direct),
            ("both", with_effect(instance_of(6, "outer"), scaled(200.0)), &twice),
            ("both, two deep", with_effect(instance_of(6, "deep"), scaled(200.0)), &twice),
            ("a group in the symbol", instance_of(6, "scaled"), &twice),
        ] {
            let kinds = ["Pathfinder", "compound shape"];
            for ((kind, got), want) in kinds.into_iter().zip(united(&doc, &member)).zip(united(&doc, want)) {
                assert!((got.0 - want.0).abs() < 0.1 && near(got.1, want.1), "effect {i}, {what}, {kind}: {got:?}, not {want:?}");
            }
        }
    }
}

/// An envelope with an Arc warp around `member` and a square that sets the size of the envelope: the
/// 20 pt square around the origin, by which an envelope measures a symbol instance placed there, lies
/// inside it too.
fn arc_envelope(id: u64, member: Node) -> Node {
    use vectorcraft_doc::{EnvelopeKind, live};
    let around = Node::path(NodeId(40), shapes::rectangle(Rect::new(-50.0, -50.0, 400.0, 400.0)), black());
    let warp = EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: live::WARP_NET };
    let kind = NodeKind::Envelope {
        content: vec![Arc::new(around), Arc::new(member)],
        kind: Box::new(warp),
        fidelity: 100.0,
        editing: false,
        options: Default::default(),
        frame: Box::new(craft_geom::Affine::IDENTITY),
    };
    Node::new(NodeId(id), kind)
}

/// The offset of an instance inside a symbol reaches the shapes of an instance of that symbol in a
/// blend, a repeat and an envelope, and those that the live objects in a symbol make of it: each is
/// 120 pt wide, and in an envelope as wide as the art placed there directly.
#[test]
fn instances_in_the_symbols_of_live_objects_take_part_with_their_own_effects() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, RepeatSpec};
    let at = |id: u64, symbol: &str, x: f64| {
        Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: craft_geom::Affine::translate((x, 0.0)) })
    };
    let blend = |id: u64, keys: [Node; 2]| {
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
        Node::new(NodeId(id), NodeKind::Blend { children: keys.map(Arc::new).into(), spec })
    };
    let offset = |id: u64, x: f64| with_effect(at(id, "s", x), offset_10());
    let doc = doc_with_symbols(vec![
        ("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())])),
        ("outer", Node::group(NodeId(21), vec![Arc::new(offset(30, 0.0))])),
        ("blend", Node::group(NodeId(22), vec![Arc::new(blend(31, [offset(32, 0.0), offset(33, 400.0)]))])),
    ]);
    let repeat = Node::new(NodeId(12), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(instance_of(6, "outer"))], 200.0, 200.0)));
    for (what, member, count) in [
        ("blend of instances with effects", blend(11, [offset(6, 0.0), offset(7, 400.0)]), Some(3)),
        ("blend of nested instances", blend(11, [at(6, "outer", 0.0), at(7, "outer", 400.0)]), Some(3)),
        ("blend in a symbol", instance_of(6, "blend"), Some(3)),
        ("repeat", repeat, None),
    ] {
        let boxes = leaf_boxes(&doc, &member);
        assert!(!boxes.is_empty() && count.is_none_or(|n| boxes.len() == n), "{what}: {} shapes", boxes.len());
        for b in boxes {
            assert!((b.width() - 120.0).abs() < 1e-6, "{what}: {b:?}");
        }
    }
    let envelope = |member: Node| leaf_boxes(&doc, &arc_envelope(41, member));
    let plain = || Node::group(NodeId(9), vec![Arc::new(square_at_100())]);
    let (nested, direct, without) = (envelope(instance_of(6, "outer")), envelope(with_effect(plain(), offset_10())), envelope(plain()));
    assert_eq!((nested.len(), direct.len(), without.len()), (2, 2, 2));
    assert!(near(nested[1], direct[1]) && !near(direct[1], without[1]), "{nested:?}, not {direct:?}");
}

/// A symbol that holds itself is drawn once in a Pathfinder operation, also when both instances have
/// effects.
#[test]
fn a_symbol_with_effects_in_itself_takes_part_once() {
    let inner = with_effect(instance_of(7, "s"), offset_10());
    let doc = doc_with_symbols(vec![("s", Node::group(NodeId(20), vec![Arc::new(square_at_100()), Arc::new(inner)]))]);
    for (what, member, width) in [("plain", instance_of(6, "s"), 100.0), ("offset", with_effect(instance_of(6, "s"), offset_10()), 120.0)] {
        let widths: Vec<f64> = leaf_boxes(&doc, &member).iter().map(|b| b.width().round()).collect();
        assert_eq!(widths, [width], "{what}");
    }
}

/// The shapes that an instance of `symbol` takes part as in `doc` with room for `room` objects of
/// symbol art: their widths, how much of the room they use, whether it ran out, and how many symbol
/// instances were given as art.
fn drawn_with_room(doc: &Document, symbol: &str, room: u64) -> (Vec<f64>, u64, bool, usize) {
    object_with_room(doc, &instance_of(6, symbol), room)
}

/// [`drawn_with_room`] for any object `n`.
fn object_with_room(doc: &Document, n: &Node, room: u64) -> (Vec<f64>, u64, bool, usize) {
    let made = std::cell::Cell::new(0);
    let hook = |n: &Node| {
        made.set(made.get() + 1);
        crate::outline_object(Some(doc), n)
    };
    let nodes = SymbolNodes::default();
    nodes.restart_with(room);
    let mut out = vec![];
    leaves(Some(doc), n, Some(&hook), &nodes, &mut out);
    let widths = out.iter().filter_map(Node::geometric_bounds).map(|b| b.width().round()).collect();
    (widths, room - nodes.left(), nodes.spent(), made.get())
}

/// The opacity masks in the art of nested instances with effects count toward the symbol art of the
/// operation once for each instance, and no more art is made once they have used the room.
#[test]
fn the_masks_in_the_art_of_nested_instances_count_toward_the_symbol_art() {
    let four = |id: u64, symbol: &str| {
        let instances = (id..id + 4).map(|id| Arc::new(with_effect(instance_of(id, symbol), offset_10())));
        Node::group(NodeId(id + 4), instances.collect())
    };
    // The mask is a group of twenty squares.
    let squares = Node::group(NodeId(50), (30..50).map(|id| Arc::new(white_square(id))).collect());
    let doc = doc_with_symbols(vec![
        ("plain", Node::group(NodeId(20), vec![Arc::new(square_at_100())])),
        ("masked", Node::group(NodeId(21), vec![Arc::new(masked_by(square_at_100(), squares, true))])),
        ("four plain", four(60, "plain")),
        ("four masked", four(70, "masked")),
    ]);
    let (plain, plain_used, spent, _) = drawn_with_room(&doc, "four plain", crate::SYMBOL_ART_MAX_NODES);
    assert_eq!((plain, spent), (vec![120.0; 4], false));
    let (masked, masked_used, spent, calls) = drawn_with_room(&doc, "four masked", crate::SYMBOL_ART_MAX_NODES);
    assert_eq!((masked, spent, calls), (vec![120.0; 4], false, 5));
    assert!(masked_used >= plain_used + 4 * 21, "{masked_used} objects with the masks, {plain_used} without");
    // The outer art and one masked square fit, a second one does not, and the last two are not made.
    let (_, _, spent, calls) = drawn_with_room(&doc, "four masked", 2 * 21);
    assert!(spent && calls <= 3, "{calls} instances");
}

/// Instances with effects nested in symbols count toward the symbol art of the operation: three levels
/// that each show the one before twice give eight shapes with room for all their art, and are refused
/// with room for one object less. The copies that nested Transform effects ask for are counted before
/// any is made.
#[test]
fn nested_instances_with_effects_keep_to_the_symbol_art_of_the_operation() {
    let twice = |id: u64, symbol: &str| {
        let instances = [id, id + 1].map(|id| Arc::new(with_effect(instance_of(id, symbol), offset_10())));
        Node::group(NodeId(id + 2), instances.into())
    };
    let copied = |id: u64, symbol: &str| {
        let copies = effect("distort.transform", serde_json::json!({"moveH": 0.01, "copies": 300}));
        Node::group(NodeId(id + 1), vec![Arc::new(with_effect(instance_of(id, symbol), copies))])
    };
    let pair = Node::group(NodeId(60), vec![Arc::new(square_at_100()), Arc::new(white_square(61))]);
    let doc = doc_with_symbols(vec![
        ("a", Node::group(NodeId(20), vec![Arc::new(square_at_100())])),
        ("b", twice(30, "a")),
        ("c", twice(40, "b")),
        ("d", twice(50, "c")),
        ("pair", pair),
        ("copies", copied(62, "pair")),
        ("copies of copies", copied(64, "copies")),
    ]);
    let drawn = |symbol: &str, room: u64| drawn_with_room(&doc, symbol, room);
    let (widths, used, spent, calls) = drawn("d", crate::SYMBOL_ART_MAX_NODES);
    // Three offsets of 10 pt on each side. The hook gives the art of one instance of "d", two of "c",
    // four of "b" and eight of "a".
    assert_eq!((widths, spent, calls), (vec![160.0; 8], false, 15));
    let (widths, _, spent, _) = drawn("d", used);
    assert_eq!((widths.len(), spent), (8, false), "room for all of it");
    assert!(drawn("d", used - 1).2, "one object too many");
    // With little room, no more art is made once it is used.
    let (_, _, spent, calls) = drawn("d", 6);
    assert!(spent && calls <= 6, "{calls} instances");
    let (widths, _, spent, _) = drawn("copies", crate::SYMBOL_ART_MAX_NODES);
    assert_eq!((widths.len(), spent), (602, false));
    let (widths, _, spent, _) = drawn("copies of copies", crate::SYMBOL_ART_MAX_NODES);
    assert_eq!((widths.len(), spent), (0, true));
}

/// An instance whose linked opacity mask holds an image keeps its own effect after that of the
/// instance or group around it, as the canvas draws it: the 100 pt square halved and then offset by
/// 10 pt is 70 pt wide.
#[test]
fn an_instance_with_a_mask_in_a_symbol_takes_part_with_its_effect_last() {
    let nested = masked_by(with_effect(instance_of(7, "s"), offset_10()), image_node(4), true);
    let halved = with_effect(Node::group(NodeId(23), vec![Arc::new(nested.clone())]), scaled(50.0));
    let doc = doc_with_symbols(vec![
        ("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())])),
        ("outer", Node::group(NodeId(21), vec![Arc::new(nested)])),
        ("halved", Node::group(NodeId(22), vec![Arc::new(halved)])),
    ]);
    for (what, member) in [("instance", with_effect(instance_of(6, "outer"), scaled(50.0))), ("group", instance_of(6, "halved"))] {
        let widths: Vec<f64> = leaf_boxes(&doc, &member).iter().map(|b| b.width().round()).collect();
        assert_eq!(widths, [70.0], "{what}");
    }
}

/// The same goes for one in a repeat inside the symbol, whose copies are made first.
#[test]
fn an_instance_with_a_mask_in_a_symbols_repeat_takes_part_with_its_effect_last() {
    let nested = masked_by(with_effect(instance_of(7, "s"), offset_10()), image_node(4), true);
    let repeat = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(nested)], 200.0, 200.0);
    let doc = doc_with_symbols(vec![
        ("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())])),
        ("outer", Node::group(NodeId(21), vec![Arc::new(Node::new(NodeId(12), NodeKind::Repeat(repeat)))])),
    ]);
    let boxes = leaf_boxes(&doc, &with_effect(instance_of(6, "outer"), scaled(50.0)));
    assert!(!boxes.is_empty());
    for b in boxes {
        assert!((b.width() - 70.0).abs() < 1e-6, "{b:?}");
    }
}

/// A symbol instance in perspective inside another symbol takes part as the canvas draws it, projected
/// after its own effect, also under an effect of the outer instance and without one of its own.
#[test]
fn an_instance_in_perspective_in_a_symbol_takes_part_projected() {
    let square = || Node::group(NodeId(20), vec![Arc::new(square_at_100())]);
    let projected = |mut n: Node| {
        let projection = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.001, 0.0, 1.0];
        let at = vectorcraft_doc::PerspectiveAttachment { projection: Some(projection), ..Default::default() };
        n.extras_mut().perspective = Some(Box::new(at));
        n
    };
    for (what, nested) in [("with an effect", with_effect(instance_of(7, "s"), offset_10())), ("without", instance_of(7, "s"))] {
        let nested = projected(nested);
        let repeat = with_effect(one_cell(nested.clone()), scaled(50.0));
        let doc = doc_with_symbols(vec![
            ("s", square()),
            ("outer", Node::group(NodeId(21), vec![Arc::new(nested.clone())])),
            ("repeat", Node::group(NodeId(22), vec![Arc::new(repeat)])),
        ]);
        let mut drawn = vec![];
        crate::reshape::reshape(Some(&doc), &nested, Some(&square())).unwrap().walk(&mut |c| {
            if matches!(c.kind, NodeKind::Path { .. }) && c.appearance.has_drawn_fill() {
                drawn.extend(c.geometric_bounds());
            }
        });
        let [want] = drawn[..] else { panic!("{what}: one path, not {drawn:?}") };
        // The right side of the square moves in by more than the offset moves it out.
        assert!(want.x1 < 180.0, "{what}: {want:?}");
        for member in [nested, instance_of(6, "outer")] {
            let boxes = leaf_boxes(&doc, &member);
            assert!(boxes.len() == 1 && near(boxes[0], want), "{what}: {boxes:?}, not {want:?}");
        }
        for (around, member) in [("instance", with_effect(instance_of(6, "outer"), scaled(50.0))), ("repeat", instance_of(6, "repeat"))] {
            let halved = leaf_boxes(&doc, &member);
            assert_eq!(halved.len(), 1, "{what}, {around}");
            assert!((halved[0].width() - want.width() / 2.0).abs() < 1e-3, "{what}, {around}: {halved:?}, half of {want:?}");
        }
    }
}

/// A repeat that shows `member` once, where it is.
fn one_cell(member: Node) -> Node {
    let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(member)], 0.0, 0.0);
    if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
        (*rows, *cols) = (1, 1);
    }
    Node::new(NodeId(12), NodeKind::Repeat(grid))
}

/// `n` on a plane in perspective: a point at x is drawn at x / (1 + x / 1000), and its y shrinks alike.
fn on_plane(mut n: Node) -> Node {
    let projection = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.001, 0.0, 1.0];
    let at = vectorcraft_doc::PerspectiveAttachment { projection: Some(projection), ..Default::default() };
    n.extras_mut().perspective = Some(Box::new(at));
    n
}

/// A symbol instance in perspective takes part in a Pathfinder operation as the canvas draws it, its
/// own effect first and then projected, also in a group with an effect, a blend and a repeat, each with
/// and without an effect around it, and in the symbol of an instance there.
#[test]
fn an_instance_in_perspective_takes_part_projected_in_groups_with_effects_blends_and_repeats() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec};
    let square = || Node::group(NodeId(20), vec![Arc::new(square_at_100())]);
    let moved = |n: Node| with_effect(n, effect("distort.transform", serde_json::json!({"moveH": 50})));
    let group = |n: Node| Node::group(NodeId(10), vec![Arc::new(n)]);
    let plain = instance_of(7, "s");
    let arc = effect("warp.arc", serde_json::json!({"bend": 40.0}));
    for (what, flat) in [("plain", plain.clone()), ("offset", with_effect(plain.clone(), offset_10())), ("arc", with_effect(plain, arc))] {
        let nested = on_plane(flat.clone());
        let doc = doc_with_symbols(vec![("s", square()), ("outer", Node::group(NodeId(21), vec![Arc::new(nested.clone())]))]);
        // What the canvas draws for the instance on its own.
        let drawn = crate::reshape::reshape(Some(&doc), &nested, Some(&square())).unwrap();
        let ([want], [without]) = (&leaf_boxes(&doc, &drawn)[..], &leaf_boxes(&doc, &flat)[..]) else { panic!("{what}: one shape each") };
        assert!(want.x1 < without.x1 - 10.0, "{what}: {want:?} is projected, {without:?} is not");
        for member in [nested.clone(), instance_of(6, "outer")] {
            let kinds = ["Pathfinder", "compound shape"];
            let results = united(&doc, &moved(group(member.clone()))).into_iter().zip(united(&doc, &moved(group(drawn.clone()))));
            for (kind, (got, want)) in kinds.into_iter().zip(results) {
                assert!((got.0 - want.0).abs() < 0.1 && near(got.1, want.1), "{what}, {kind}: {got:?}, not {want:?}");
            }
            // The keys are one above the other, so each step has the same left and right side.
            let mut below = member.clone();
            below.id = NodeId(8);
            if let NodeKind::SymbolInstance { xf, .. } = &mut below.kind {
                *xf = craft_geom::Affine::translate((0.0, 400.0));
            }
            let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
            let blend = Node::new(NodeId(11), NodeKind::Blend { children: vec![Arc::new(member.clone()), Arc::new(below)], spec });
            for (around, live, count) in [("blend", blend, 3), ("repeat", one_cell(member), 1)] {
                for (dx, n) in [(0.0, live.clone()), (50.0, moved(live))] {
                    let boxes = leaf_boxes(&doc, &n);
                    assert_eq!(boxes.len(), count, "{what}, {around}, moved by {dx}");
                    for b in boxes {
                        let sides = [b.x0 - want.x0 - dx, b.x1 - want.x1 - dx];
                        assert!(sides.iter().all(|d| d.abs() < 1e-3), "{what}, {around}, moved by {dx}: {b:?}, not {want:?}");
                    }
                }
            }
        }
    }
}

/// An envelope bends the art of an instance in perspective as its plane draws it, as the canvas does,
/// also of one in the symbol of an instance in it, and of one in a repeat there.
#[test]
fn an_envelope_bends_the_art_of_an_instance_in_perspective_as_its_plane_draws_it() {
    let flat = || with_effect(instance_of(7, "s"), offset_10());
    let drawn = || {
        let mut art = Node::group(NodeId(20), vec![Arc::new(square_at_100())]);
        let plane = on_plane(instance_of(7, "s")).projection().unwrap();
        crate::reshape::project_leaves(&mut art, &plane, None);
        with_effect(art, offset_10())
    };
    let boxes = |nested: Node, member: Node| {
        let doc = doc_with_symbols(vec![
            ("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())])),
            ("outer", Node::group(NodeId(21), vec![Arc::new(nested)])),
        ]);
        leaf_boxes(&doc, &arc_envelope(41, member))
    };
    let outer = || instance_of(6, "outer");
    let cases = [
        ("direct", (on_plane(flat()), on_plane(flat())), (drawn(), drawn()), (flat(), flat())),
        ("nested", (on_plane(flat()), outer()), (drawn(), outer()), (flat(), outer())),
        ("nested in a repeat", (one_cell(on_plane(flat())), outer()), (one_cell(drawn()), outer()), (one_cell(flat()), outer())),
    ];
    for (what, got, want, flat) in cases {
        let [got, want, flat] = [got, want, flat].map(|(nested, member)| boxes(nested, member));
        assert_eq!((got.len(), want.len(), flat.len()), (2, 2, 2), "{what}");
        assert!(flat[1].x1 - want[1].x1 > 1.0, "{what}: the plane moves the art");
        for (a, b) in got.into_iter().zip(want) {
            assert!(near(a, b), "{what}: {a:?}, not {b:?}");
        }
    }
}

/// Outside a Pathfinder operation, evaluating a group leaves an instance in perspective an instance on
/// its plane, with and without an effect of its own, for the canvas and the exports to draw.
#[test]
fn evaluating_a_group_leaves_an_instance_in_perspective_on_its_plane() {
    let doc = doc_with_symbols(vec![("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())]))]);
    for (what, instance) in [("plain", instance_of(7, "s")), ("offset", with_effect(instance_of(7, "s"), offset_10()))] {
        let n = on_plane(instance);
        for around in [Node::group(NodeId(10), vec![Arc::new(n.clone())]), one_cell(n.clone())] {
            let art = crate::reshape::outlined_members(Some(&doc), &around);
            let mut left = vec![];
            art.walk(&mut |c| {
                if matches!(c.kind, NodeKind::SymbolInstance { .. }) {
                    left.push((c.projection().map(|h| h.to_array()), c.appearance.effects.len(), c.extras().inside_symbols.is_some()));
                }
            });
            assert_eq!(left, [(n.projection().map(|h| h.to_array()), n.appearance.effects.len(), false)], "{what}");
        }
    }
}

/// The art of instances in perspective with effects in a blend counts toward the symbol art of the
/// operation, which is refused with room for one object less.
#[test]
fn the_art_of_a_blends_instances_in_perspective_counts_toward_the_symbol_art() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec};
    let doc = doc_with_symbols(vec![("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())]))]);
    let hook = |c: &Node| crate::outline_object(Some(&doc), c);
    let keys = [(6, 0.0), (7, 400.0)].map(|(id, y)| {
        let xf = craft_geom::Affine::translate((0.0, y));
        let key = Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "s".into(), xf });
        Arc::new(on_plane(with_effect(key, offset_10())))
    });
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
    let blend = Node::new(NodeId(11), NodeKind::Blend { children: keys.into(), spec });
    let nodes = SymbolNodes::default();
    shape_art_in(Some(&doc), &blend, Some(&hook), &nodes).unwrap();
    let used = crate::SYMBOL_ART_MAX_NODES - nodes.left();
    // The group of each of the three instances, that of the symbol and the square.
    assert!(used >= 9, "{used}");
    for (room, spent) in [(used, false), (used - 1, true)] {
        nodes.restart_with(room);
        let _ = shape_art_in(Some(&doc), &blend, Some(&hook), &nodes);
        assert_eq!(nodes.spent(), spent, "room for {room} of {used}");
    }
}

/// The copies that an instance's Transform effect makes in a repeat of an instance in perspective nested
/// in its symbol count toward the symbol art with all the objects of that instance: 301 copies of more
/// than twenty squares do not fit in 5,000 objects.
#[test]
fn the_copies_of_a_nested_instance_in_perspective_in_a_repeat_count_with_all_its_art() {
    let squares = Node::group(NodeId(20), (30..50).map(|id| Arc::new(white_square(id))).collect());
    let nested = on_plane(with_effect(instance_of(7, "squares"), offset_10()));
    let doc = doc_with_symbols(vec![("squares", squares), ("held", Node::group(NodeId(21), vec![Arc::new(nested)]))]);
    let hook = |c: &Node| crate::outline_object(Some(&doc), c);
    let copies = effect("distort.transform", serde_json::json!({"moveH": 0.01, "copies": 300}));
    let repeat = one_cell(with_effect(instance_of(6, "held"), copies));
    for (room, spent) in [(5000, true), (crate::SYMBOL_ART_MAX_NODES, false)] {
        let nodes = SymbolNodes::default();
        nodes.restart_with(room);
        let _ = shape_art_in(Some(&doc), &repeat, Some(&hook), &nodes);
        assert_eq!(nodes.spent(), spent, "room for {room}");
    }
}

/// An instance whose symbol holds a square and an instance of a symbol of twenty squares takes part as
/// the one square when there is room for five objects, flat and in perspective.
#[test]
fn an_instance_keeps_the_art_that_fits_beside_a_nested_one_past_the_symbol_art() {
    let squares = Node::group(NodeId(20), (30..50).map(|id| Arc::new(white_square(id))).collect());
    let held = Node::group(NodeId(21), vec![Arc::new(square_at_100()), Arc::new(instance_of(7, "squares"))]);
    let doc = doc_with_symbols(vec![("squares", squares), ("held", held)]);
    let hook = |c: &Node| crate::outline_object(Some(&doc), c);
    let flat = instance_of(6, "held");
    for (what, n) in [("flat", flat.clone()), ("in perspective", on_plane(flat))] {
        for (room, shapes) in [(5, 1), (crate::SYMBOL_ART_MAX_NODES, 21)] {
            let nodes = SymbolNodes::default();
            nodes.restart_with(room);
            let mut out = vec![];
            leaves(Some(&doc), &n, Some(&hook), &nodes, &mut out);
            assert_eq!((out.len(), nodes.spent()), (shapes, shapes == 1), "{what}, room for {room}");
        }
    }
}

/// An instance in perspective is left out when the copies that a group in its symbol makes do not fit, and
/// the operation around it is told so.
#[test]
fn an_instance_whose_members_copies_do_not_fit_spends_the_symbol_art() {
    let copies = effect("distort.transform", serde_json::json!({"moveH": 20, "copies": 50}));
    let copied = with_effect(Node::group(NodeId(22), vec![Arc::new(white_square(30)), Arc::new(white_square(31))]), copies);
    let doc = doc_with_symbols(vec![("s", Node::group(NodeId(20), vec![Arc::new(copied)]))]);
    let hook = |c: &Node| crate::outline_object(Some(&doc), c);
    let n = on_plane(instance_of(6, "s"));
    for (room, spent) in [(40, true), (crate::SYMBOL_ART_MAX_NODES, false)] {
        let nodes = SymbolNodes::default();
        nodes.restart_with(room);
        let mut out = vec![];
        leaves(Some(&doc), &n, Some(&hook), &nodes, &mut out);
        assert_eq!((out.is_empty(), nodes.spent()), (spent, spent), "room for {room}");
    }
}

/// The effect of an instance in a repeat, itself in the symbol of an instance in perspective, runs
/// before the projection of that instance in a group with an effect: the 100 pt square is offset by
/// 10 pt to 90 and 210, and then projected.
#[test]
fn the_effects_in_the_live_objects_of_an_instance_in_perspective_run_before_its_projection() {
    let shadow = effect("stylize.dropShadow", serde_json::json!({}));
    let repeat = with_effect(one_cell(with_effect(instance_of(7, "s"), offset_10())), shadow);
    let doc = doc_with_symbols(vec![
        ("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())])),
        ("outer", Node::group(NodeId(21), vec![Arc::new(repeat)])),
    ]);
    let moved = effect("distort.transform", serde_json::json!({"moveH": 50}));
    let group = with_effect(Node::group(NodeId(10), vec![Arc::new(on_plane(instance_of(6, "outer")))]), moved);
    let boxes = leaf_boxes(&doc, &group);
    let [b] = boxes[..] else { panic!("one shape, not {boxes:?}") };
    let sides = [90.0, 210.0].map(|x| x / (1.0 + x / 1000.0) + 50.0);
    assert!((b.x0 - sides[0]).abs() < 1e-3 && (b.x1 - sides[1]).abs() < 1e-3, "{b:?}, not {sides:?}");
}

/// The box of flat rectangle `r` as [`on_plane`] draws it: its near side is the taller one.
fn on_plane_box(r: Rect) -> Rect {
    let (near_side, far_side) = (1.0 + r.x0 / 1000.0, 1.0 + r.x1 / 1000.0);
    Rect::new(r.x0 / near_side, r.y0 / far_side, r.x1 / far_side, r.y1 / near_side)
}

/// The art in the symbol of an instance that only its perspective reshapes is drawn on its plane: each 100 pt
/// square has its corners projected. The geometry and Pathfinder effects of the groups, compound shapes and
/// objects in the symbol, those in a group with a 3D effect included, run before that, and are then gone.
#[test]
fn the_art_of_an_instance_in_perspective_is_drawn_on_its_plane_with_its_effects() {
    fn shapes_in(n: &Node, boxes: &mut Vec<Rect>) {
        match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } if !n.is_clipping_path() => boxes.extend(n.geometric_bounds()),
            _ => n.children().into_iter().flatten().for_each(|c| shapes_in(c, boxes)),
        }
    }
    let pair = || {
        let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(square_at_100())], 10.0, 0.0);
        if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
            (*rows, *cols) = (1, 2);
        }
        Node::new(NodeId(12), NodeKind::Repeat(grid))
    };
    let around = |n: Node| Node::group(NodeId(13), vec![Arc::new(n)]);
    let mut shape = around(pair());
    shape.extras_mut().compound_shape = true;
    let woven = Node::new(NodeId(12), NodeKind::Intertwine { children: vec![Arc::new(square_at_100())] });
    // Without a bend, the envelope draws the square as it is.
    let mut envelope = in_an_envelope(Arc::new(square_at_100()));
    let NodeKind::Envelope { kind, .. } = &mut envelope.kind else { panic!("an envelope") };
    let vectorcraft_doc::live::EnvelopeKind::Warp { bend, .. } = &mut **kind else { panic!("a warp") };
    *bend = 0.0;
    let empty = || serde_json::json!({});
    let extrude = || effect("threeD.extrude", empty());
    let grown = || with_effect(around(square_at_100()), offset_10());
    let solid = with_effect(square_at_100(), extrude());
    let halved = with_effect(around(with_effect(square_at_100(), scaled(50.0))), extrude());
    // Its own stroke builds no solid, so it adds no shape.
    let mut stroked = grown();
    stroked.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 2.0)));
    // The left and right sides of the flat shapes, and how far they reach above and below the square.
    type Shapes<'a> = (&'a [(f64, f64)], f64);
    let cases: [(&str, Node, Shapes); _] = [
        ("a group with a stroke and an effect in one with a 3D effect", with_effect(around(stroked), extrude()), (&[(90.0, 210.0)], 10.0)),
        ("an envelope", envelope, (&[(100.0, 200.0)], 0.0)),
        ("a placed document", Node::new(NodeId(12), placed_square("in-a-symbol-in-perspective")), (&[(100.0, 200.0)], 0.0)),
        ("a repeat in a group with a Pathfinder effect", with_effect(around(pair()), effect("pathfinder.add", empty())), (&[(100.0, 310.0)], 0.0)),
        ("a repeat in a group with a 3D effect", with_effect(around(pair()), extrude()), (&[(100.0, 200.0), (210.0, 310.0)], 0.0)),
        ("a repeat", pair(), (&[(100.0, 200.0), (210.0, 310.0)], 0.0)),
        ("a blend", blend_of_squares(), (&[(100.0, 200.0), (200.0, 300.0), (300.0, 400.0)], 0.0)),
        ("an Intertwine group", woven, (&[(100.0, 200.0)], 0.0)),
        ("a repeat in a group with an effect", with_effect(around(pair()), offset_10()), (&[(90.0, 210.0), (200.0, 320.0)], 10.0)),
        ("a repeat in a compound shape", shape, (&[(100.0, 310.0)], 0.0)),
        ("a group with an effect", grown(), (&[(90.0, 210.0)], 10.0)),
        ("a group with an effect in a plain group", around(grown()), (&[(90.0, 210.0)], 10.0)),
        ("a square with an effect", with_effect(square_at_100(), offset_10()), (&[(90.0, 210.0)], 10.0)),
        ("a group with an effect in one with a 3D effect", with_effect(around(grown()), extrude()), (&[(90.0, 210.0)], 10.0)),
        // The square is halved to 50 pt before the offset adds 10 pt on each side.
        ("a halved square in a 3D group with an effect around it", with_effect(around(halved), offset_10()), (&[(115.0, 185.0)], -15.0)),
        ("a group with an effect around an object with a 3D effect", with_effect(around(solid), offset_10()), (&[(90.0, 210.0)], 10.0)),
    ];
    for (what, member, (sides, reach)) in cases {
        let symbol = Node::group(NodeId(21), vec![Arc::new(member)]);
        let doc = doc_with_symbols(vec![("s", symbol.clone())]);
        let art = crate::reshape::as_art(Some(&doc), &on_plane(instance_of(6, "s")), Some(&symbol)).unwrap();
        art.walk(&mut |n| assert!(crate::reshape::geometry_effects(n).is_empty(), "{what}: an effect is left on {n:?}"));
        let mut boxes = vec![];
        shapes_in(&art, &mut boxes);
        boxes.sort_by(|a, b| a.x0.total_cmp(&b.x0));
        assert_eq!(boxes.len(), sides.len(), "{what}: {boxes:?}");
        for (got, &(left, right)) in boxes.iter().zip(sides) {
            let want = on_plane_box(Rect::new(left, 100.0 - reach, right, 200.0 + reach));
            assert!(near(*got, want), "{what}: {got:?}, not {want:?}");
        }
    }
}

/// The Offset Path of a group's own fill runs before the plane too: the fill paints the offset square,
/// projected, beside the square itself.
#[test]
fn the_effect_of_a_groups_own_fill_in_a_symbol_runs_before_the_plane() {
    let mut painted = Node::group(NodeId(13), vec![Arc::new(square_at_100())]);
    painted.appearance = black().into();
    painted.appearance.items[0].effects_mut().push(offset_10());
    let symbol = Node::group(NodeId(21), vec![Arc::new(painted)]);
    let doc = doc_with_symbols(vec![("s", symbol.clone())]);
    let art = crate::reshape::as_art(Some(&doc), &on_plane(instance_of(6, "s")), Some(&symbol)).unwrap();
    let mut boxes = vec![];
    art.walk(&mut |n| {
        if matches!(n.kind, NodeKind::Path { .. }) && (n.appearance.has_drawn_fill() || n.appearance.has_drawn_stroke()) {
            boxes.extend(n.geometric_bounds());
        }
    });
    boxes.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    let want = [(90.0, 210.0), (100.0, 200.0)].map(|(low, high)| on_plane_box(Rect::new(low, low, high, high)));
    assert!(matches!(boxes[..], [fill, square] if near(fill, want[0]) && near(square, want[1])), "{boxes:?}, not {want:?}");
}

/// A stroke of no weight in a symbol draws once the instance adds a Rasterize on white to the strokes. The
/// effects that run before that keep it: those of a group, of a stroke or a fill, of the instance, and of an
/// instance inside the one that adds the Rasterize. With a transparent Rasterize no stroke draws.
#[test]
fn effects_in_a_symbol_keep_a_stroke_of_no_weight_that_draws_with_the_rasterize_of_the_instance() {
    let weightless = || Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.0);
    let stroked_group = || {
        let mut group = Node::group(NodeId(13), vec![Arc::new(square_at_100())]);
        group.appearance = weightless().into();
        group
    };
    let mut own_effect = stroked_group();
    own_effect.appearance.stroke_mut().unwrap().effects.push(offset_10());
    let mut beside_a_fill = square_at_100();
    beside_a_fill.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 0.0).into();
    beside_a_fill.appearance.fill_mut().unwrap().effects.push(offset_10());
    // An empty group in front is no shape, and neither is an object that its effects leave nothing of, so the
    // shape that Add or Exclude makes has the paint of the square.
    let combined = |operation: &str, members: Vec<Node>| {
        let group = Node::group(NodeId(14), members.into_iter().map(Arc::new).collect());
        with_effect(group, effect(&format!("pathfinder.{operation}"), serde_json::json!({})))
    };
    let shrunk_away = || effect("path.offsetPath", serde_json::json!({"offset": -60}));
    let front = || Node::path(NodeId(15), shapes::rectangle(Rect::new(150.0, 100.0, 250.0, 200.0)), black());
    let emptied = || with_effect(front(), shrunk_away());
    let mut emptied_by_fill = front();
    emptied_by_fill.appearance.fill_mut().unwrap().effects.push(shrunk_away());
    let added = combined("add", vec![beside_a_fill.clone(), Node::group(NodeId(15), vec![])]);
    let guide = Node::new(NodeId(17), NodeKind::RulerGuide { vertical: true, pos: 150.0, angle: 0.0, artboard: None });
    let added_to_guide = combined("add", vec![beside_a_fill.clone(), Node::group(NodeId(15), vec![Arc::new(guide)])]);
    let added_to_emptied = combined("add", vec![beside_a_fill.clone(), emptied()]);
    // Two lines in one member have no area together, so they are no shape in front either.
    let line = |id: u64, y: f64| {
        let mut line = BezPath::new();
        line.move_to(Point::new(150.0, y));
        line.line_to(Point::new(250.0, y));
        Arc::new(Node::path(NodeId(id), PathData::from_bezpath(&line), black()))
    };
    let added_to_lines = combined("add", vec![beside_a_fill.clone(), Node::group(NodeId(15), vec![line(18, 120.0), line(19, 180.0)])]);
    let excluded = combined("exclude", vec![beside_a_fill.clone(), emptied()]);
    let added_to_emptied_fill = combined("add", vec![beside_a_fill.clone(), emptied_by_fill.clone()]);
    let one_member = Node::group(NodeId(16), vec![Arc::new(beside_a_fill.clone()), Arc::new(emptied_by_fill)]);
    let added_in_one_member = combined("add", vec![one_member]);
    let grown = || with_effect(stroked_group(), offset_10());
    let moved_in = |member: Node| Node::group(NodeId(21), vec![Arc::new(member)]);
    let inner = Node::group(NodeId(22), vec![Arc::new(with_effect(instance_of(7, "s"), offset_10()))]);
    let bare = || instance_of(6, "s");
    let square = |low: f64, high: f64| Rect::new(low, low, high, high);
    // The art of symbol "s", the art of the symbol shown, the instance, and the box of the stroke.
    let cases = [
        ("a group's effect", moved_in(grown()), None, on_plane(bare()), on_plane_box(square(90.0, 210.0))),
        ("the stroke's effect", moved_in(own_effect), None, on_plane(bare()), on_plane_box(square(90.0, 210.0))),
        ("the effect of the fill beside it", moved_in(beside_a_fill), None, on_plane(bare()), on_plane_box(square(100.0, 200.0))),
        ("Add with an empty group", moved_in(added), None, on_plane(bare()), on_plane_box(square(100.0, 200.0))),
        ("Add with a guide", moved_in(added_to_guide), None, on_plane(bare()), on_plane_box(square(100.0, 200.0))),
        ("Add with an emptied object", moved_in(added_to_emptied), None, on_plane(bare()), on_plane_box(square(100.0, 200.0))),
        ("Add with two lines", moved_in(added_to_lines), None, on_plane(bare()), on_plane_box(square(100.0, 200.0))),
        ("Exclude with an emptied object", moved_in(excluded), None, on_plane(bare()), on_plane_box(square(100.0, 200.0))),
        ("Add with an emptied fill", moved_in(added_to_emptied_fill), None, on_plane(bare()), on_plane_box(square(100.0, 200.0))),
        ("Add with an emptied fill in one member", moved_in(added_in_one_member), None, on_plane(bare()), on_plane_box(square(100.0, 200.0))),
        ("the instance's effect", moved_in(grown()), None, with_effect(bare(), offset_10()), square(80.0, 220.0)),
        ("a nested instance", moved_in(grown()), Some(inner), on_plane(instance_of(6, "o")), on_plane_box(square(80.0, 220.0))),
    ];
    for (what, symbol, outer, instance, want) in cases {
        let shown = outer.unwrap_or_else(|| symbol.clone());
        let doc = doc_with_symbols(vec![("s", symbol), ("o", shown.clone())]);
        let strokes = |background: &str| {
            let mut instance = instance.clone();
            instance.appearance.items = Appearance::basic(Paint::None, Paint::None, 1.0).items;
            instance.appearance.stroke_mut().unwrap().effects.push(effect("rasterize", serde_json::json!({"background": background})));
            let art = crate::reshape::as_art(Some(&doc), &instance, Some(&shown)).unwrap();
            let mut boxes = vec![];
            art.walk(&mut |n| {
                if n.appearance.items.iter().any(|i| !i.is_fill() && draws(i)) {
                    boxes.extend(n.geometric_bounds());
                }
            });
            boxes
        };
        let drawn = strokes("white");
        assert!(matches!(drawn[..], [stroke] if near(stroke, want)), "{what}: {drawn:?}, not {want:?}");
        let drawn = strokes("transparent");
        assert!(drawn.is_empty(), "{what}: {drawn:?}");
    }
}

/// The opacity of a group's fill or stroke fades each shape it paints and not the white background of the
/// Rasterize that the instance adds after the group's Offset Path has run.
#[test]
fn the_opacity_of_a_groups_paint_stays_under_the_rasterize_that_an_instance_adds() {
    let second = Node::path(NodeId(2), shapes::rectangle(Rect::new(300.0, 100.0, 400.0, 200.0)), black());
    let ink = || Paint::solid(Color::BLACK);
    for (what, mut paint) in [("a fill", Appearance::basic(ink(), Paint::None, 0.0)), ("a stroke", Appearance::basic(Paint::None, ink(), 0.0))] {
        paint.fill_mut().unwrap().opacity = 0.5;
        paint.stroke_mut().unwrap().opacity = 0.5;
        let mut group = Node::group(NodeId(13), vec![Arc::new(square_at_100()), Arc::new(second.clone())]);
        group.appearance = paint.into();
        let symbol = Node::group(NodeId(21), vec![Arc::new(with_effect(group, offset_10()))]);
        let doc = doc_with_symbols(vec![("s", symbol.clone())]);
        let mut instance = on_plane(instance_of(6, "s"));
        instance.appearance = Appearance::basic(Paint::None, Paint::None, 1.0).into();
        for item in &mut instance.appearance.items {
            item.effects_mut().push(effect("rasterize", serde_json::json!({"background": "white"})));
        }
        let art = crate::reshape::as_art(Some(&doc), &instance, Some(&symbol)).unwrap();
        let (mut faded_rows, mut faded_groups) = (0, 0);
        art.walk(&mut |n| {
            faded_rows += n.appearance.items.iter().filter(|i| draws(i) && i.opacity() < 1.0).count();
            faded_groups += usize::from(n.opacity < 1.0);
        });
        assert_eq!((faded_rows, faded_groups), (2, 0), "{what}");
    }
}

/// The same for the pieces that a Pathfinder effect around that group leaves: Trim keeps its fill, which takes
/// the Rasterize of the instance's fill, and Outline makes a stroke of it, which takes that of its stroke.
#[test]
fn the_opacity_of_a_groups_fill_stays_under_the_rasterize_on_the_pieces_of_a_pathfinder_effect() {
    let second = Node::path(NodeId(2), shapes::rectangle(Rect::new(300.0, 100.0, 400.0, 200.0)), black());
    let mut group = Node::group(NodeId(13), vec![Arc::new(square_at_100()), Arc::new(second)]);
    group.appearance = black().into();
    group.appearance.fill_mut().unwrap().opacity = 0.5;
    let grown = with_effect(group, offset_10());
    for (operation, on_fill) in [("pathfinder.trim", true), ("pathfinder.outline", false)] {
        let cut = Node::group(NodeId(14), vec![Arc::new(grown.clone())]);
        let symbol = Node::group(NodeId(21), vec![Arc::new(with_effect(cut, effect(operation, serde_json::json!({}))))]);
        let doc = doc_with_symbols(vec![("s", symbol.clone())]);
        let mut instance = on_plane(instance_of(6, "s"));
        instance.appearance = Appearance::basic(Paint::None, Paint::None, 1.0).into();
        for item in instance.appearance.items.iter_mut().filter(|i| i.is_fill() == on_fill) {
            item.effects_mut().push(effect("rasterize", serde_json::json!({"background": "white"})));
        }
        let art = crate::reshape::as_art(Some(&doc), &instance, Some(&symbol)).unwrap();
        let (mut faded_rows, mut faded_nodes) = (0, 0);
        art.walk(&mut |n| {
            faded_rows += n.appearance.items.iter().filter(|i| draws(i) && i.opacity() < 1.0).count();
            faded_nodes += usize::from(n.opacity < 1.0);
        });
        assert!(faded_rows > 0 && faded_nodes == 0, "{operation}: {faded_rows} fills and strokes, {faded_nodes} objects");
    }
}

/// These operations remove the stroke of the front object, so a stroke of no weight that the Rasterize of the
/// instance would draw does not change the shape it cuts with: the front rectangle, 10 pt larger by the effect
/// of its fill, leaves a piece of the back square that is 40 pt wide.
#[test]
fn operations_in_a_symbol_that_remove_strokes_cut_the_same_shapes_with_the_rasterize_of_the_instance() {
    let mut paint = Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 0.0);
    paint.fill_mut().unwrap().effects.push(offset_10());
    let front = Node::path(NodeId(2), shapes::rectangle(Rect::new(150.0, 50.0, 300.0, 250.0)), paint);
    let group = Node::group(NodeId(13), vec![Arc::new(square_at_100()), Arc::new(front)]);
    let want = on_plane_box(Rect::new(100.0, 100.0, 140.0, 200.0));
    for operation in ["trim", "hardMix", "softMix", "outline", "subtract"] {
        let cut = with_effect(group.clone(), effect(&format!("pathfinder.{operation}"), serde_json::json!({})));
        let symbol = Node::group(NodeId(21), vec![Arc::new(cut)]);
        let doc = doc_with_symbols(vec![("s", symbol.clone())]);
        for background in ["transparent", "white"] {
            let mut instance = on_plane(instance_of(6, "s"));
            instance.appearance = Appearance::basic(Paint::None, Paint::None, 1.0).into();
            instance.appearance.stroke_mut().unwrap().effects.push(effect("rasterize", serde_json::json!({"background": background})));
            let art = crate::reshape::as_art(Some(&doc), &instance, Some(&symbol)).unwrap();
            let mut sides = vec![];
            art.walk(&mut |n| {
                if matches!(n.kind, NodeKind::Path { .. }) && (n.appearance.has_drawn_fill() || n.appearance.has_drawn_stroke()) {
                    sides.extend(n.geometric_bounds().map(|b| (b.x0, b.x1)));
                }
            });
            let cut_there = |&(left, right): &(f64, f64)| (left - want.x0).abs() < 0.05 && (right - want.x1).abs() < 0.05;
            assert!(sides.iter().any(cut_there), "{operation}, {background}: {sides:?}, not {want:?}");
        }
    }
}

/// The area of a compound shape has none of the strokes of its members, and an opacity mask takes no effects of
/// an instance. A stroke of no weight in them therefore does not count while the art of an instance with a
/// Rasterize on white is made: the effect of the fill beside it still makes the square 10 pt larger.
#[test]
fn compound_shapes_and_opacity_masks_keep_their_shapes_in_an_instance_with_a_rasterize_on_strokes() {
    let mut member = square_at_100();
    member.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 0.0).into();
    member.appearance.fill_mut().unwrap().effects.push(offset_10());
    let added = with_effect(Node::group(NodeId(13), vec![Arc::new(member)]), effect("pathfinder.add", serde_json::json!({})));
    let mut compound = Node::group(NodeId(14), vec![Arc::new(added.clone())]);
    compound.extras_mut().compound_shape = true;
    let mask = vectorcraft_doc::OpacityMask::new(added, true);
    let mut instance = instance_of(6, "s");
    instance.appearance = Appearance::basic(Paint::None, Paint::None, 1.0).into();
    instance.appearance.stroke_mut().unwrap().effects.push(effect("rasterize", serde_json::json!({"background": "white"})));
    let want = Rect::new(90.0, 90.0, 210.0, 210.0);
    let check = |when: &str| {
        let area = compound_shape_area(None, &compound, None).unwrap().bounds().unwrap();
        assert!(near(area, want), "the compound shape {when}: {area:?}");
        let mut boxes = vec![];
        drawn_mask(None, &mask).unwrap().walk(&mut |n| {
            if matches!(n.kind, NodeKind::Path { .. }) && (n.appearance.has_drawn_fill() || n.appearance.has_drawn_stroke()) {
                boxes.extend(n.geometric_bounds());
            }
        });
        assert!(matches!(boxes[..], [one] if near(one, want)), "the mask {when}: {boxes:?}");
    };
    check("alone");
    let pending = crate::PendingRowEffects::enter(&instance);
    assert!(pending.is_some());
    check("in the instance");
}

/// A clipping path takes no effects of an instance around it. Its Intersect effect therefore cuts the back
/// square with the front rectangle as the effect of its fill draws it, from 140 pt, and the stroke of no weight
/// beside that fill does not count while the art of an instance with a Rasterize on white is made.
#[test]
fn a_clipping_path_with_a_pathfinder_effect_keeps_its_region_in_an_instance_with_a_rasterize_on_strokes() {
    let mut paint = Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 0.0);
    paint.fill_mut().unwrap().effects.push(offset_10());
    let front = Node::path(NodeId(2), shapes::rectangle(Rect::new(150.0, 50.0, 300.0, 250.0)), paint);
    let members = Node::group(NodeId(13), vec![Arc::new(square_at_100()), Arc::new(front)]);
    let clip = with_effect(members, effect("pathfinder.intersect", serde_json::json!({})));
    // The operation places its edges to within its precision.
    let near = |a: Rect, b: Rect| [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() < 0.05);
    let want = Rect::new(140.0, 100.0, 200.0, 200.0);
    let check = |when: &str| {
        let (_, region) = clipped_region(&clip);
        assert!(near(region, want), "the region {when}: {region:?}");
        let mut group = clip_group_of(clip.clone());
        members_as_drawn(None, &mut group);
        let (_, drawn) = clipped_region(group.clipping_path().unwrap());
        assert!(near(drawn, want), "the drawn clip group {when}: {drawn:?}");
    };
    check("alone");
    let mut instance = instance_of(6, "s");
    instance.appearance = Appearance::basic(Paint::None, Paint::None, 1.0).into();
    instance.appearance.stroke_mut().unwrap().effects.push(effect("rasterize", serde_json::json!({"background": "white"})));
    let pending = crate::PendingRowEffects::enter(&instance);
    assert!(pending.is_some());
    check("in the instance");
}

/// A Pathfinder effect around a group keeps a stroke of no weight that draws with a Rasterize on white: a stroke
/// of that group, and one of an object in it beside a fill of the group. The Rasterize is on the stroke itself
/// or on the strokes of an instance around the art. With a transparent Rasterize the stroke does not draw.
#[test]
fn pathfinder_effects_keep_the_strokes_of_no_weight_of_nested_groups_that_draw_with_a_rasterize() {
    let rasterize = |background: &str| effect("rasterize", serde_json::json!({"background": background}));
    let stroked = |fill: Paint, on_stroke: Option<&str>| {
        let mut paint = Appearance::basic(fill, Paint::solid(Color::BLACK), 0.0);
        paint.stroke_mut().unwrap().effects.extend(on_stroke.map(rasterize));
        paint
    };
    let nested = |member: Appearance, own: Appearance| {
        let mut square = square_at_100();
        square.appearance = member.into();
        let mut group = Node::group(NodeId(13), vec![Arc::new(square)]);
        group.appearance = own.into();
        group
    };
    let drawn_strokes = |nested: Node, operation: &str| {
        let around = with_effect(Node::group(NodeId(14), vec![Arc::new(nested)]), effect(operation, serde_json::json!({})));
        let pieces = pathfinder_children(None, &around, None).unwrap();
        pieces.iter().flat_map(|p| p.appearance.items.iter()).filter(|i| !i.is_fill() && draws(i)).count()
    };
    for (background, count) in [("white", 1), ("transparent", 0)] {
        for operation in ["pathfinder.divide", "pathfinder.add"] {
            let both = |on_stroke: Option<&str>| {
                let of_group = nested(black(), stroked(Paint::None, on_stroke));
                let of_member = nested(stroked(Paint::solid(Color::BLACK), on_stroke), black());
                [of_group, of_member].map(|n| drawn_strokes(n, operation))
            };
            assert_eq!(both(Some(background)), [count, count], "{operation}, {background} on the stroke");
            let mut instance = instance_of(6, "s");
            instance.appearance = Appearance::basic(Paint::None, Paint::None, 1.0).into();
            instance.appearance.stroke_mut().unwrap().effects.push(rasterize(background));
            let _pending = crate::PendingRowEffects::enter(&instance);
            assert_eq!(both(None), [count, count], "{operation}, {background} on the instance");
        }
    }
    // The opacity of an object moves onto its fills and strokes there, where it would not fade the white
    // background, so the stroke of a transparent object is left out.
    let mut faded = nested(stroked(Paint::solid(Color::BLACK), Some("white")), black());
    Arc::make_mut(&mut faded.children_mut().unwrap()[0]).opacity = 0.5;
    assert_eq!(drawn_strokes(faded, "pathfinder.divide"), 0);
}

/// The fill of an object in a group that isolates its blending multiplies with a stroke of no weight of that
/// group that draws, and not with the art below the group. The piece that Divide leaves of it keeps both, for
/// a fill in Multiply mode and for a stroke with a Drop Shadow in that mode.
#[test]
fn divide_keeps_the_isolation_of_a_nested_group_whose_stroke_of_no_weight_draws() {
    let shadow = effect("stylize.dropShadow", serde_json::json!({"mode": "multiply"}));
    for (blend, shadows) in [(BlendMode::Multiply, None), (BlendMode::Normal, Some(shadow))] {
        let mut square = square_at_100();
        square.appearance.fill_mut().unwrap().blend = blend;
        let mut group = Node::group(NodeId(13), vec![Arc::new(square)]);
        let mut paint = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.0);
        paint.stroke_mut().unwrap().effects.push(effect("rasterize", serde_json::json!({"background": "white"})));
        paint.stroke_mut().unwrap().effects.extend(shadows);
        group.appearance = paint.into();
        group.isolate = true;
        let around = with_effect(Node::group(NodeId(14), vec![Arc::new(group)]), effect("pathfinder.divide", serde_json::json!({})));
        let pieces = pathfinder_children(None, &around, None).unwrap();
        let [piece] = pieces.as_slice() else { panic!("one piece, not {}", pieces.len()) };
        assert_eq!((piece.isolate, piece.appearance.fill().unwrap().blend), (true, blend));
    }
}

/// The objects that the Transform effect of a group of two squares adds before a plane takes it. The group and
/// its three copies count as four groups of three objects each, in one group: 17 objects, 14 more than before.
/// A group with a 3D effect keeps its effects past the plane and adds none.
#[test]
fn copies_before_a_plane_leave_out_the_groups_with_a_3d_effect() {
    let copied = |second: Node, own: Appearance| {
        let mut group = Node::group(NodeId(13), vec![Arc::new(square_at_100()), Arc::new(second)]);
        group.appearance = own.into();
        with_effect(group, effect("distort.transform", serde_json::json!({"moveH": 1, "copies": 3})))
    };
    let plain = || copied(white_square(14), Appearance::default());
    let stroked = || copied(white_square(14), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0));
    let mut grown = white_square(14);
    grown.appearance.items[0].effects_mut().push(offset_10());
    let solid = |n: Node| with_effect(Node::group(NodeId(15), vec![Arc::new(n)]), effect("threeD.extrude", serde_json::json!({})));
    let cases = [
        ("a group", vec![plain()], 14),
        ("a group with a stroke", vec![stroked()], 14),
        ("a group around a fill with an effect", vec![copied(grown, Appearance::default())], 14),
        ("a group and one with a stroke", vec![plain(), stroked()], 28),
        ("a group in one with a 3D effect", vec![solid(plain())], 14),
        ("a group with a stroke in one with a 3D effect", vec![solid(stroked())], 14),
        ("a group with a 3D effect of its own", vec![with_effect(plain(), effect("threeD.extrude", serde_json::json!({})))], 0),
    ];
    for (what, members, want) in cases {
        let art = Node::group(NodeId(16), members.into_iter().map(Arc::new).collect());
        assert_eq!(crate::reshape::shown_copies(&art), want, "{what}");
    }
}

/// Three copies of a group of two squares in an instance in perspective count as 14 more objects for print.
/// With room for 1000 all are made, eight squares in all. With room for 13, none is made.
#[test]
fn print_copies_before_a_plane_past_the_artwork_limit_are_refused_before_any_is_made() {
    use crate::distort::COPIES_MADE;
    let copies = effect("distort.transform", serde_json::json!({"moveH": 1, "copies": 3}));
    let pair = Node::group(NodeId(13), vec![Arc::new(square_at_100()), Arc::new(white_square(14))]);
    let flat = Node::group(NodeId(16), vec![Arc::new(with_effect(pair, copies))]);
    let run = |mut left: usize| {
        let mut art = flat.clone();
        COPIES_MADE.set(0);
        let drawn = crate::reshape::draw_print_members(&mut art, &on_plane(instance_of(6, "s")), None, &mut left, false);
        let mut squares = 0;
        art.walk(&mut |c| squares += usize::from(c.path_data().is_some()));
        (drawn, COPIES_MADE.get(), squares)
    };
    let (drawn, made, squares) = run(1000);
    assert!(drawn, "room for 1000 objects");
    assert_eq!(squares, 8);
    assert!(made >= 3, "{made} copies made");
    assert_eq!(run(13), (false, 0, 2), "room for 13 objects");
}

/// Print finds a symbol that shows itself at any depth of the symbols that a symbol places. Two symbols
/// that place the same third one show nothing in itself. A refusal gives no answer. The answer for each symbol
/// is kept, and that of a symbol on the way to it too.
#[test]
fn print_finds_a_symbol_in_itself_at_any_depth() {
    let placing = |names: &[&str]| Node::group(NodeId(20), names.iter().map(|name| Arc::new(instance_of(6, name))).collect());
    let doc = doc_with_symbols(vec![
        ("leaf", white_square(1)),
        ("left", placing(&["leaf"])),
        ("right", placing(&["leaf", "left"])),
        ("shared", placing(&["left", "right"])),
        ("itself", placing(&["leaf", "itself"])),
        ("around", placing(&["left", "itself"])),
        ("there", placing(&["back"])),
        ("back", placing(&["there"])),
    ]);
    let symbols = doc.symbol_boxes().quick();
    let transfer = crate::InstanceEffectTransfer::new(&symbols);
    assert_eq!(transfer.shows_a_symbol_in_itself("shared", &|_| false), None);
    // The first symbol's art has three objects. The refusal comes in the art of the next one.
    let left = std::cell::Cell::new(4_u32);
    let few = |_: usize| left.replace(left.get().saturating_sub(1)) > 0;
    assert_eq!(transfer.shows_a_symbol_in_itself("shared", &few), None);
    for (name, found) in [("leaf", false), ("shared", false), ("missing", false), ("itself", true), ("around", true), ("there", true), ("back", true)]
    {
        assert_eq!(transfer.shows_a_symbol_in_itself(name, &|_| true), Some(found), "{name}");
    }
    for (name, found) in [("left", false), ("right", false), ("around", true)] {
        assert_eq!(transfer.shows_a_symbol_in_itself(name, &|_| false), Some(found), "{name}: a kept answer looks into no art");
    }
}

/// The Transform effects of nested groups with strokes of their own, in a group with a 3D effect, all run
/// before the plane, and each group is looked at a few times for each level.
#[test]
fn nested_groups_in_a_solid_are_walked_a_few_times_for_each_level_before_a_plane() {
    for levels in [2, 4, 12] {
        let mut nested = white_square(1);
        for level in 0..levels {
            nested = Node::group(NodeId(100 + level), vec![Arc::new(nested)]);
            nested.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
            nested = with_effect(nested, moved_by_1());
        }
        let mut art = Node::group(NodeId(16), vec![Arc::new(nested)]);
        let most = 6 * art.count() * levels as usize;
        let ((), walked) = counting_walked(|| members_before_plane(None, &mut art, false, true));
        let left = levels as f64;
        let got = art.geometric_bounds().unwrap();
        assert!(near(got, Rect::new(left, 0.0, left + 10.0, 10.0)), "{levels} levels: {got:?}");
        assert!(walked <= most, "{levels} levels: {walked}, at most {most}");
    }
}

/// The effects of a group and of an object in a symbol also run before the plane when an instance in
/// perspective takes part in a Pathfinder operation, and when the instance in perspective is in another
/// symbol or places another instance.
#[test]
fn an_instance_in_perspective_takes_part_with_the_effects_in_its_symbol_run_first() {
    let group = with_effect(Node::group(NodeId(13), vec![Arc::new(square_at_100())]), offset_10());
    let want = on_plane_box(Rect::new(90.0, 90.0, 210.0, 210.0));
    for (what, member) in [("group", group), ("object", with_effect(square_at_100(), offset_10()))] {
        let holding = |n: Node| Node::group(NodeId(21), vec![Arc::new(n)]);
        let doc = doc_with_symbols(vec![
            ("s", holding(member)),
            ("on a plane", holding(on_plane(instance_of(7, "s")))),
            ("flat", holding(instance_of(7, "s"))),
        ]);
        let shown =
            [("direct", on_plane(instance_of(6, "s"))), ("nested", instance_of(6, "on a plane")), ("around", on_plane(instance_of(6, "flat")))];
        for (place, n) in shown {
            let boxes = leaf_boxes(&doc, &n);
            assert!(matches!(boxes[..], [b] if near(b, want)), "{what}, {place}: {boxes:?}, not {want:?}");
        }
    }
}

/// An instance whose linked opacity mask holds an image keeps its own effect after that of the group
/// around it also in the symbol of an instance in perspective, whose other art that effect reaches: the
/// 100 pt square and the one beside it are halved, and the second is then offset by 10 pt, which is
/// 20 pt on its plane before the group halves it.
#[test]
fn an_instance_with_a_mask_in_the_symbol_of_one_in_perspective_takes_part_with_its_effect_last() {
    let masked = masked_by(with_effect(instance_of(7, "s"), offset_10()), image_node(4), true);
    let widths = |outer: Node| -> Vec<f64> {
        let doc = doc_with_symbols(vec![
            ("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())])),
            ("outer", Node::group(NodeId(21), vec![Arc::new(square_at_100()), Arc::new(masked.clone())])),
        ]);
        let group = with_effect(Node::group(NodeId(10), vec![Arc::new(outer)]), scaled(50.0));
        leaf_boxes(&doc, &group).iter().map(|b| b.width()).collect()
    };
    let flat = widths(instance_of(6, "outer"));
    assert_eq!(flat.iter().map(|w| w.round()).collect::<Vec<_>>(), [50.0, 70.0]);
    let got = widths(on_plane(instance_of(6, "outer")));
    let [square, offset] = got[..] else { panic!("two shapes, not {got:?}") };
    for (what, got, want) in [("square", square, (200.0 / 1.2 - 100.0 / 1.1) / 2.0), ("offset", offset, (220.0 / 1.22 - 80.0 / 1.08) / 2.0)] {
        assert!((got - want).abs() < 1e-3, "{what}: {got}, not {want}");
    }
}

/// An instance in perspective whose own linked opacity mask holds an image keeps its effect after that
/// of the group or repeat around it: the square beside it is halved, and the 100 pt square on the plane
/// is halved with that plane and then offset by 10 pt, which is 20 pt before it is halved. The keys of a
/// blend do the same. The step between them has no mask, so it is offset by 10 pt first.
#[test]
fn an_instance_in_perspective_with_a_mask_of_its_own_takes_part_with_its_effect_last() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec};
    let doc = doc_with_symbols(vec![("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())]))]);
    // The projection depends on x alone, so an instance further down is as wide.
    let masked = |id: u64, y: f64| {
        let instance = Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "s".into(), xf: craft_geom::Affine::translate((0.0, y)) });
        Arc::new(on_plane(masked_by(with_effect(instance, offset_10()), image_node(4), true)))
    };
    let members = Node::group(NodeId(10), vec![Arc::new(square_at_100()), masked(7, 0.0)]);
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
    let blend = Node::new(NodeId(11), NodeKind::Blend { children: vec![masked(7, 0.0), masked(8, 400.0)], spec });
    let last = (220.0 / 1.22 - 80.0 / 1.08) / 2.0;
    let first = (210.0 / 1.21 - 90.0 / 1.09) / 2.0;
    for (around, n, want) in
        [("group", members.clone(), vec![50.0, last]), ("repeat", one_cell(members), vec![50.0, last]), ("blend", blend, vec![last, first, last])]
    {
        let widths: Vec<f64> = leaf_boxes(&doc, &with_effect(n, scaled(50.0))).iter().map(|b| b.width()).collect();
        assert_eq!(widths.len(), want.len(), "{around}: {widths:?}");
        for (i, (got, want)) in widths.iter().zip(want).enumerate() {
            assert!((got - want).abs() < 1e-3, "{around}, shape {i}: {got}, not {want}");
        }
    }
}

/// A Transform effect on a group moves an instance in perspective, and each copy of it, with its plane:
/// the projected square keeps its shape 50 pt further right.
#[test]
fn the_transform_effect_of_a_group_moves_an_instance_in_perspective_with_its_plane() {
    let doc = doc_with_symbols(vec![("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())]))]);
    for (copies, moves) in [(0, vec![50.0]), (1, vec![0.0, 50.0])] {
        let moved = effect("distort.transform", serde_json::json!({"moveH": 50, "copies": copies}));
        let art = drawn_group(&doc, vec![on_plane(instance_of(7, "s"))], moved);
        let mut left = vec![];
        art.walk(&mut |c| {
            if matches!(c.kind, NodeKind::SymbolInstance { .. }) {
                left.push(c.clone());
            }
        });
        let mut boxes: Vec<Rect> = left.iter().flat_map(|n| leaf_boxes(&doc, n)).collect();
        boxes.sort_by(|a, b| a.x0.total_cmp(&b.x0));
        assert_eq!(boxes.len(), moves.len(), "{copies} copies");
        for (b, dx) in boxes.iter().zip(moves) {
            let sides = [100.0, 200.0].map(|x| x / (1.0 + x / 1000.0) + dx);
            assert!((b.x0 - sides[0]).abs() < 1e-3 && (b.x1 - sides[1]).abs() < 1e-3, "{copies} copies: {b:?}, not {sides:?}");
        }
    }
}

/// A Transform effect with Scale Strokes & Effects on the fill of an instance in perspective moves the
/// art on its plane, in a group and in a repeat with an effect: the 100 pt square is moved by 50 pt to
/// 150 and 250, projected, and then moved by the effect around it. A flat instance and a path are only
/// moved twice. The stroke of the square, which paints nothing, leaves no shape at the place that the
/// fill was moved from.
#[test]
fn the_transform_effect_of_the_fill_of_an_instance_in_perspective_runs_before_its_projection() {
    let doc = doc_with_symbols(vec![("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())]))]);
    let moved = || vec![effect("distort.transform", serde_json::json!({"moveH": 50, "strokes": true}))];
    let mut flat = instance_of(7, "s");
    let mut fill = FillLayer::new(Paint::None);
    fill.effects = moved();
    flat.appearance.items.push(AppearanceItem::Fill(fill));
    let mut path = square_at_100();
    path.appearance.items[0].effects_mut().extend(moved());
    assert!(path.appearance.items.len() > 1, "the square has a stroke without paint");
    for (what, member, projected) in [("in perspective", on_plane(flat.clone()), true), ("flat", flat, false), ("a path", path, false)] {
        let sides = [150.0, 250.0].map(|x: f64| if projected { x / (1.0 + x / 1000.0) } else { x } + 50.0);
        for (around, n) in [("group", Node::group(NodeId(10), vec![Arc::new(member.clone())])), ("repeat", one_cell(member))] {
            let boxes = leaf_boxes(&doc, &with_effect(n, effect("distort.transform", serde_json::json!({"moveH": 50}))));
            let [b] = boxes[..] else { panic!("{what}, {around}: one shape, not {boxes:?}") };
            assert!((b.x0 - sides[0]).abs() < 1e-3 && (b.x1 - sides[1]).abs() < 1e-3, "{what}, {around}: {b:?}, not {sides:?}");
        }
    }
}

/// An instance with an effect in the art of its own symbol adds nothing in a group with an effect and in
/// a repeat with and without one, also in perspective: the 100 pt square takes part once.
#[test]
fn a_symbol_in_itself_takes_part_once_in_a_group_with_an_effect_and_in_a_repeat() {
    let moved = |n: Node| with_effect(n, effect("distort.transform", serde_json::json!({"moveH": 50})));
    let inner = with_effect(instance_of(7, "s"), offset_10());
    for (what, inner) in [("flat", inner.clone()), ("in perspective", on_plane(inner))] {
        let doc = doc_with_symbols(vec![("s", Node::group(NodeId(20), vec![Arc::new(square_at_100()), Arc::new(inner)]))]);
        let member = || instance_of(6, "s");
        let group = moved(Node::group(NodeId(10), vec![Arc::new(member())]));
        for (around, n) in [("group", group), ("repeat", one_cell(member())), ("repeat with an effect", moved(one_cell(member())))] {
            let widths: Vec<f64> = leaf_boxes(&doc, &n).iter().map(|b| b.width().round()).collect();
            assert_eq!(widths, [100.0], "{what}, {around}");
        }
    }
}

/// In a group with an effect, the offset of an instance's fill reaches the art of a repeat that has an
/// effect of its own as it does that of one without: the 100 pt square is 120 pt wide in both.
#[test]
fn the_fill_effects_of_instances_reach_a_repeat_with_effects_in_a_group_with_effects() {
    let mut instance = instance_of(7, "s");
    let mut fill = FillLayer::new(Paint::None);
    fill.effects = vec![offset_10()];
    instance.appearance.items.push(AppearanceItem::Fill(fill));
    let doc = doc_with_symbols(vec![("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())]))]);
    let hook = |c: &Node| crate::outline_object(Some(&doc), c);
    let moved = || effect("distort.transform", serde_json::json!({"moveH": 50}));
    for (what, repeat) in [("without", one_cell(instance.clone())), ("with", with_effect(one_cell(instance), moved()))] {
        let g = with_effect(Node::group(NodeId(10), vec![Arc::new(repeat)]), moved());
        let art = shape_art_in(Some(&doc), &g, Some(&hook), &SymbolNodes::default()).unwrap();
        let w = drawn_bounds(&art).unwrap().width();
        assert!((w - 120.0).abs() < 1e-6, "{what}: {w}");
    }
}

/// The art of the nested instances in objects reshaped one after another counts toward one limit while a
/// [`SharedSymbolArt`] is held, also through one inside it, and apart without one. Once that art has
/// passed the limit, a nested instance stays an instance.
#[test]
fn reshaped_objects_share_one_limit_of_symbol_art() {
    let doc = doc_with_symbols(vec![("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())]))]);
    let group = with_effect(Node::group(NodeId(10), vec![Arc::new(with_effect(instance_of(7, "s"), offset_10()))]), scaled(50.0));
    let instances_left = || {
        let art = crate::reshape(Some(&doc), &group, None).or_else(|| evaluate_container(Some(&doc), &group)).unwrap();
        let mut left = 0;
        art.walk(&mut |c| left += usize::from(matches!(c.kind, NodeKind::SymbolInstance { .. })));
        left
    };
    let made = |shared: bool| {
        let _shared = shared.then(SharedSymbolArt::enter);
        [(); 2].map(|()| {
            let _inner = shared.then(SharedSymbolArt::enter);
            assert_eq!(instances_left(), 0);
            PlacedTotal::placed().0
        })
    };
    let [first, second] = made(false);
    assert!(first > 0 && first == second, "{first} and {second} objects apart");
    assert_eq!(made(true), [first, 2 * first], "one count for both");
    let _shared = SharedSymbolArt::enter();
    PlacedTotal::restore((crate::SYMBOL_ART_MAX_NODES, 0));
    assert_eq!([(); 2].map(|()| instances_left()), [1, 1], "no room left");
}

/// Symbols nested 30 deep with two instances of the next in each place 2^30 squares: the instances stay
/// as they are, and no part of that art is made. With one instance in each, the art is made as deep as
/// the depth limit lets it.
#[test]
fn nested_instances_that_place_more_than_the_limit_are_not_made_in_part() {
    let left = |each: u64| {
        let names: Vec<String> = (0..=30).map(|i| format!("s{i}")).collect();
        let mut symbols = vec![(names[30].as_str(), Node::group(NodeId(1000), vec![Arc::new(square_at_100())]))];
        for i in 0..30 {
            let next = (0..each).map(|k| Arc::new(with_effect(instance_of(100 + 10 * i + k, &names[i as usize + 1]), offset_10()))).collect();
            symbols.push((names[i as usize].as_str(), Node::group(NodeId(2000 + i), next)));
        }
        let doc = doc_with_symbols(symbols);
        let _shared = SharedSymbolArt::enter();
        let art = crate::reshape::own_effects_art(Some(&doc), &with_effect(instance_of(7, "s0"), offset_10())).unwrap();
        let (mut left, mut objects) = (vec![], 0);
        art.walk(&mut |c| {
            objects += 1;
            if let NodeKind::SymbolInstance { symbol, .. } = &c.kind {
                left.push(symbol.clone());
            }
        });
        (left, objects)
    };
    let (whole, objects) = left(2);
    assert_eq!(whole, ["s1", "s1"]);
    assert!(objects < 10, "{objects} objects");
    let (chain, _) = left(1);
    assert!(chain.len() == 1 && chain[0] != "s1", "{chain:?}");
}

/// An instance with an opacity below 100% and a blend mode in a Pathfinder group inside a symbol gives
/// the result both, as a path there does, when the outer instance has an effect too.
#[test]
fn an_instance_in_a_symbols_pathfinder_group_keeps_its_opacity() {
    let transparency = |mut member: Node| -> Vec<(f32, BlendMode)> {
        (member.opacity, member.blend) = (0.5, BlendMode::Multiply);
        let united = with_effect(Node::group(NodeId(30), vec![Arc::new(member)]), effect("pathfinder.add", serde_json::json!({})));
        let doc = doc_with_symbols(vec![
            ("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())])),
            ("outer", Node::group(NodeId(21), vec![Arc::new(united)])),
        ]);
        let hook = |c: &Node| crate::outline_object(Some(&doc), c);
        let outer = with_effect(instance_of(6, "outer"), scaled(50.0));
        member_leaves(Some(&doc), &outer, Some(&hook)).iter().map(|l| (l.opacity, l.blend)).collect()
    };
    let want = [(0.5, BlendMode::Multiply)];
    assert_eq!(transparency(with_effect(square_at_100(), offset_10())), want);
    assert_eq!(transparency(with_effect(instance_of(7, "s"), offset_10())), want);
    assert_eq!(transparency(instance_of(7, "s")), want, "without an effect");
}

/// The effect of an instance's fill reaches the art that a repeat makes of it, and not the art that an
/// envelope bends, in a repeat or in a symbol: the canvas bends it without that effect.
#[test]
fn the_fill_effects_of_instances_reach_the_art_of_live_objects_except_envelopes() {
    let mut instance = instance_of(7, "s");
    let mut fill = FillLayer::new(Paint::None);
    fill.effects = vec![offset_10()];
    instance.appearance.items.push(AppearanceItem::Fill(fill));
    let repeat = |member: Node| Node::new(NodeId(12), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(member)], 200.0, 200.0)));
    let doc = doc_with_symbols(vec![
        ("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())])),
        ("bent", Node::group(NodeId(21), vec![Arc::new(arc_envelope(41, instance.clone()))])),
    ]);
    let hook = |c: &Node| crate::outline_object(Some(&doc), c);
    for (what, member, effects) in [
        ("repeat", repeat(instance.clone()), 1),
        ("envelope", arc_envelope(41, instance.clone()), 0),
        ("envelope in a repeat", repeat(arc_envelope(41, instance)), 0),
        ("envelope in a symbol", instance_of(6, "bent"), 0),
    ] {
        let leaves = member_leaves(Some(&doc), &member, Some(&hook));
        // The square around the instance is one of the two.
        assert!(leaves.len() >= 2, "{what}: {} shapes", leaves.len());
        for l in leaves {
            assert_eq!(l.appearance.items.iter().map(|i| i.effects().len()).sum::<usize>(), effects, "{what}");
        }
    }
}

/// A masked instance with an effect in its own symbol ends there, as one without a mask does, when an
/// instance of that symbol is in the art of another.
#[test]
fn a_masked_instance_in_its_own_symbol_adds_nothing_inside_another_symbol() {
    let inner = masked_by(with_effect(instance_of(7, "s"), offset_10()), image_node(4), true);
    let doc = doc_with_symbols(vec![
        ("s", Node::group(NodeId(20), vec![Arc::new(square_at_100()), Arc::new(inner)])),
        ("outer", Node::group(NodeId(21), vec![Arc::new(instance_of(8, "s"))])),
    ]);
    for symbol in ["s", "outer"] {
        let widths: Vec<f64> = leaf_boxes(&doc, &instance_of(6, symbol)).iter().map(|b| b.width().round()).collect();
        assert_eq!(widths, [100.0], "{symbol}");
    }
}

/// A symbol that holds itself through another symbol ends there too: symbol "b" shows a 100 pt square
/// and "x" with Offset Path, and "x" shows a 10 pt square and "b" again. With and without a mask on
/// "x" each square takes part once, also when another symbol holds "b".
#[test]
fn a_symbol_in_itself_through_another_symbol_takes_part_once() {
    let plain = with_effect(instance_of(7, "x"), offset_10());
    let masked = masked_by(plain.clone(), image_node(4), true);
    for (what, inner) in [("plain", plain), ("masked", masked)] {
        let doc = doc_with_symbols(vec![
            ("x", Node::group(NodeId(20), vec![Arc::new(white_square(61)), Arc::new(instance_of(9, "b"))])),
            ("b", Node::group(NodeId(21), vec![Arc::new(square_at_100()), Arc::new(inner)])),
            ("outer", Node::group(NodeId(22), vec![Arc::new(instance_of(8, "b"))])),
        ]);
        for symbol in ["b", "outer"] {
            let widths: Vec<f64> = leaf_boxes(&doc, &instance_of(6, symbol)).iter().map(|b| b.width().round()).collect();
            assert_eq!(widths, [100.0, 30.0], "{what}: {symbol}");
        }
    }
}

/// The same goes for "b" in a repeat with an effect, and in one inside another: the masked "x" that the
/// effects of the repeats leave for later still ends at "b", so "b" adds nothing in it.
#[test]
fn an_instance_that_a_repeat_leaves_for_its_mask_ends_at_the_symbols_around_it() {
    let moved = |n: Node| with_effect(n, effect("distort.transform", serde_json::json!({"moveH": 50})));
    let masked = masked_by(with_effect(instance_of(7, "x"), offset_10()), image_node(4), true);
    let once = moved(one_cell(instance_of(8, "b")));
    let twice = moved(one_cell(once.clone()));
    for (what, repeat) in [("one repeat", once), ("a repeat in a repeat", twice)] {
        let doc = doc_with_symbols(vec![
            ("x", Node::group(NodeId(20), vec![Arc::new(white_square(61)), Arc::new(instance_of(9, "b"))])),
            ("b", Node::group(NodeId(21), vec![Arc::new(square_at_100()), Arc::new(masked.clone())])),
            ("outer", Node::group(NodeId(22), vec![Arc::new(repeat)])),
        ]);
        let widths: Vec<f64> = leaf_boxes(&doc, &instance_of(6, "outer")).iter().map(|b| b.width().round()).collect();
        assert_eq!(widths, [100.0, 30.0], "{what}");
    }
}

/// The same goes for the area of a compound shape in "b": the 100 pt square with "x", whose square is
/// inside it, takes the 10 pt offset of the outer instance and nothing of "b" in "x".
#[test]
fn a_symbol_in_itself_through_a_compound_shape_takes_part_once() {
    let plain = with_effect(instance_of(7, "x"), offset_10());
    let masked = masked_by(plain.clone(), image_node(4), true);
    let small = Node::path(NodeId(61), shapes::rectangle(Rect::new(145.0, 145.0, 155.0, 155.0)), black());
    for (what, inner) in [("plain", plain), ("masked", masked)] {
        let mut shape = Node::group(NodeId(23), vec![Arc::new(square_at_100()), Arc::new(inner)]);
        shape.extras_mut().compound_shape = true;
        shape.appearance = black().into();
        let doc = doc_with_symbols(vec![
            ("x", Node::group(NodeId(20), vec![Arc::new(small.clone()), Arc::new(instance_of(9, "b"))])),
            ("b", Node::group(NodeId(21), vec![Arc::new(shape)])),
            ("outer", Node::group(NodeId(22), vec![Arc::new(instance_of(8, "b"))])),
        ]);
        let outer = with_effect(instance_of(6, "outer"), offset_10());
        let hook = |c: &Node| crate::outline_object(Some(&doc), c);
        let leaves = member_leaves(Some(&doc), &outer, Some(&hook));
        let widths: Vec<f64> = leaves.iter().filter_map(Node::geometric_bounds).map(|b| b.width().round()).collect();
        assert_eq!(widths, [120.0], "{what}");
    }
}

/// An instance without effects in the art of its own symbol adds nothing when the instance around them
/// has an effect: the 100 pt square takes part once, offset by 10 pt.
#[test]
fn a_symbol_in_itself_takes_part_once_under_the_effect_of_an_instance_around_it() {
    let doc = doc_with_symbols(vec![
        ("s", Node::group(NodeId(20), vec![Arc::new(square_at_100()), Arc::new(instance_of(7, "s"))])),
        ("outer", Node::group(NodeId(21), vec![Arc::new(instance_of(8, "s"))])),
    ]);
    let widths: Vec<f64> = leaf_boxes(&doc, &with_effect(instance_of(6, "outer"), offset_10())).iter().map(|b| b.width().round()).collect();
    assert_eq!(widths, [120.0]);
}

/// The copies that an instance's Transform effect makes in an envelope count toward the symbol art
/// before they are made, multiplied with those of the instances nested in its symbol.
#[test]
fn the_copies_of_instances_in_an_envelope_count_toward_the_symbol_art() {
    let copied =
        |id: u64, symbol: &str| with_effect(instance_of(id, symbol), effect("distort.transform", serde_json::json!({"moveH": 0.01, "copies": 300})));
    let pair = Node::group(NodeId(20), vec![Arc::new(square_at_100()), Arc::new(white_square(61))]);
    let doc = doc_with_symbols(vec![
        ("pair", pair),
        ("plain", Node::group(NodeId(21), vec![Arc::new(arc_envelope(41, instance_of(7, "pair")))])),
        ("bent", Node::group(NodeId(22), vec![Arc::new(arc_envelope(42, copied(8, "pair")))])),
        ("copies", Node::group(NodeId(23), vec![Arc::new(copied(9, "pair"))])),
        ("bent copies", Node::group(NodeId(24), vec![Arc::new(arc_envelope(43, copied(10, "copies")))])),
    ]);
    // The 301 copies of the pair hold more than 600 squares.
    assert!(!drawn_with_room(&doc, "plain", 600).2);
    assert!(drawn_with_room(&doc, "bent", 600).2);
    assert!(!drawn_with_room(&doc, "bent", crate::SYMBOL_ART_MAX_NODES).2);
    assert!(drawn_with_room(&doc, "bent copies", crate::SYMBOL_ART_MAX_NODES).2, "copies of copies");
}

/// The own effects of a blend's steps run before those of the blend, for steps that are symbol
/// instances as for steps that are paths, in the same places: a 100 pt square offset by 10 pt and then
/// halved by the blend's Transform is 60 pt wide, and one that both offset by 10 pt is 140 pt wide.
#[test]
fn the_effects_of_a_blends_instance_steps_run_before_its_own_as_those_of_its_path_steps() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec};
    let doc = doc_with_symbols(vec![("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())]))]);
    let path = |id: u64, x: f64| {
        let rect = Rect::new(x + 100.0, 100.0, x + 200.0, 200.0);
        with_effect(Node::path(NodeId(id), shapes::rectangle(rect), black()), offset_10())
    };
    let instance = |id: u64, x: f64| {
        let xf = craft_geom::Affine::translate((x, 0.0));
        with_effect(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "s".into(), xf }), offset_10())
    };
    let blend = |keys: [Node; 2], e: Effect| {
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
        let blend = Node::new(NodeId(11), NodeKind::Blend { children: keys.map(Arc::new).into(), spec });
        leaf_boxes(&doc, &with_effect(blend, e))
    };
    for (e, width) in [(scaled(50.0), 60.0), (offset_10(), 140.0)] {
        let paths = blend([path(6, 0.0), path(7, 400.0)], e.clone());
        let instances = blend([instance(6, 0.0), instance(7, 400.0)], e);
        assert_eq!((paths.len(), instances.len()), (3, 3), "{width}");
        for (a, b) in paths.into_iter().zip(instances) {
            assert!(near(a, b) && (b.width() - width).abs() < 1e-6, "{b:?}, not {a:?}");
        }
    }
}

/// The effects of a symbol instance in a blend and a repeat run in the order they have outside one: a
/// 100 pt square halved by the Transform effect of the instance takes part 50 pt wide with the Offset
/// Path of the instance's fill still on it, and a Pathfinder effect takes it 70 pt wide.
#[test]
fn a_live_objects_instance_runs_its_own_effects_before_those_of_its_fill() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, RepeatSpec};
    let doc = doc_with_symbols(vec![("s", Node::group(NodeId(20), vec![Arc::new(square_at_100())]))]);
    let hook = |c: &Node| crate::outline_object(Some(&doc), c);
    let instance = |id: u64, x: f64| {
        let xf = craft_geom::Affine::translate((x, 0.0));
        let mut n = with_effect(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "s".into(), xf }), scaled(50.0));
        let mut fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)));
        fill.effects_mut().push(offset_10());
        n.appearance.items = vec![fill];
        n
    };
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
    let keys = vec![Arc::new(instance(7, 0.0)), Arc::new(instance(8, 400.0))];
    let repeat = NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(instance(6, 0.0))], 200.0, 200.0));
    for (what, n) in [
        ("outside", instance(6, 0.0)),
        ("blend", Node::new(NodeId(11), NodeKind::Blend { children: keys, spec })),
        ("repeat", Node::new(NodeId(12), repeat)),
    ] {
        let taken = member_leaves(Some(&doc), &n, Some(&hook));
        assert!(!taken.is_empty(), "{what}");
        for l in &taken {
            let live: Vec<&str> = l.appearance.items.iter().flat_map(|i| i.effects()).map(|e| e.id.as_str()).collect();
            assert_eq!(live, ["path.offsetPath"], "{what}");
            let width = l.geometric_bounds().unwrap().width();
            assert!((width - 50.0).abs() < 1e-6, "{what}: {width}");
        }
        let group = with_effect(Node::group(NodeId(91), vec![Arc::new(n)]), effect("pathfinder.trim", serde_json::json!({})));
        let made = pathfinder_children(Some(&doc), &group, Some(&hook)).unwrap();
        assert_eq!(made.len(), taken.len(), "{what}");
        for m in &made {
            let width = drawn_bounds(m).unwrap().width();
            assert!((width - 70.0).abs() < 1e-3, "{what}: {width}");
        }
    }
}

/// A Pathfinder effect on a symbol instance does nothing, also beside an offset when the instance is in
/// a group with an effect in a symbol or a repeat: the two overlapping squares of its symbol take part
/// as two shapes, in the same places as without it.
#[test]
fn the_pathfinder_effect_of_an_instance_does_not_combine_its_art() {
    use vectorcraft_doc::RepeatSpec;
    let square = |id: u64, x: f64| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 100.0, x + 100.0, 200.0)), black()));
    let boxes = |unite: bool, member: &dyn Fn(Node) -> Node| {
        let mut instance = with_effect(instance_of(7, "s"), offset_10());
        if unite {
            instance = with_effect(instance, effect("pathfinder.add", serde_json::json!({})));
        }
        let halved = with_effect(Node::group(NodeId(23), vec![Arc::new(instance)]), scaled(50.0));
        let doc = doc_with_symbols(vec![
            ("s", Node::group(NodeId(20), vec![square(24, 100.0), square(25, 150.0)])),
            ("outer", Node::group(NodeId(21), vec![Arc::new(halved.clone())])),
        ]);
        leaf_boxes(&doc, &member(halved))
    };
    let repeat = |g: Node| Node::new(NodeId(12), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(g)], 200.0, 200.0)));
    let members: [(&str, &dyn Fn(Node) -> Node); 2] = [("symbol", &|_| instance_of(6, "outer")), ("repeat", &repeat)];
    for (what, member) in members {
        let (want, got) = (boxes(false, member), boxes(true, member));
        assert!(want.len() >= 2 && want.len() % 2 == 0, "{what}: {} shapes", want.len());
        assert_eq!(got.len(), want.len(), "{what}");
        for (a, b) in got.into_iter().zip(want) {
            assert!(near(a, b) && (b.width() - 60.0).abs() < 1e-6, "{what}: {a:?}, not {b:?}");
        }
    }
}

/// A symbol instance in a compound shape inside a symbol keeps its shape mode there, with an effect of
/// its own or without: the front square, over the right half of a 10 pt square, cuts that half away.
#[test]
fn an_instance_in_a_symbols_compound_shape_keeps_its_shape_mode() {
    for (offset, want) in [(0.0, 50.0), (1.0, 40.0)] {
        let mut front = instance_of(7, "front");
        if offset > 0.0 {
            front = with_effect(front, effect("path.offsetPath", serde_json::json!({"offset": offset})));
        }
        front.extras_mut().shape_mode = ShapeMode::Subtract;
        let mut shape = Node::group(NodeId(21), vec![sq(1, 0.0, Color::BLACK), Arc::new(front)]);
        shape.extras_mut().compound_shape = true;
        shape.appearance = black().into();
        let doc = doc_with_symbols(vec![
            ("front", Node::group(NodeId(20), vec![sq(2, 5.0, Color::BLACK)])),
            ("shape", Node::group(NodeId(22), vec![Arc::new(shape)])),
        ]);
        let hook = |c: &Node| crate::outline_object(Some(&doc), c);
        let leaves = member_leaves(Some(&doc), &instance_of(6, "shape"), Some(&hook));
        assert_eq!(leaves.len(), 1);
        assert!((area(&leaves[0]) - want).abs() < 0.01, "offset {offset}: {}", area(&leaves[0]));
    }
}

/// One object of each live kind, made of 100 pt squares whose left side is at `x`.
fn live_kinds(x: f64) -> Vec<(&'static str, Node)> {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, EnvelopeKind, live};
    let square = |id: u64, x: f64| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 100.0, x + 100.0, 200.0)), black()));
    let blend = NodeKind::Blend {
        children: vec![square(101, x), square(102, x + 100.0)],
        spec: Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() }),
    };
    let warp = EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: live::WARP_NET };
    let envelope = NodeKind::Envelope {
        content: vec![square(103, x)],
        kind: Box::new(warp),
        fidelity: 100.0,
        editing: false,
        options: Default::default(),
        frame: Box::new(craft_geom::Affine::IDENTITY),
    };
    let color = |_: usize, _: usize, _: Point| (Color::BLACK, 1.0);
    let mesh = live::GradientMesh::from_grid(&[0.0, 1.0], &[0.0, 1.0], &|u, v| Point::new(x + 100.0 * u, 100.0 + 100.0 * v), &color);
    let placed = vectorcraft_doc::PlacedDocument {
        link: vectorcraft_doc::LinkInfo::new("/art/live-kinds.vectorcraft"),
        key: format!("live-kinds-at-{x}"),
        bounding: false,
        page_box: Default::default(),
        width: 100.0,
        height: 100.0,
        xf: craft_geom::Affine::translate((x, 100.0)),
        placement: Default::default(),
    };
    let art = Node::path(NodeId(104), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), black());
    let file = (Document::new(0.0, 0.0), Node::group(NodeId(0), vec![Arc::new(art)]), Rect::new(0.0, 0.0, 100.0, 100.0));
    vectorcraft_doc::placed_document::prime(&placed, Default::default(), file);
    // The area where the back square is raised reaches past both squares.
    let mut raised = square(106, x);
    let area = shapes::rectangle(Rect::new(x + 50.0, 50.0, x + 150.0, 250.0));
    Arc::make_mut(&mut raised).extras_mut().intertwine = Some(Box::new(area));
    let live = |kind: NodeKind| Node::new(NodeId(110), kind);
    vec![
        ("blend", live(blend)),
        ("envelope", live(envelope)),
        ("mesh", live(NodeKind::Mesh(mesh))),
        ("repeat", one_cell(Arc::unwrap_or_clone(square(105, x)))),
        ("placed document", live(NodeKind::PlacedDocument(Box::new(placed)))),
        ("intertwine", live(NodeKind::Intertwine { children: vec![raised, square(107, x + 100.0)] })),
    ]
}

/// `n` as the art of the symbol "one", which is an object of the art of the symbol "two".
fn doc_with_nested(n: &Node) -> Document {
    doc_with_symbols(vec![
        ("one", Node::group(NodeId(20), vec![Arc::new(n.clone())])),
        ("two", Node::group(NodeId(21), vec![Arc::new(instance_of(8, "one"))])),
    ])
}

/// A live object in a symbol, one and two symbols deep, gives a Pathfinder operation the shapes it
/// gives outside one, with an effect of its own and without. The effect applies once: it halves the
/// width.
#[test]
fn live_objects_in_a_symbol_take_part_as_they_do_outside_one() {
    let width = |boxes: &[Rect]| boxes.iter().copied().reduce(|a, b| a.union(b)).unwrap().width();
    for (what, plain) in live_kinds(100.0) {
        let halved = with_effect(plain.clone(), scaled(50.0));
        let mut widths = vec![];
        for n in [plain, halved] {
            let doc = doc_with_nested(&n);
            let outside = leaf_boxes(&doc, &n);
            assert!(!outside.is_empty(), "{what}: no shapes outside a symbol");
            for symbol in ["one", "two"] {
                let inside = leaf_boxes(&doc, &instance_of(6, symbol));
                assert_eq!(inside.len(), outside.len(), "{what} in {symbol}");
                for (a, b) in inside.into_iter().zip(&outside) {
                    assert!(near(a, *b), "{what} in {symbol}: {a:?}, not {b:?}");
                }
            }
            widths.push(width(&outside));
        }
        assert!((widths[1] - 0.5 * widths[0]).abs() < 1e-3, "{what}: {widths:?}");
    }
}

/// A clip group whose clipping path is `clip`, with a black square 700 pt from the left in it.
fn clip_group_of(clip: Node) -> Node {
    let square = Node::path(NodeId(120), shapes::rectangle(Rect::new(700.0, 100.0, 750.0, 150.0)), black());
    Node::new(NodeId(121), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(square)], clip: true })
}

/// The area and box of the region that `clip` clips to on the canvas.
fn clipped_region(clip: &Node) -> (f64, Rect) {
    let (path, rule) = crate::clip_outline(clip).unwrap();
    let path = craft_geom::PathData::from_bezpath(&path);
    (po::area(&path, rule).abs(), path.bounds().unwrap())
}

/// A live object that is the clipping path of a clip group takes part in a Pathfinder operation as the
/// outline it clips to on the canvas, with its geometry effects: on a layer, in a symbol, one and two
/// symbols deep, in a group with an effect and as the clipping path of a nested clip group. It is one
/// shape, and one for each copy that a Transform effect makes. A clipped Repeater clips to its boundary.
#[test]
fn a_live_clipping_path_takes_part_as_the_outline_it_clips_to() {
    let copied = effect("distort.transform", serde_json::json!({"moveH": 1000, "copies": 2}));
    let small = Node::path(NodeId(111), shapes::rectangle(Rect::new(100.0, 100.0, 110.0, 110.0)), black());
    let repeater = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(small)], Arc::new(square_at_100()));
    let repeater = Node::new(NodeId(112), NodeKind::Repeat(repeater));
    assert!(near(clipped_region(&repeater).1, Rect::new(100.0, 100.0, 200.0, 200.0)), "the boundary");
    for (what, plain) in live_kinds(100.0).into_iter().chain([("clipped Repeater", repeater)]) {
        for (how, e, most) in [("offset", offset_10(), 1), ("scaled", scaled(50.0), 1), ("copied", copied.clone(), 3)] {
            let clip = with_effect(plain.clone(), e);
            let (want_area, want_box) = clipped_region(&clip);
            assert_ne!(want_box, clipped_region(&plain).1, "{what}, {how}: the effect changes the region");
            let group = clip_group_of(clip);
            let mut nested = clip_group_of(group.clone());
            nested.id = NodeId(122);
            let moved = effect("distort.transform", serde_json::json!({"moveV": 5000}));
            let moved = with_effect(Node::group(NodeId(123), vec![Arc::new(group.clone())]), moved);
            let doc = doc_with_nested(&group);
            let hook = |c: &Node| crate::outline_object(Some(&doc), c);
            let down = craft_geom::Vec2::new(0.0, 5000.0);
            for (place, n, clipped, by) in [
                ("on a layer", group, 1, craft_geom::Vec2::ZERO),
                ("in a symbol", instance_of(6, "one"), 1, craft_geom::Vec2::ZERO),
                ("two symbols deep", instance_of(6, "two"), 1, craft_geom::Vec2::ZERO),
                ("in a nested clip group", nested, 2, craft_geom::Vec2::ZERO),
                ("in a group with an effect", moved.clone(), 1, down),
            ] {
                let mut leaves = member_leaves(Some(&doc), &n, Some(&hook));
                let shapes = leaves.len().checked_sub(clipped).unwrap();
                assert!((1..=most).contains(&shapes), "{what}, {how}, {place}: {shapes} shapes");
                leaves.truncate(shapes);
                let whole: f64 = leaves.iter().map(area).sum();
                assert!((whole - want_area).abs() < 0.1, "{what}, {how}, {place}: {whole}, not {want_area}");
                let bounds = leaves.iter().filter_map(Node::geometric_bounds).reduce(|a, b| a.union(b)).unwrap();
                assert!(near(bounds - by, want_box), "{what}, {how}, {place}: {bounds:?}, not {want_box:?}");
            }
            // The canvas clips to it in the group with an effect too.
            let drawn = evaluate_container(Some(&doc), &moved).unwrap();
            let (_, bounds) = clipped_region(&drawn.children().unwrap()[0].children().unwrap()[0]);
            assert!(near(bounds - down, want_box), "{what}, {how}, drawn: {bounds:?}, not {want_box:?}");
        }
    }
}

/// A shadow on a live clipping path leaves the shapes it takes part as alone.
#[test]
fn a_shadow_on_a_live_clipping_path_changes_no_shape() {
    for (what, plain) in live_kinds(100.0) {
        let shadow = effect("stylize.dropShadow", serde_json::json!({"x": 30, "y": 30, "blur": 5}));
        let shadowed = clip_group_of(with_effect(plain.clone(), shadow));
        let plain = clip_group_of(plain);
        let (doc, shadow_doc) = (doc_with_nested(&plain), doc_with_nested(&shadowed));
        for (place, a, b) in [
            ("on a layer", leaf_boxes(&doc, &plain), leaf_boxes(&shadow_doc, &shadowed)),
            ("in a symbol", leaf_boxes(&doc, &instance_of(6, "one")), leaf_boxes(&shadow_doc, &instance_of(6, "one"))),
        ] {
            assert!(a.len() > 1, "{what}, {place}: the clipping path takes part");
            assert_eq!(a, b, "{what}, {place}");
        }
    }
}

/// Effects that leave nothing of a live clipping path leave only what it clips, also when an Outline
/// Stroke among them would leave a ring of the 20 pt stroke in it.
#[test]
fn a_live_clipping_path_that_its_effects_remove_gives_no_shape() {
    let inset = |by: f64| effect("path.offsetPath", serde_json::json!({"offset": -by}));
    let mut stroked = square_at_100();
    stroked.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 20.0).into();
    let ring = with_effect(one_cell(stroked), effect("path.outlineStroke", serde_json::json!({})));
    let ring_first = with_effect(with_effect(ring.clone(), inset(5.0)), effect("path.outlineStroke", serde_json::json!({})));
    let whole = with_effect(one_cell(square_at_100()), inset(60.0));
    for (what, gone) in [("inset", whole), ("ring", with_effect(ring, inset(5.0))), ("ring first", ring_first)] {
        let group = clip_group_of(gone);
        let doc = doc_with_nested(&group);
        for n in [group, instance_of(6, "one")] {
            let boxes = leaf_boxes(&doc, &n);
            assert_eq!(boxes.len(), 1, "{what}: {boxes:?}");
            assert!(near(boxes[0], Rect::new(700.0, 100.0, 750.0, 150.0)), "{what}: {boxes:?}");
        }
    }
}

/// The shape of a live clipping path has the fills and strokes of its topmost object, also when that
/// object is in another live object, and the opacity of both. So has the area of a compound shape in it.
#[test]
fn the_shape_of_a_live_clipping_path_has_the_paint_of_its_topmost_object() {
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let filled = Appearance::basic(red.clone(), Paint::None, 0.0);
    let stroked = Appearance::basic(Paint::None, red.clone(), 2.0);
    for (what, look) in [("filled", filled), ("stroked", stroked)] {
        for compound in [false, true] {
            let mut top = sq(2, 5.0, Color::BLACK);
            let mut inner = Node::group(NodeId(3), vec![]);
            if compound {
                inner.extras_mut().compound_shape = true;
                (inner.appearance, inner.opacity) = (look.clone().into(), 0.5);
            } else {
                let top = Arc::make_mut(&mut top);
                (top.appearance, top.opacity) = (look.clone().into(), 0.5);
            }
            *inner.children_mut().unwrap() = vec![sq(1, 0.0, Color::BLACK), top];
            let mut grid = one_cell(one_cell(inner));
            grid.opacity = 0.5;
            let mut leaves = member_leaves(None, &clip_group_of(with_effect(grid, offset_10())), None);
            // Only the shapes that paint are compared.
            leaves.retain(|l| l.appearance.items.iter().any(paints));
            let [shape, _] = &leaves[..] else { panic!("{what}, {compound}: two shapes, not {}", leaves.len()) };
            let paints: Vec<_> = shape.appearance.items.iter().filter(|i| paints(i)).map(|i| (i.is_fill(), i.paint().clone())).collect();
            assert_eq!(paints, [(what == "filled", red.clone())], "{what}, compound shape {compound}");
            assert!((shape.opacity - 0.25).abs() < 1e-6, "{what}, compound shape {compound}: {}", shape.opacity);
        }
    }
}

/// A path or compound path without points on top in a live clipping path shows nothing, so the shape has
/// the fill and the opacity of the square below it.
#[test]
fn a_path_without_points_gives_a_live_clipping_path_no_paint() {
    let red = Color::rgb(1.0, 0.0, 0.0);
    let bare = Node::path(NodeId(2), PathData::default(), Appearance::basic(Paint::solid(red), Paint::None, 0.0));
    let mut compound = Node::new(NodeId(3), NodeKind::Compound { children: vec![Arc::new(bare.clone())], rule: FillRule::NonZero });
    compound.appearance = bare.appearance.clone();
    for (what, top) in [("path", bare), ("compound path", compound)] {
        let mut square = square_at_100();
        square.opacity = 0.5;
        let clip = one_cell(Node::group(NodeId(4), vec![Arc::new(square), Arc::new(top)]));
        let leaves = member_leaves(None, &clip_group_of(with_effect(clip, offset_10())), None);
        let [shape, _] = &leaves[..] else { panic!("{what}: two shapes, not {}", leaves.len()) };
        let fill = shape.appearance.items.iter().find(|i| i.is_fill() && paints(i)).map(AppearanceItem::paint);
        assert_eq!((fill, shape.opacity), (Some(&Paint::solid(Color::BLACK)), 0.5), "{what}");
    }
}

/// A path at 0% opacity on top in a live clipping path, one in a group at 0% and one whose fill is at 0%
/// show nothing, so the shape has the fill and the opacity of the square below it.
#[test]
fn a_fully_transparent_object_gives_a_live_clipping_path_no_paint() {
    let mut clear = Arc::unwrap_or_clone(sq(2, 100.0, Color::rgb(1.0, 0.0, 0.0)));
    let mut group = Node::group(NodeId(3), vec![Arc::new(clear.clone())]);
    (clear.opacity, group.opacity) = (0.0, 0.0);
    let mut unfilled = Node { opacity: 1.0, ..clear.clone() };
    let fill = FillLayer { opacity: 0.0, ..FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0))) };
    unfilled.appearance.items = vec![AppearanceItem::Fill(fill)];
    for (what, top) in [("path", clear), ("group", group), ("fill", unfilled)] {
        let mut square = square_at_100();
        square.opacity = 0.5;
        let woven = Node::new(NodeId(4), NodeKind::Intertwine { children: vec![Arc::new(square), Arc::new(top)] });
        let leaves = member_leaves(None, &clip_group_of(with_effect(woven, offset_10())), None);
        let [shape, _] = &leaves[..] else { panic!("{what}: two shapes, not {}", leaves.len()) };
        let fill = shape.appearance.items.iter().find(|i| i.is_fill() && paints(i)).map(AppearanceItem::paint);
        assert_eq!((fill, shape.opacity), (Some(&Paint::solid(Color::BLACK)), 0.5), "{what}");
    }
}

/// The shape of a repeat of type that clips has the opacity and blend mode of the type, and the opacity
/// of a repeat around it.
#[test]
fn the_shape_of_clipping_type_in_a_repeat_is_as_transparent_as_the_type() {
    use vectorcraft_text::test_fonts::{HEIGHT_FAMILY, height_font};
    vectorcraft_text::FontDb::global().add_font(height_font(true).unwrap());
    let style = CharStyle { font_family: HEIGHT_FAMILY.into(), size: 60.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let text = TextObject::point(Point::new(120.0, 180.0), "II", style);
    let mut text = Node::new(NodeId(31), NodeKind::Text(Box::new(text)));
    (text.opacity, text.blend) = (0.5, BlendMode::Multiply);
    let repeat = one_cell(text);
    let around = Node { opacity: 0.5, ..one_cell(repeat.clone()) };
    for (what, clip, opacity) in [("repeat", repeat, 0.5), ("repeat in a repeat", around, 0.25)] {
        let leaves = member_leaves(None, &clip_group_of(with_effect(clip, offset_10())), None);
        let [shape, _] = &leaves[..] else { panic!("{what}: two shapes, not {}", leaves.len()) };
        assert!((shape.opacity - opacity).abs() < 1e-6, "{what}: {}, not {opacity}", shape.opacity);
        assert_eq!(shape.blend, BlendMode::Multiply, "{what}");
    }
}

/// The strokes in a live clipping path change nothing in the outline that Outline Stroke makes of its
/// region, as on the canvas. A shadow before a Transform effect moves the point it scales about as it
/// does there, and Scale Strokes & Effects scales the 20 pt stroke of the shape.
#[test]
fn the_shape_of_a_live_clipping_path_has_the_effects_that_the_canvas_applies() {
    let mut square = square_at_100();
    square.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 20.0).into();
    let outline = || effect("path.outlineStroke", serde_json::json!({}));
    let shadow = effect("stylize.dropShadow", serde_json::json!({"x": 30, "y": 30, "blur": 5}));
    let strokes = || effect("distort.transform", serde_json::json!({"scaleH": 50, "scaleV": 50, "strokes": true}));
    for (what, effects, size, weight) in [
        ("outlined", vec![outline()], 101.0, 20.0),
        ("shadow first", vec![shadow, scaled(50.0)], 50.0, 20.0),
        ("strokes scaled", vec![strokes()], 50.0, 10.0),
        ("outlined, strokes scaled", vec![outline(), strokes()], 50.5, 10.0),
        ("strokes scaled, outlined", vec![strokes(), outline()], 51.0, 10.0),
    ] {
        let clip = effects.into_iter().fold(one_cell(square.clone()), with_effect);
        let (want_area, want_box) = clipped_region(&clip);
        assert!((want_box.width() - size).abs() < 1e-3, "{what}: {want_box:?}");
        let group = clip_group_of(clip);
        let doc = doc_with_nested(&group);
        let hook = |c: &Node| crate::outline_object(Some(&doc), c);
        for n in [group, instance_of(6, "one")] {
            let leaves = member_leaves(Some(&doc), &n, Some(&hook));
            let [shape, _] = &leaves[..] else { panic!("{what}: two shapes, not {}", leaves.len()) };
            let bounds = shape.geometric_bounds().unwrap();
            assert!(near(bounds, want_box), "{what}: {bounds:?}, not {want_box:?}");
            assert!((area(shape) - want_area).abs() < 0.1, "{what}: {}, not {want_area}", area(shape));
            assert_eq!(shape.appearance.stroke().map(|s| s.width), Some(weight), "{what}");
        }
    }
}

/// An arc envelope of `square` with 60 pt type in front of it that has the fill `fill` and no stroke.
fn envelope_of_type_over(square: Node, fill: Paint) -> Node {
    use vectorcraft_doc::{EnvelopeKind, live};
    let mut text = TextObject::point(Point::new(120.0, 180.0), "HH", CharStyle::default());
    for r in &mut text.runs {
        (r.style.size, r.style.fill, r.style.stroke) = (60.0, fill.clone(), Paint::None);
    }
    let envelope = NodeKind::Envelope {
        content: vec![Arc::new(square), Arc::new(Node::new(NodeId(31), NodeKind::Text(Box::new(text))))],
        kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: live::WARP_NET }),
        fidelity: 50.0,
        editing: false,
        options: Default::default(),
        frame: Box::new(craft_geom::Affine::IDENTITY),
    };
    Node::new(NodeId(42), envelope)
}

/// The shape of an envelope that clips has the fill of the type on top in it, whose outlines the
/// envelope bends without paint there. So has that of a repeat of the envelope, and that of an envelope
/// with a path at 0% opacity over the type.
#[test]
fn the_shape_of_a_clipping_envelope_has_the_fill_of_type_on_top() {
    if skip_without_craft_fonts() {
        return;
    }
    let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    let envelope = envelope_of_type_over(square_at_100(), blue.clone());
    let mut covered = envelope.clone();
    let clear = Node { opacity: 0.0, ..Arc::unwrap_or_clone(sq(32, 120.0, Color::BLACK)) };
    covered.children_mut().unwrap().push(Arc::new(clear));
    for (what, clip) in [("envelope", envelope.clone()), ("repeat", one_cell(envelope)), ("covered", covered)] {
        let leaves = member_leaves(None, &clip_group_of(with_effect(clip, offset_10())), None);
        let [shape, _] = &leaves[..] else { panic!("{what}: two shapes, not {}", leaves.len()) };
        let fill = shape.appearance.items.iter().find(|i| i.is_fill() && paints(i)).map(AppearanceItem::paint);
        assert_eq!(fill, Some(&blue), "{what}");
    }
}

/// Type at 50% opacity with Multiply, in an envelope at 50%, gives the shape its opacity and blend mode
/// with its fill, also when a path without paint lies over it.
#[test]
fn the_shape_of_a_clipping_envelope_is_as_transparent_as_type_on_top() {
    if skip_without_craft_fonts() {
        return;
    }
    let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    let mut bare = envelope_of_type_over(square_at_100(), blue.clone());
    bare.opacity = 0.5;
    let text = Arc::make_mut(&mut bare.children_mut().unwrap()[1]);
    (text.opacity, text.blend) = (0.5, BlendMode::Multiply);
    let mut covered = bare.clone();
    let unpainted = Node { appearance: Default::default(), ..Arc::unwrap_or_clone(sq(32, 120.0, Color::BLACK)) };
    covered.children_mut().unwrap().push(Arc::new(unpainted));
    for (what, clip) in [("type", bare), ("covered", covered)] {
        let leaves = member_leaves(None, &clip_group_of(with_effect(clip, offset_10())), None);
        let [shape, _] = &leaves[..] else { panic!("{what}: two shapes, not {}", leaves.len()) };
        let fill = shape.appearance.items.iter().find(|i| i.is_fill() && paints(i)).map(AppearanceItem::paint);
        assert_eq!(fill, Some(&blue), "{what}");
        assert!((shape.opacity - 0.25).abs() < 1e-6, "{what}: {}", shape.opacity);
        assert_eq!(shape.blend, BlendMode::Multiply, "{what}");
    }
}

/// Type without paint on top in a clipping envelope does not stand for the art below it: the shape has
/// the fill, the opacity and the blend mode of the square there.
#[test]
fn unpainted_type_on_top_in_a_clipping_envelope_leaves_the_look_of_the_art_below() {
    if skip_without_craft_fonts() {
        return;
    }
    let mut square = square_at_100();
    (square.opacity, square.blend) = (0.5, BlendMode::Multiply);
    let clip = with_effect(envelope_of_type_over(square, Paint::None), offset_10());
    let leaves = member_leaves(None, &clip_group_of(clip), None);
    let [shape, _] = &leaves[..] else { panic!("two shapes, not {}", leaves.len()) };
    assert!(shape.appearance.items.iter().any(|i| i.is_fill() && paints(i)), "the fill of the square");
    assert_eq!((shape.opacity, shape.blend), (0.5, BlendMode::Multiply));
}

/// A live object whose source has a geometry effect, and a group with a Pathfinder effect or a compound
/// shape that holds a live object with one, take part as the region that the canvas clips to, with the
/// fill of the art, also in a symbol.
#[test]
fn a_clipping_path_with_effects_in_its_source_takes_part_as_its_region() {
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let mut square = square_at_100();
    square.appearance = Appearance::basic(red.clone(), Paint::None, 0.0).into();
    let source = one_cell(with_effect(square, offset_10()));
    let mut shape = Node::group(NodeId(41), vec![Arc::new(source.clone())]);
    let united = with_effect(shape.clone(), effect("pathfinder.add", serde_json::json!({})));
    shape.extras_mut().compound_shape = true;
    shape.appearance = Appearance::basic(red.clone(), Paint::None, 0.0).into();
    for (what, clip) in [("source", source), ("Pathfinder group", united), ("compound shape", shape)] {
        let (want_area, want) = clipped_region(&clip);
        assert!(near(want, Rect::new(90.0, 90.0, 210.0, 210.0)), "{what}: {want:?}");
        let group = clip_group_of(clip);
        let doc = doc_with_nested(&group);
        let hook = |c: &Node| crate::outline_object(Some(&doc), c);
        for n in [group, instance_of(6, "one")] {
            let leaves = member_leaves(Some(&doc), &n, Some(&hook));
            let [shape, _] = &leaves[..] else { panic!("{what}: two shapes, not {}", leaves.len()) };
            assert!(near(shape.geometric_bounds().unwrap(), want), "{what}: {:?}", shape.geometric_bounds());
            assert!((area(shape) - want_area).abs() < 0.1, "{what}: {}, not {want_area}", area(shape));
            let fill = shape.appearance.items.iter().find(|i| i.is_fill() && paints(i)).map(AppearanceItem::paint);
            assert_eq!(fill, Some(&red), "{what}");
        }
    }
}

/// A Repeater of a 10 pt square whose boundary, a 100 pt square at the origin, moves the copies 20 pt
/// to the right with a Transform effect, clipped to that boundary or not.
fn distorted_repeater(clipped: bool) -> Node {
    let square = |id, side| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, side, side)), black());
    let mut spec = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(square(31, 10.0))], Arc::new(square(32, 100.0)));
    let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    (grid.distorted, grid.clipped) = (true, clipped);
    let effects = vec![effect("distort.transform", serde_json::json!({"moveH": 20}))];
    grid.boundary_distortion = Some(Box::new(vectorcraft_doc::repeater::BoundaryDistortion { outline: None, effects }));
    Node::new(NodeId(30), NodeKind::Repeat(spec))
}

/// A Distorted Repeater that is a clipping path takes part with its boundary's effects, which run
/// before its own, as the one area that the canvas clips to, also when it is in a repeat: a clipped one
/// as its boundary, another one as its copies. The shape has the fill of the copies and is as
/// transparent as the Repeater and the repeat.
#[test]
fn a_distorted_repeater_that_clips_takes_part_as_the_canvas_clips() {
    let kinds = [(true, false), (true, true), (false, false), (false, true)];
    for (clipped, nested, by) in kinds.into_iter().flat_map(|(clipped, nested)| [(clipped, nested, 0.0), (clipped, nested, 10.0)]) {
        let what = format!("clipped {clipped}, nested {nested}, offset by {by}");
        let mut repeater = distorted_repeater(clipped);
        repeater.opacity = 0.5;
        let copies = vectorcraft_doc::live::expanded_group(&repeater, None);
        let want = copies.geometric_bounds().unwrap().inflate(by, by) + craft_geom::Vec2::new(20.0, 0.0);
        let opacity = if nested { 0.25 } else { 0.5 };
        let mut clip = if nested { Node { opacity: 0.5, ..one_cell(repeater) } } else { repeater };
        if by > 0.0 {
            clip = with_effect(clip, offset_10());
        }
        let (drawn_area, drawn) = clipped_region(&clip);
        assert!(near(drawn, want), "{what}: {drawn:?}, not {want:?}");
        let group = clip_group_of(clip);
        let doc = doc_with_nested(&group);
        let hook = |c: &Node| crate::outline_object(Some(&doc), c);
        for n in [group, instance_of(6, "one"), instance_of(6, "two")] {
            let leaves = member_leaves(Some(&doc), &n, Some(&hook));
            let [shape, _] = &leaves[..] else { panic!("{what}: two shapes, not {}", leaves.len()) };
            assert!(shape.appearance.items.iter().any(paints), "{what}: it has the fill of the copies");
            assert!((shape.opacity - opacity).abs() < 1e-6, "{what}: opacity {}", shape.opacity);
            let bounds = shape.geometric_bounds().unwrap();
            assert!(near(bounds, want), "{what}: {bounds:?}, not {want:?}");
            assert!((area(shape) - drawn_area).abs() < 0.1, "{what}: {}, not {drawn_area}", area(shape));
        }
    }
}

/// A boundary effect that scales a clipping Distorted Repeater to half its size about a point of its
/// box takes that point from the boundary, on the canvas and in an operation. The copies on the edges
/// reach 5 pt past the boundary and do not count.
#[test]
fn a_distorted_repeater_that_clips_scales_about_its_boundary() {
    // The top left, center and bottom right points of the 100 pt boundary at the origin.
    for (reference, at) in [(0, 0.0), (4, 25.0), (8, 50.0)] {
        let mut clip = distorted_repeater(true);
        let NodeKind::Repeat(spec) = &mut clip.kind else { panic!("a Repeater") };
        let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        let half = effect("distort.transform", serde_json::json!({"scaleH": 50, "scaleV": 50, "reference": reference}));
        grid.boundary_distortion = Some(Box::new(vectorcraft_doc::repeater::BoundaryDistortion { outline: None, effects: vec![half] }));
        let want = Rect::new(at, at, at + 50.0, at + 50.0);
        let (_, drawn) = clipped_region(&clip);
        assert!(near(drawn, want), "about point {reference}: {drawn:?}, not {want:?}");
        let group = clip_group_of(clip);
        let doc = doc_with_nested(&group);
        for n in [group, instance_of(6, "one")] {
            let mut boxes = leaf_boxes(&doc, &n);
            boxes.pop();
            assert_eq!(boxes.len(), 1, "about point {reference}: {boxes:?}");
            assert!(near(boxes[0], want), "about point {reference}: {:?}, not {want:?}", boxes[0]);
        }
    }
}

/// The boundary of a clipped Distorted Repeater takes part with the paint its copies show: a compound
/// shape's own fill, not that of its members, and the stroke of copies that only have one.
#[test]
fn a_clipped_distorted_repeater_has_the_paint_that_its_copies_show() {
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let mut compound = Node::group(NodeId(3), vec![sq(1, 0.0, Color::BLACK), sq(2, 5.0, Color::BLACK)]);
    compound.extras_mut().compound_shape = true;
    compound.appearance = Appearance::basic(red.clone(), Paint::None, 0.0).into();
    // The front square takes all of the back one, so only the blue square below shows.
    let mut front = Arc::unwrap_or_clone(sq(2, 0.0, Color::BLACK));
    front.extras_mut().shape_mode = ShapeMode::Subtract;
    let mut emptied = compound.clone();
    *emptied.children_mut().unwrap() = vec![sq(1, 0.0, Color::BLACK), Arc::new(front)];
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let over_blue = Node::group(NodeId(4), vec![sq(5, 0.0, blue), Arc::new(emptied)]);
    let mut stroked = Arc::unwrap_or_clone(sq(1, 0.0, Color::BLACK));
    stroked.appearance = Appearance::basic(Paint::None, red.clone(), 2.0).into();
    for (what, copied, fill, want) in [
        ("compound shape", compound, true, red.clone()),
        ("empty compound shape", over_blue, true, Paint::solid(blue)),
        ("stroked", stroked, false, red),
    ] {
        let mut clip = distorted_repeater(true);
        let NodeKind::Repeat(spec) = &mut clip.kind else { panic!("a Repeater") };
        spec.source[0] = Arc::new(copied);
        let leaves = member_leaves(None, &clip_group_of(clip), None);
        let [shape, _] = &leaves[..] else { panic!("{what}: two shapes, not {}", leaves.len()) };
        let painted: Vec<_> = shape.appearance.items.iter().filter(|i| paints(i)).map(|i| (i.is_fill(), i.paint().clone())).collect();
        assert_eq!(painted, [(fill, want)], "{what}");
    }
}

/// An Intertwine with a Distorted Repeater below a nested clip group, whose clipping compound shape has
/// no paint, takes part with the fill and the opacity of the art that shows in that group.
#[test]
fn a_nested_clip_group_on_top_gives_the_fill_of_the_art_it_clips() {
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let square = |id, look| Node::path(NodeId(id), shapes::rectangle(Rect::new(300.0, 0.0, 400.0, 100.0)), look);
    let mut compound = Node::group(NodeId(41), vec![Arc::new(square(43, black()))]);
    compound.extras_mut().compound_shape = true;
    let mut art = square(44, Appearance::basic(red.clone(), Paint::None, 0.0));
    art.opacity = 0.5;
    let inner = Node::new(NodeId(42), NodeKind::Group { children: vec![Arc::new(compound), Arc::new(art)], clip: true });
    let clip = Node::new(NodeId(40), NodeKind::Intertwine { children: vec![Arc::new(distorted_repeater(true)), Arc::new(inner)] });
    let leaves = member_leaves(None, &clip_group_of(clip), None);
    let [shape, _] = &leaves[..] else { panic!("two shapes, not {}", leaves.len()) };
    assert!(near(shape.geometric_bounds().unwrap(), Rect::new(20.0, 0.0, 400.0, 100.0)));
    let painted: Vec<_> = shape.appearance.items.iter().filter(|i| paints(i)).map(|i| i.paint().clone()).collect();
    assert_eq!(painted, [red]);
    assert!((shape.opacity - 0.5).abs() < 1e-6, "{}", shape.opacity);
}

/// An Intertwine that is a clipping path and holds a clipped Distorted Repeater takes part as the area of
/// the Repeater's boundary, its other member and the place where that one is raised, which reaches past
/// both.
#[test]
fn a_raised_area_beside_a_distorted_repeater_takes_part_in_a_clipping_path() {
    let mut raised = Node::path(NodeId(41), shapes::rectangle(Rect::new(300.0, 0.0, 400.0, 100.0)), black());
    raised.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(350.0, -50.0, 450.0, 150.0))));
    let children = vec![Arc::new(distorted_repeater(true)), Arc::new(raised)];
    let woven = Node::new(NodeId(40), NodeKind::Intertwine { children });
    for (by, clip) in [(0.0, woven.clone()), (10.0, with_effect(woven, offset_10()))] {
        let (_, drawn) = clipped_region(&clip);
        assert!(near(drawn, Rect::new(20.0 - by, -50.0 - by, 450.0 + by, 150.0 + by)), "offset by {by}: {drawn:?}");
        let group = clip_group_of(clip);
        let doc = doc_with_nested(&group);
        for n in [group, instance_of(6, "one")] {
            let mut boxes = leaf_boxes(&doc, &n);
            boxes.pop();
            assert_eq!(boxes.len(), 1, "offset by {by}: {boxes:?}");
            assert!(near(boxes[0], drawn), "offset by {by}: {:?}, not {drawn:?}", boxes[0]);
        }
    }
}

/// The clipping path of a clip group in a live clipping path takes part grown by the 10 pt of the Offset
/// Path on its fill, as the canvas clips.
#[test]
fn a_nested_clipping_path_has_the_effects_of_its_fill() {
    let mut square = square_at_100();
    square.transform(craft_geom::Affine::translate((200.0, 0.0)), false);
    square.appearance.items[0].effects_mut().push(offset_10());
    let inner = Node { id: NodeId(42), ..clip_group_of(square) };
    let woven = NodeKind::Intertwine { children: vec![Arc::new(distorted_repeater(true)), Arc::new(inner)] };
    let clip = Node::new(NodeId(40), woven);
    let (_, drawn) = clipped_region(&clip);
    assert!(near(drawn, Rect::new(20.0, 0.0, 410.0, 210.0)), "{drawn:?}");
    let group = clip_group_of(clip);
    let doc = doc_with_nested(&group);
    for n in [group, instance_of(6, "one")] {
        let boxes = leaf_boxes(&doc, &n);
        assert_eq!(boxes.len(), 2, "{boxes:?}");
        assert!(near(boxes[0], drawn), "{:?}, not {drawn:?}", boxes[0]);
    }
}

/// A click reaches the art that a clipped Distorted Repeater clips where the canvas shows it: inside
/// the boundary moved 20 pt to the right, also when the Repeater has no effect of its own or is in a repeat.
#[test]
fn a_click_reaches_what_a_distorted_repeater_clips_where_it_shows() {
    use vectorcraft_doc::hit;
    hit::set_clip_region(crate::reshaped_clip_outline);
    for (what, clip) in [("Repeater", distorted_repeater(true)), ("repeat", one_cell(distorted_repeater(true)))] {
        let mut doc = Document::new(800.0, 800.0);
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), 0, clip_group_of(clip)).unwrap();
        let shown = |x: f64| hit::ancestor_clips_contain(&doc, NodeId(120), Point::new(x, 50.0), Default::default());
        assert_eq!([10.0, 50.0, 110.0, 130.0].map(shown), [false, true, true, false], "{what}");
    }
}

/// A click finds a symbol instance on the art that a clipped Distorted Repeater in the symbol shows past
/// its plain boundary, also when the symbol is in the art of another one.
#[test]
fn a_click_reaches_what_a_distorted_repeater_clips_in_a_symbol() {
    use vectorcraft_doc::hit;
    hit::set_clip_region(crate::reshaped_clip_outline);
    let square = Node::path(NodeId(120), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)), black());
    let children = vec![Arc::new(distorted_repeater(true)), Arc::new(square)];
    let group = Node::new(NodeId(121), NodeKind::Group { children, clip: true });
    for symbol in ["one", "two"] {
        let mut doc = doc_with_nested(&group);
        let layer = doc.layers[0].id;
        let id = doc.alloc_id();
        doc.insert(Some(layer), 0, Node { id, ..instance_of(6, symbol) }).unwrap();
        let found = |x: f64| hit::hit_test(&doc, Point::new(x, 50.0), Default::default()).map(|h| h.leaf);
        assert_eq!([60.0, 115.0, 130.0].map(found), [Some(id), Some(id), None], "{symbol}");
    }
}

/// A live object in a group whose Pathfinder effect is hidden, or is Trap, which keeps the members,
/// takes part as in a plain group when the group is the clipping path.
#[test]
fn a_live_object_in_a_clipping_group_without_an_operation_keeps_its_effects() {
    for (id, visible) in [("pathfinder.add", false), (crate::TRAP, true)] {
        let mut clip = Node::group(NodeId(41), vec![Arc::new(with_effect(one_cell(square_at_100()), offset_10()))]);
        clip.appearance.effects.push(Effect { visible, ..effect(id, serde_json::json!({})) });
        let group = clip_group_of(clip);
        let doc = doc_with_nested(&group);
        for n in [group, instance_of(6, "one")] {
            let boxes = leaf_boxes(&doc, &n);
            assert_eq!(boxes.len(), 2, "{id}: {boxes:?}");
            assert!(near(boxes[0], Rect::new(90.0, 90.0, 210.0, 210.0)), "{id}: {boxes:?}");
        }
    }
}

/// The copies of a repeat that is a clipping path count against the budget of live art and against
/// what the caller reserves, before the shape is made: with room for one object less, it has none.
#[test]
fn the_copies_in_a_live_clipping_path_keep_to_the_budgets() {
    use vectorcraft_doc::live;
    let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(square_at_100())], 0.0, 0.0);
    if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
        (*rows, *cols) = (2, 3);
    }
    let copied = effect("distort.transform", serde_json::json!({"moveH": 1000, "copies": 50}));
    let grid = with_effect(Node::new(NodeId(12), NodeKind::Repeat(grid)), copied);
    let made = live::expanded_group(&grid, None).count();
    assert!(made > 6, "{made}");
    let shapes = |n: Option<Node>| n.unwrap().children().unwrap().len();
    let within = |room: usize| shapes(live::with_generation_budget(room, || crate::clip::live_clip_shape(&grid, None)));
    assert_eq!((within(made), within(made - 1)), (1, 0));

    let asked = std::cell::Cell::new(0);
    let reserving = |n: &Node, room: usize| {
        asked.set(0);
        let reserve = |n: usize| {
            asked.set(asked.get() + n);
            asked.get() <= room
        };
        shapes(crate::clip::live_clip_shape(n, Some(&reserve)))
    };
    assert_eq!(reserving(&grid, usize::MAX), 1);
    let cost = asked.get();
    assert!((6..=2 * made).contains(&cost), "the six copies, not those of the effect: {cost}");
    assert_eq!((reserving(&grid, cost), reserving(&grid, cost - 1)), (1, 0));
    // The copies that a live object in the clipping path makes count as well.
    let around = with_effect(one_cell(grid), offset_10());
    assert_eq!(reserving(&around, usize::MAX), 1);
    let nested = asked.get();
    assert!(nested > cost, "{nested}, not more than {cost}");
    assert_eq!((reserving(&around, nested), reserving(&around, nested - 1)), (1, 0));
}

/// The area of the compound shape of a 100 pt square and `front`, which subtracts from it: as an
/// object of its own, and in a symbol, one and two symbols deep.
fn subtracted_areas(mut front: Node) -> [f64; 3] {
    front.extras_mut().shape_mode = ShapeMode::Subtract;
    let mut shape = Node::group(NodeId(30), vec![Arc::new(square_at_100()), Arc::new(front)]);
    shape.extras_mut().compound_shape = true;
    shape.appearance = black().into();
    let doc = doc_with_nested(&shape);
    let hook = |c: &Node| crate::outline_object(Some(&doc), c);
    [shape, instance_of(6, "one"), instance_of(6, "two")].map(|n| {
        let leaves = member_leaves(Some(&doc), &n, Some(&hook));
        assert_eq!(leaves.len(), 1);
        area(&leaves[0])
    })
}

/// A live object in a compound shape inside a symbol keeps its shape mode, with an effect of its own
/// or without. Added to the 100 pt square, each of these would make an area of more than 10,001.
#[test]
fn a_live_object_in_a_symbols_compound_shape_keeps_its_shape_mode() {
    for (what, plain) in live_kinds(150.0) {
        for (how, front) in [("plain", plain.clone()), ("scaled", with_effect(plain, scaled(50.0)))] {
            let [outside, one, two] = subtracted_areas(front);
            assert!(outside < 10_001.0, "{what}, {how}: {outside}");
            if what == "intertwine" {
                // Its squares cover the right half of the 100 pt square, and scaled none of it.
                let want = if how == "plain" { 5_000.0 } else { 10_000.0 };
                assert!((outside - want).abs() < 0.1, "{what}, {how}: {outside}");
            }
            assert!((one - outside).abs() < 0.1 && (two - outside).abs() < 0.1, "{what}, {how}: {one} and {two}, not {outside}");
        }
    }
}

/// So does type, whose outlines take its place.
#[test]
fn type_in_a_symbols_compound_shape_keeps_its_shape_mode() {
    if skip_without_craft_fonts() {
        return;
    }
    let mut text = TextObject::point(Point::new(120.0, 180.0), "HH", CharStyle::default());
    for r in &mut text.runs {
        r.style.size = 60.0;
    }
    let [outside, one, two] = subtracted_areas(Node::new(NodeId(31), NodeKind::Text(Box::new(text))));
    assert!(outside < 9_999.0, "{outside}");
    assert!((one - outside).abs() < 0.1 && (two - outside).abs() < 0.1, "{one} and {two}, not {outside}");
}

/// The instances in an Intertwine count toward the symbol art of the operation, also when it is in a
/// symbol: all of them take part with room for exactly their art, and room for one object less is too
/// little.
#[test]
fn the_instances_in_an_intertwine_keep_to_the_symbol_art_of_the_operation() {
    let members = [30, 31].map(|id| Arc::new(with_effect(instance_of(id, "a"), offset_10())));
    let woven = Node::new(NodeId(32), NodeKind::Intertwine { children: members.into() });
    let mut doc = doc_with_nested(&woven);
    doc.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "a".into(), art: Arc::new(square_at_100()) });
    for (what, n) in [("outside", woven), ("one", instance_of(6, "one")), ("two", instance_of(6, "two"))] {
        let (widths, used, spent, _) = object_with_room(&doc, &n, crate::SYMBOL_ART_MAX_NODES);
        assert_eq!((widths, spent), (vec![120.0; 2], false), "{what}");
        let (widths, _, spent, _) = object_with_room(&doc, &n, used);
        assert_eq!((widths.len(), spent), (2, false), "{what}: room for all of it");
        assert!(object_with_room(&doc, &n, used - 1).2, "{what}: one object too many");
    }
}

/// An Intertwine of two 10 pt squares at 0 and 5, the back one raised in `area`.
fn squares_raised_in(area: Rect) -> Node {
    let mut back = sq(1, 0.0, Color::BLACK);
    Arc::make_mut(&mut back).extras_mut().intertwine = Some(Box::new(shapes::rectangle(area)));
    Node::new(NodeId(32), NodeKind::Intertwine { children: vec![back, sq(2, 5.0, Color::BLACK)] })
}

/// [`squares_raised_in`] an area that reaches 5 pt past the squares above and below.
fn raised_squares() -> Node {
    squares_raised_in(Rect::new(5.0, -5.0, 10.0, 15.0))
}

/// A compound shape with an Intertwine in a member draws the shapes of its members in a group with an
/// effect: 10 pt high, scaled to 5, without the raised area, which is 20 pt high.
#[test]
fn a_compound_shape_in_a_group_with_an_effect_leaves_raised_areas_out() {
    let mut shape = Node::group(NodeId(33), vec![Arc::new(Node::group(NodeId(34), vec![Arc::new(raised_squares())]))]);
    shape.extras_mut().compound_shape = true;
    shape.appearance = black().into();
    let outer = with_effect(Node::group(NodeId(35), vec![Arc::new(shape)]), scaled(50.0));
    let height = drawn_bounds(&outer).unwrap().height();
    assert!((height - 5.0).abs() < 1e-6, "{height}");
}

/// How many clip groups are in `n`, and how many copies of raised members that are marked as such.
fn clips_and_raised(n: &Node) -> (usize, usize) {
    let (mut clips, mut raised) = (0, 0);
    n.walk(&mut |c| {
        clips += usize::from(c.clips());
        raised += usize::from(c.extras().raised_copy);
    });
    (clips, raised)
}

/// A Pathfinder operation past its budget draws the members as they are, also the raised one of an
/// Intertwine: on a group that has a geometry effect too, and for a compound shape in a group with one.
/// Baked for a document, the copy of the raised member has no mark. Within its budget, the operation
/// replaces the members.
#[test]
fn an_operation_past_its_budget_draws_the_raised_members_of_an_intertwine() {
    let bars = |n: usize| {
        let mut g = crossing_bars(n, "pathfinder.divide");
        g.children_mut().unwrap().push(Arc::new(raised_squares()));
        g
    };
    let compound = |n: usize| {
        let mut shape = bars(n);
        shape.extras_mut().compound_shape = true;
        shape.appearance = black().into();
        Node::group(NodeId(35), vec![Arc::new(shape)])
    };
    // 130 x 130 bars overlap in more than `PATHFINDER_MAX_OVERLAPS` pairs.
    for (n, clips) in [(130, 1), (2, 0)] {
        for (what, g) in [("a Pathfinder group", bars(n)), ("a compound shape", compound(n))] {
            let g = with_effect(g, scaled(50.0));
            assert_eq!(clips_and_raised(&evaluate_container(None, &g).unwrap()).0, clips, "{what} of {n} x {n} bars");
            let baked = crate::bake::bake_art(&mut Document::new(800.0, 800.0), &g).unwrap();
            assert_eq!(clips_and_raised(&baked), (clips, 0), "{what} of {n} x {n} bars, baked");
        }
        // The Intertwine expanded in the document draws and leaves out the same copy.
        let mut g = bars(n);
        let woven = Arc::make_mut(g.children_mut().unwrap().last_mut().unwrap());
        let members = {
            let _marks = MarkRaised::enter();
            vectorcraft_doc::intertwine::expand(woven.children().unwrap()).into_iter().map(Arc::new).collect()
        };
        woven.kind = NodeKind::Group { children: members, clip: false };
        crate::settle_raised_copies(&mut g);
        assert_eq!(clips_and_raised(&g), (1, 1), "{n} x {n} bars, expanded");
        let g = with_effect(g, scaled(50.0));
        assert_eq!(clips_and_raised(&evaluate_container(None, &g).unwrap()).0, clips, "{n} x {n} bars, expanded and drawn");
    }
}

/// An envelope around a compound shape of `members`, as a clipping path.
fn clipping_bent_shape(members: Vec<Arc<Node>>) -> Node {
    use vectorcraft_doc::{EnvelopeKind, live};
    let mut shape = Node::group(NodeId(41), members);
    shape.extras_mut().compound_shape = true;
    shape.appearance = black().into();
    let warp = EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: live::WARP_NET };
    let envelope = NodeKind::Envelope {
        content: vec![Arc::new(shape)],
        kind: Box::new(warp),
        fidelity: 50.0,
        editing: false,
        options: Default::default(),
        frame: Box::new(craft_geom::Affine::IDENTITY),
    };
    let mut envelope = Node::new(NodeId(42), envelope);
    envelope.set_clipping_path(true);
    envelope
}

/// The area that an envelope around a compound shape of `members` clips to.
fn area_clipped_by_bent_shape(members: Vec<Arc<Node>>) -> f64 {
    let (path, rule) = crate::clip_outline(&clipping_bent_shape(members)).unwrap();
    po::area(&craft_geom::PathData::from_bezpath(&path), rule).abs()
}

/// A clipping envelope around a compound shape stays as it is once no more members may be visited, and
/// is the group of its evaluated art otherwise.
#[test]
fn an_envelope_with_an_operation_stays_live_past_the_limit_on_visits() {
    let envelope = clipping_bent_shape(vec![sq(1, 0.0, Color::BLACK), sq(2, 5.0, Color::BLACK)]);
    assert_eq!(crate::clip::with_clip_effects_applied_while(&envelope, || false), None);
    let art = crate::clip::with_clip_effects_applied_while(&envelope, || true).unwrap();
    assert!(matches!(art.kind, NodeKind::Group { .. }));
}

/// Area type in a compound shape in an envelope that clips takes part as its glyphs: subtracted from a
/// rectangle of the size of its frame, it leaves the rest of it, also when the frame is painted.
#[test]
fn a_painted_type_frame_in_a_clipping_envelope_is_no_part_of_its_compound_shape() {
    use vectorcraft_text::test_fonts::{HEIGHT_FAMILY, height_font};
    vectorcraft_text::FontDb::global().add_font(height_font(true).unwrap());
    let frame = || shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
    let base = || Arc::new(Node::path(NodeId(40), frame(), black()));
    let subtracted = |painted: bool| {
        let style = CharStyle { font_family: HEIGHT_FAMILY.into(), size: 40.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
        let mut text = TextObject::point(Point::ZERO, "II", style);
        text.kind = vectorcraft_doc::TextKind::Area { frame: frame() };
        if painted {
            text.type_path_paint = Some(Box::new(black()));
        }
        let mut text = Node::new(NodeId(43), NodeKind::Text(Box::new(text)));
        text.extras_mut().shape_mode = ShapeMode::Subtract;
        area_clipped_by_bent_shape(vec![base(), Arc::new(text)])
    };
    let (whole, painted, plain) = (area_clipped_by_bent_shape(vec![base()]), subtracted(true), subtracted(false));
    assert!(plain > whole * 0.5 && plain < whole - 50.0, "{plain} of {whole}");
    assert!((painted - plain).abs() < 1e-6, "{painted}, not {plain}");
}

/// A clipping path that is an envelope around a compound shape clips to the area the operation leaves,
/// with a raised member of an Intertwine in it as without one.
#[test]
fn an_envelope_around_a_compound_shape_clips_to_the_area_it_leaves() {
    let base = || Arc::new(Node::path(NodeId(40), shapes::rectangle(Rect::new(0.0, -10.0, 20.0, 20.0)), black()));
    let clipped = area_clipped_by_bent_shape;
    let subtracted = |raised: bool| {
        let mut woven = raised_squares();
        if !raised {
            Arc::make_mut(&mut woven.children_mut().unwrap()[0]).extras_mut().intertwine = None;
        }
        woven.extras_mut().shape_mode = ShapeMode::Subtract;
        clipped(vec![base(), Arc::new(woven)])
    };
    let (whole, with, without) = (clipped(vec![base()]), subtracted(true), subtracted(false));
    // The two squares cover part of the base.
    assert!(without > 0.0 && without < whole * 0.9, "{without} of {whole}");
    assert!((with - without).abs() < 1e-6, "{with}, not {without}");
}

/// A Pathfinder effect on an envelope that clips does nothing, also when the envelope holds a compound
/// shape: it clips to that shape and the square beside it, where Subtract would leave the shape alone.
/// The compound shape in it still subtracts.
#[test]
fn a_pathfinder_effect_on_a_clipping_envelope_leaves_its_art_apart() {
    use vectorcraft_doc::{EnvelopeKind, live};
    let clipped = |content: Vec<Arc<Node>>, effects: &[Effect]| {
        let warp = EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: live::WARP_NET };
        let envelope = NodeKind::Envelope {
            content,
            kind: Box::new(warp),
            fidelity: 50.0,
            editing: false,
            options: Default::default(),
            frame: Box::new(craft_geom::Affine::IDENTITY),
        };
        let mut envelope = Node::new(NodeId(42), envelope);
        envelope.appearance.effects.extend(effects.iter().cloned());
        envelope.set_clipping_path(true);
        let (path, rule) = crate::clip_outline(&envelope).unwrap();
        po::area(&craft_geom::PathData::from_bezpath(&path), rule).abs()
    };
    let shape = |mode: ShapeMode| {
        let mut front = sq(2, 5.0, Color::BLACK);
        Arc::make_mut(&mut front).extras_mut().shape_mode = mode;
        let mut shape = Node::group(NodeId(41), vec![sq(1, 0.0, Color::BLACK), front]);
        shape.extras_mut().compound_shape = true;
        shape.appearance = black().into();
        Arc::new(shape)
    };
    let subtract = effect("pathfinder.subtract", serde_json::json!({}));
    let content = |mode| vec![shape(mode), sq(3, 20.0, Color::BLACK)];
    let without = clipped(content(ShapeMode::Subtract), &[]);
    let added = clipped(content(ShapeMode::Add), &[]);
    // Before the bend, the art is 15 pt wide in all, and 25 pt when the shape adds its members.
    assert!(without > 0.0 && without < added * 0.8, "{without} of {added}");
    let with = clipped(content(ShapeMode::Subtract), &[subtract]);
    assert!((with - without).abs() < 1e-6, "{with}, not {without}");
}

/// With Distort Appearance, a geometry effect of a member of a compound shape bends with the art in a
/// clipping path as it does in the envelope drawn: the 20 pt square is moved to the middle of the base
/// first, and then bent there.
#[test]
fn an_effect_in_an_envelope_that_clips_bends_with_the_art() {
    use vectorcraft_doc::{EnvelopeKind, live};
    let base = Node::path(NodeId(40), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 50.0)), black());
    let square = Node::path(NodeId(41), shapes::rectangle(Rect::new(0.0, 15.0, 20.0, 35.0)), black());
    let mut square = with_effect(square, effect("distort.transform", serde_json::json!({"moveH": 90})));
    square.extras_mut().shape_mode = ShapeMode::Intersect;
    let mut shape = Node::group(NodeId(42), vec![Arc::new(base), Arc::new(square)]);
    shape.extras_mut().compound_shape = true;
    shape.appearance = black().into();
    let warp = EnvelopeKind::Warp { style: "arc".into(), bend: 50.0, h: 0.0, v: 0.0, horizontal: true, version: live::WARP_NET };
    let envelope = NodeKind::Envelope {
        content: vec![Arc::new(shape)],
        kind: Box::new(warp),
        fidelity: 100.0,
        editing: false,
        options: live::EnvelopeOptions { distort_appearance: true, ..Default::default() },
        frame: Box::new(craft_geom::Affine::IDENTITY),
    };
    let mut envelope = Node::new(NodeId(43), envelope);
    let drawn = crate::expand_live_deep(None, &envelope);
    let mut area = None;
    drawn.walk(&mut |n| {
        if n.is_compound_shape() {
            area = compound_shape_area(None, n, None).and_then(|area| area.bounds());
        }
    });
    let want = area.unwrap();
    envelope.set_clipping_path(true);
    let (path, _) = crate::clip_outline(&envelope).unwrap();
    let got = craft_geom::PathData::from_bezpath(&path).bounds().unwrap();
    let apart = (got.x0 - want.x0).abs() + (got.y0 - want.y0).abs() + (got.x1 - want.x1).abs() + (got.y1 - want.y1).abs();
    assert!(apart < 1e-3, "{got:?}, not {want:?}");
}

/// A scaled group and a scaled repeat with an Intertwine give a compound shape the same shapes when a
/// group with an effect is around that shape as when none is, also when a raised area reaches past the
/// members on one side.
#[test]
fn scaled_members_of_a_compound_shape_are_measured_alike_in_a_group_with_an_effect() {
    let woven = squares_raised_in(Rect::new(5.0, -15.0, 10.0, 10.0));
    let group = Node::group(NodeId(34), vec![Arc::new(woven.clone())]);
    for (what, member) in [("a group", group), ("a repeat", one_cell(woven))] {
        let mut shape = Node::group(NodeId(33), vec![Arc::new(with_effect(member, scaled(50.0)))]);
        shape.extras_mut().compound_shape = true;
        shape.appearance = black().into();
        let hook = |c: &Node| crate::outline_object(None, c);
        let alone = compound_shape_area(None, &shape, Some(&hook)).unwrap().bounds().unwrap();
        assert!((alone.height() - 5.0).abs() < 1e-6, "{what}: {alone:?}");
        let moved = with_effect(Node::group(NodeId(35), vec![Arc::new(shape)]), effect("distort.transform", serde_json::json!({"moveH": 40})));
        let inside = drawn_bounds(&moved).unwrap();
        let want = alone + craft_geom::Vec2::new(40.0, 0.0);
        assert!((inside.origin() - want.origin()).hypot() < 1e-6 && (inside.height() - 5.0).abs() < 1e-6, "{what}: {inside:?}, not {want:?}");
    }
}

/// An Intertwine in a group with an effect, in a repeat or in an envelope also gives its two members
/// alone, without the copy of the raised one and the area that clips it.
#[test]
fn an_intertwine_in_other_art_takes_part_as_its_members() {
    use vectorcraft_doc::{EnvelopeKind, live};
    let woven = raised_squares();
    let warp = EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: live::WARP_NET };
    let envelope = NodeKind::Envelope {
        content: vec![Arc::new(woven.clone())],
        kind: Box::new(warp),
        fidelity: 50.0,
        editing: false,
        options: Default::default(),
        frame: Box::new(craft_geom::Affine::IDENTITY),
    };
    let group = with_effect(Node::group(NodeId(33), vec![Arc::new(woven.clone())]), scaled(50.0));
    for (what, n) in [("a group", group), ("a repeat", one_cell(woven)), ("an envelope", Node::new(NodeId(36), envelope))] {
        let doc = doc_with_nested(&n);
        let hook = |c: &Node| crate::outline_object(Some(&doc), c);
        for n in [n, instance_of(6, "one"), instance_of(6, "two")] {
            assert_eq!(member_leaves(Some(&doc), &n, Some(&hook)).len(), 2, "{what}");
        }
    }
}

/// A compound shape that subtracts an Intertwine from a square gives the same shapes in an envelope with a
/// raised member in the Intertwine as without one, on the canvas and for export. A group that divides
/// both gives the raised member the overlap, which the other one has without it. The raised area reaches
/// past the members, over the square.
#[test]
fn an_operation_in_an_envelope_takes_raised_areas_only_for_their_order() {
    use vectorcraft_doc::{EnvelopeKind, live};
    let base = Node::path(NodeId(40), shapes::rectangle(Rect::new(0.0, -10.0, 20.0, 20.0)), black());
    let bent = |operation: &str, raised: bool| {
        let mut woven = red_under_blue(raised.then_some(Rect::new(4.0, -5.0, 11.0, 15.0)));
        let mut g = Node::group(NodeId(41), vec![Arc::new(base.clone())]);
        if operation == "subtract" {
            woven.extras_mut().shape_mode = ShapeMode::Subtract;
            g.extras_mut().compound_shape = true;
            g.appearance = black().into();
        } else {
            g = with_effect(g, effect("pathfinder.divide", serde_json::json!({})));
        }
        g.children_mut().unwrap().push(Arc::new(woven));
        let warp = EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: live::WARP_NET };
        let envelope = NodeKind::Envelope {
            content: vec![Arc::new(g)],
            kind: Box::new(warp),
            fidelity: 50.0,
            editing: false,
            options: Default::default(),
            frame: Box::new(craft_geom::Affine::IDENTITY),
        };
        let envelope = Node::new(NodeId(42), envelope);
        let deep = crate::expand_live_deep(None, &envelope);
        [crate::expand_live_for_drawing(None, &envelope).remove(0), (*deep.children().unwrap()[0]).clone()]
    };
    let outlines = |g: &Node| {
        let mut out = vec![];
        for piece in pathfinder_children(None, g, None).unwrap() {
            piece.walk(&mut |c| out.extend(c.path_data().cloned()));
        }
        out
    };
    for operation in ["subtract", "divide"] {
        let (with, without) = (bent(operation, true), bent(operation, false));
        for (way, (with, without)) in ["canvas", "export"].into_iter().zip(with.iter().zip(&without)) {
            // The copy stays in the bent art, for effects to measure.
            assert_eq!((clips_and_raised(with), clips_and_raised(without)), ((1, 1), (0, 0)), "{operation}, {way}");
            if operation == "subtract" {
                let want = outlines(without);
                assert!(!want.is_empty(), "{operation}, {way}");
                assert_eq!(outlines(with), want, "{operation}, {way}");
                continue;
            }
            let [with, without] = [with, without].map(|g| pathfinder_children(None, g, None).unwrap());
            let [(red, blue), (red_below, blue_above)] = [&with, &without].map(|p| (area_of(p, RED), area_of(p, BLUE)));
            assert!(red > 1.5 * red_below && red_below > 0.0, "{operation}, {way}: {red} and {red_below}");
            assert!((red + blue - red_below - blue_above).abs() < 0.5, "{operation}, {way}: {red}, {blue}, {red_below}, {blue_above}");
        }
        let mut settled = with[0].clone();
        crate::settle_raised_copies(&mut settled);
        assert_eq!(settled, with[0], "{operation}, in a document");
    }
}

const RED: Color = Color::Cmyk { c: 0.0, m: 1.0, y: 1.0, k: 0.0 };
const BLUE: Color = Color::Cmyk { c: 1.0, m: 0.0, y: 0.0, k: 0.0 };
const GREEN: Color = Color::Cmyk { c: 1.0, m: 0.0, y: 1.0, k: 0.0 };

/// An Intertwine of a red 10 pt square at 0 and a blue one at 5 in front of it, the red one raised in
/// `area`.
fn red_under_blue(area: Option<Rect>) -> Node {
    let mut red = sq(1, 0.0, RED);
    Arc::make_mut(&mut red).extras_mut().intertwine = area.map(|r| Box::new(shapes::rectangle(r)));
    Node::new(NodeId(32), NodeKind::Intertwine { children: vec![red, sq(2, 5.0, BLUE)] })
}

/// An area over the upper half of the overlap of [`red_under_blue`], which reaches past both squares.
const UPPER_HALF: Rect = Rect::new(2.0, -5.0, 20.0, 5.0);

/// The area of the `pieces` filled with `color`, to a thousandth of a square point.
fn area_of(pieces: &[Arc<Node>], color: Color) -> f64 {
    let filled = pieces.iter().filter(|n| n.appearance.fill_paint().color() == Some(color));
    (filled.map(|n| area(n)).sum::<f64>() * 1e3).round() / 1e3
}

/// The areas of the red and the blue pieces that Pathfinder effect `id` leaves of `members`, and how many
/// pieces there are.
fn red_and_blue(doc: &Document, id: &str, members: Vec<Node>) -> (f64, f64, usize) {
    let hook = |c: &Node| crate::outline_object(Some(doc), c);
    let g = with_effect(Node::group(NodeId(10), members.into_iter().map(Arc::new).collect()), effect(id, serde_json::json!({})));
    let pieces = pathfinder_children(Some(doc), &g, Some(&hook)).unwrap();
    (area_of(&pieces, RED), area_of(&pieces, BLUE), pieces.len())
}

/// The Divide effect takes a filled open path as the area its fill rule gives it, and cuts along the lines
/// of any other open path.
#[test]
fn a_divide_effect_keeps_the_area_of_a_filled_open_path() {
    let near = |a: f64, b: f64| (a - b).abs() < 0.01;
    let divided = |points: &[(f64, f64)], fill: Paint, fill_rule: FillRule| {
        let line = craft_geom::SubPath::polyline(&points.iter().map(|&(x, y)| Point::new(x, y)).collect::<Vec<_>>(), false);
        let mut open = Node::path(NodeId(2), PathData::single(line), Appearance::basic(fill, Paint::solid(Color::BLACK), 1.0));
        if let NodeKind::Path { rule, .. } = &mut open.kind {
            *rule = fill_rule;
        }
        red_and_blue(&Document::new(100.0, 100.0), "pathfinder.divide", vec![(*sq(1, 0.0, RED)).clone(), open])
    };

    // A triangle of 50 square points that covers 12.5 of the red square.
    let corner = [(5.0, 5.0), (15.0, 5.0), (15.0, 15.0)];
    for rule in [FillRule::NonZero, FillRule::EvenOdd] {
        let (red, blue, _) = divided(&corner, Paint::solid(BLUE), rule);
        assert!(near(red, 87.5) && near(blue, 50.0), "{rule:?}: red {red}, blue {blue}");
    }
    let (red, blue, _) = divided(&corner, Paint::None, FillRule::NonZero);
    assert!(near(red, 100.0) && blue == 0.0, "without a fill: red {red}, blue {blue}");

    // Two sides of a triangle traced twice: the first one runs across the square, and so does the way back.
    let twice = [(-5.0, 5.0), (15.0, 5.0), (15.0, 20.0)].repeat(2);
    let (red, blue, pieces) = divided(&twice, Paint::solid(BLUE), FillRule::EvenOdd);
    assert!(near(red, 100.0) && blue == 0.0 && pieces == 3, "red {red}, blue {blue}, {pieces} pieces");
    let (_, blue, _) = divided(&twice, Paint::solid(BLUE), FillRule::NonZero);
    assert!(near(blue, 150.0), "blue {blue}");
}

/// A fill that is hidden, or that paints only closed subpaths, gives an open path no area in a Divide effect.
#[test]
fn a_divide_effect_goes_by_the_fills_that_paint_open_paths() {
    let corner = craft_geom::SubPath::polyline(&[Point::new(5.0, 5.0), Point::new(15.0, 5.0), Point::new(15.0, 15.0)], false);
    let mut hidden = FillLayer::new(Paint::solid(BLUE));
    hidden.visible = false;
    let mut closed_only = FillLayer::new(Paint::solid(BLUE));
    closed_only.effects.push(effect(CLOSED_PARTS, serde_json::Value::Null));
    for (fill, area) in [(FillLayer::new(Paint::solid(BLUE)), 50.0), (hidden, 0.0), (closed_only, 0.0)] {
        let appearance = Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() };
        let open = Node::path(NodeId(2), PathData::single(corner.clone()), appearance);
        let (path, ..) = operand_geometry(PathfinderOp::Divide, &open).unwrap();
        assert_eq!(path.subpaths[0].closed, area > 0.0, "{open:?}");
        assert!(!operand_geometry(PathfinderOp::Trim, &open).unwrap().0.subpaths[0].closed);
    }
}

/// A Divide effect draws its members when a filled open path crosses itself too often to be combined.
#[test]
fn a_divide_effect_draws_its_members_when_an_open_path_is_too_complex() {
    // 2,200 lines across and 2,200 down in one path: 4,840,000 pairs of them can cross.
    let (step, side) = (|i: u32| f64::from(i) * 0.25, |i: u32| 550.0 * f64::from(i % 2));
    let across = (0..=2200).map(|i| Point::new(side(i), step(i)));
    let down = (0..=2200).map(|i| Point::new(step(i), side(i)));
    let tangle = PathData::single(craft_geom::SubPath::polyline(&across.chain(down).collect::<Vec<_>>(), false));
    assert_eq!(po::try_area(&tangle, FillRule::EvenOdd), Err(po::PathOpsError::TooComplex));
    let mut tangle = Node::path(NodeId(2), tangle, Appearance::basic(Paint::solid(BLUE), Paint::None, 0.0));
    if let NodeKind::Path { rule, .. } = &mut tangle.kind {
        *rule = FillRule::EvenOdd;
    }
    let g = with_effect(Node::group(NodeId(10), vec![sq(1, 0.0, RED), Arc::new(tangle)]), effect("pathfinder.divide", serde_json::json!({})));
    assert_eq!(pathfinder_children(None, &g, None).as_deref(), g.children().map(|c| c.as_slice()));
}

/// A Divide effect on a line alone leaves nothing, as a line encloses no area. That is no refusal, so its members
/// are not left apart.
#[test]
fn a_divide_effect_on_an_unfilled_open_path_leaves_nothing() {
    let corner = craft_geom::SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(10.0, 10.0)], false);
    let line = Node::path(NodeId(1), PathData::single(corner), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
    let group = with_effect(Node::group(NodeId(10), vec![Arc::new(line)]), effect("pathfinder.divide", serde_json::json!({})));
    assert_eq!(crate::try_whole_effects(|| pathfinder_result(None, &group, None)), Ok(Some((vec![], true))));
}

/// A Divide effect with more lines than it can cut with leaves its members as they are, also where one of them is
/// raised over another. It does not divide the filled areas without the lines. With a few lines it gives the same
/// pieces on the canvas and to an edit that requires whole effects.
#[test]
fn a_divide_effect_with_too_many_lines_leaves_its_members_apart() {
    // `n` lines across the two squares and `n` down them.
    let lines = |n: u32| {
        let crossed = |i: u32| {
            let at = (f64::from(i) + 0.5) / f64::from(n);
            [[(0.0, at * 10.0), (15.0, at * 10.0)], [(at * 15.0, 0.0), (at * 15.0, 10.0)]]
        };
        let lines = (0..n).flat_map(crossed).map(|ends| craft_geom::SubPath::polyline(&ends.map(Point::from), false)).collect();
        Node::path(NodeId(3), PathData::new(lines), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0))
    };
    let doc = Document::new(100.0, 100.0);
    for (raised, cut) in [(None, (50.0, 100.0, 15)), (Some(UPPER_HALF), (75.0, 75.0, 16))] {
        let divided = || red_and_blue(&doc, "pathfinder.divide", vec![red_under_blue(raised), lines(2)]);
        assert_eq!(divided(), cut, "raised in {raised:?}");
        assert_eq!(crate::try_whole_effects(divided), Ok(cut), "raised in {raised:?}, for an edit");
        // The 90,000 crossings split the lines into more than 131,072 edges.
        let members = vec![Arc::new(red_under_blue(raised)), Arc::new(lines(300))];
        let group = with_effect(Node::group(NodeId(10), members.clone()), effect("pathfinder.divide", serde_json::json!({})));
        assert_eq!(pathfinder_result(None, &group, None), Some((members, false)), "raised in {raised:?}");
    }
}

/// The edges that close the filled open paths of a Divide effect count toward its segments: past the limit
/// the group draws its members.
#[test]
fn the_closing_edges_of_filled_open_paths_count_in_a_divide_effect() {
    // Two segments each, three once closed.
    let corners = |count: usize, fill: Paint| {
        let corner = |i: usize| {
            let x = 20.0 + 2.0 * i as f64;
            craft_geom::SubPath::polyline(&[Point::new(x, 0.0), Point::new(x + 1.0, 0.0), Point::new(x + 1.0, 1.0)], false)
        };
        Node::path(NodeId(2), PathData::new((0..count).map(corner).collect()), Appearance::basic(fill, Paint::None, 0.0))
    };
    let many = PATHFINDER_MAX_SEGMENTS / 3 + 1;
    let filled = corners(many, Paint::solid(BLUE));
    assert!(within_budget([&filled]) && !closing_edges_fit(PathfinderOp::Divide, [&filled].into_iter()));
    assert!(closing_edges_fit(PathfinderOp::Trim, [&filled].into_iter()));
    assert!(closing_edges_fit(PathfinderOp::Divide, [&corners(many, Paint::None)].into_iter()));
    assert!(closing_edges_fit(PathfinderOp::Divide, [&corners(many - 1, Paint::solid(BLUE))].into_iter()));
    // Straight lines have no area, so they stay open and get no edge.
    let line = |i: usize| craft_geom::SubPath::polyline(&[Point::new(i as f64, 0.0), Point::new(i as f64, 1.0)], false);
    let lines = PathData::new((0..=PATHFINDER_MAX_SEGMENTS / 2).map(line).collect());
    let lines = Node::path(NodeId(3), lines, Appearance::basic(Paint::solid(BLUE), Paint::None, 0.0));
    assert!(closing_edges_fit(PathfinderOp::Divide, [&lines].into_iter()));

    let members = vec![(*sq(1, 0.0, RED)).clone(), filled];
    let g = with_effect(Node::group(NodeId(10), members.into_iter().map(Arc::new).collect()), effect("pathfinder.divide", serde_json::json!({})));
    assert_eq!(pathfinder_children(None, &g, None).as_deref(), g.children().map(|c| c.as_slice()));
}

/// Divide, Trim and Merge give the part of the overlap where the back square is raised its paint, and
/// Crop does inside the cropping shape: wherever the Intertwine is in the group, in a symbol, and also
/// once it is expanded among the members of the group.
#[test]
fn pathfinder_effects_paint_the_overlap_as_the_raised_square_shows_it() {
    let woven = red_under_blue(Some(UPPER_HALF));
    let expanded = {
        let _marks = MarkRaised::enter();
        vectorcraft_doc::intertwine::expand(woven.children().unwrap())
    };
    assert_eq!(expanded.len(), 3, "two squares and a copy");
    let doc = doc_with_nested(&woven);
    let group = Node::group(NodeId(33), vec![Arc::new(woven.clone())]);
    let still = effect("distort.transform", serde_json::json!({"moveH": 0, "copies": 0, "scaleH": 100}));
    // The clipping path, which nothing paints, is taken out of the shapes before those of the Intertwine.
    let clip = Node::path(NodeId(35), shapes::rectangle(Rect::new(-1.0, -1.0, 20.0, 11.0)), Appearance::default());
    let mut clipped = Node::group(NodeId(34), vec![Arc::new(clip), Arc::new(woven.clone())]);
    clipped.set_clips(true);
    let cases = [
        ("alone", vec![woven.clone()]),
        ("in a clip group", vec![clipped]),
        ("in a group", vec![group.clone()]),
        ("in a group with an effect", vec![with_effect(group, still)]),
        ("in a repeat", vec![one_cell(woven)]),
        ("in a symbol", vec![instance_of(6, "one")]),
        ("in a nested symbol", vec![instance_of(6, "two")]),
        ("expanded", expanded),
    ];
    let crop = Node::path(NodeId(9), shapes::rectangle(Rect::new(2.0, 2.0, 13.0, 8.0)), black());
    for (what, members) in cases {
        // The edges of the raised area split neither square outside the overlap.
        assert_eq!(red_and_blue(&doc, "pathfinder.divide", members.clone()), (75.0, 75.0, 4), "{what}: divide");
        assert_eq!(red_and_blue(&doc, "pathfinder.trim", members.clone()), (75.0, 75.0, 2), "{what}: trim");
        assert_eq!(red_and_blue(&doc, "pathfinder.merge", members.clone()), (75.0, 75.0, 2), "{what}: merge");
        let mut cropped = members;
        cropped.push(crop.clone());
        assert_eq!(red_and_blue(&doc, "pathfinder.crop", cropped), (33.0, 33.0, 2), "{what}: crop");
    }
}

/// Group 33 of `members` with a green fill of its own below them.
fn over_green(members: Vec<Arc<Node>>) -> Node {
    let mut n = Node::group(NodeId(33), members);
    n.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(GREEN)))];
    n.appearance.contents_index = Some(1);
    n
}

/// The own fill of a group around an Intertwine adds a shape below its members, for the place that an
/// effect moved a member from. The raised areas still go with their members and not with the number of
/// shapes before those.
#[test]
fn a_shape_added_below_an_intertwine_moves_no_raised_area() {
    let woven = red_under_blue(Some(UPPER_HALF));
    let expanded = {
        let _marks = MarkRaised::enter();
        vectorcraft_doc::intertwine::expand(woven.children().unwrap())
    };
    assert_eq!(expanded.len(), 3, "two squares and a copy");
    let doc = Document::new(100.0, 100.0);
    let moved = with_effect(Node::clone(&sq(4, 40.0, Color::BLACK)), effect("distort.transform", serde_json::json!({"moveH": 20})));
    for (what, members) in [("live", vec![woven]), ("expanded", expanded)] {
        let group = over_green(std::iter::once(moved.clone()).chain(members).map(Arc::new).collect());
        let (mut found, paint) = (vec![], OwnPaint::for_op(PathfinderOp::Divide));
        operand_leaves(Some(&doc), &group, None, &SymbolNodes::default(), Some(&paint), &mut found);
        let parts: Vec<Vec<usize>> = found.iter().map(|l| l.extras().woven.iter().map(|w| w.part).collect()).collect();
        assert_eq!(parts, [vec![], vec![], vec![0], vec![1]], "{what}: the green shape, the moved square, red and blue");
        for (id, pieces) in [("pathfinder.divide", 6), ("pathfinder.trim", 4), ("pathfinder.merge", 4)] {
            assert_eq!(red_and_blue(&doc, id, vec![group.clone()]), (75.0, 75.0, pieces), "{what}: {id}");
        }
    }
}

/// A raised member that only the fill of a group below the contents paints does not hide the fill of
/// the member that it is raised over: the canvas draws that fill above the one of the group.
#[test]
fn a_raised_member_without_a_fill_hides_no_fill_above_that_of_its_group() {
    let mut woven = red_under_blue(Some(UPPER_HALF));
    Arc::make_mut(&mut woven.children_mut().unwrap()[0]).appearance = Appearance::default().into();
    let around = Node::group(NodeId(10), vec![Arc::new(over_green(vec![Arc::new(woven)]))]);
    let g = with_effect(around, effect("pathfinder.divide", serde_json::json!({})));
    let pieces = pathfinder_children(None, &g, None).unwrap();
    assert_eq!((area_of(&pieces, GREEN), area_of(&pieces, BLUE), pieces.len()), (50.0, 100.0, 3));
}

/// A layer with a Pathfinder effect follows the raised areas of an Intertwine in it as a group does.
#[test]
fn a_layer_follows_the_raised_areas_of_an_intertwine() {
    for (id, pieces) in [("pathfinder.divide", 4), ("pathfinder.trim", 2), ("pathfinder.merge", 2)] {
        let mut layer = with_effect(Node::layer(NodeId(10), "Layer", vectorcraft_doc::LayerColor::Preset(0)), effect(id, serde_json::json!({})));
        layer.children_mut().unwrap().push(Arc::new(red_under_blue(Some(UPPER_HALF))));
        let out = pathfinder_children(None, &layer, None).unwrap();
        assert_eq!((area_of(&out, RED), area_of(&out, BLUE), out.len()), (75.0, 75.0, pieces), "{id}");
    }
}

/// Where two members are raised over a third, the one of the higher tier is in front, whichever is
/// further back in the stacking order.
#[test]
fn trim_puts_the_member_of_the_higher_tier_in_front() {
    let doc = Document::new(100.0, 100.0);
    let [left, upper] = [Rect::new(-1.0, -1.0, 5.0, 11.0), Rect::new(-1.0, -1.0, 11.0, 5.0)].map(shapes::rectangle);
    for (red_above, want) in [(true, (50.0, 25.0, 3)), (false, (25.0, 50.0, 3))] {
        let (mut red, mut blue) = (sq(1, 0.0, RED), sq(2, 0.0, BLUE));
        let (low, high) = if red_above { (&mut blue, &mut red) } else { (&mut red, &mut blue) };
        // The lower tier is raised in the left half and the higher one in the upper half.
        Arc::make_mut(low).extras_mut().intertwine = Some(Box::new(left.clone()));
        Arc::make_mut(high).extras_mut().intertwine_tiers = vec![upper.clone()];
        let woven = Node::new(NodeId(32), NodeKind::Intertwine { children: vec![red, blue, sq(3, 0.0, Color::BLACK)] });
        assert_eq!(red_and_blue(&doc, "pathfinder.trim", vec![woven]), want, "red above: {red_above}");
    }
}

/// An Intertwine with nothing raised gives every Pathfinder effect exactly what a plain group of its
/// members gives, and so do raised areas with the effects that take each member as one shape or draw
/// only outlines.
#[test]
fn raised_areas_change_only_the_effects_that_paint_by_order() {
    let run = |id: &str, member: Node| {
        let g = with_effect(Node::group(NodeId(10), vec![Arc::new(member), sq(4, 7.0, Color::BLACK)]), effect(id, serde_json::json!({})));
        pathfinder_children(None, &g, None).unwrap()
    };
    let mut same = vec![];
    for id in PATHFINDER_EFFECTS.map(|(id, _, _)| id).into_iter().chain([crate::trap::TRAP]) {
        let plain = run(id, Node::group(NodeId(32), red_under_blue(None).children().unwrap().clone()));
        if id == crate::trap::TRAP {
            // Trap keeps the members as they are, below its traps.
            assert_eq!(run(id, red_under_blue(None))[2..], plain[2..], "{id}");
            continue;
        }
        assert_eq!(run(id, red_under_blue(None)), plain, "{id}");
        if run(id, red_under_blue(Some(UPPER_HALF))) == plain {
            same.push(id.trim_start_matches("pathfinder."));
        }
    }
    // Hard Mix gives the same colors in any order.
    assert_eq!(same, ["add", "intersect", "exclude", "subtract", "minusBack", "outline", "hardMix"]);
}

/// The pieces of a raised member have its opacity and blend mode in the raised area too, also those of
/// Hard Mix.
#[test]
fn a_raised_piece_has_the_transparency_of_its_member() {
    let mut woven = red_under_blue(Some(UPPER_HALF));
    let red = Arc::make_mut(&mut woven.children_mut().unwrap()[0]);
    (red.opacity, red.blend) = (0.5, BlendMode::Multiply);
    for id in ["pathfinder.divide", "pathfinder.trim", "pathfinder.hardMix"] {
        let g = with_effect(Node::group(NodeId(10), vec![Arc::new(woven.clone())]), effect(id, serde_json::json!({})));
        let pieces = pathfinder_children(None, &g, None).unwrap();
        let clear: f64 = pieces.iter().filter(|n| (n.opacity, n.blend) == (0.5, BlendMode::Multiply)).map(|n| area(n)).sum();
        assert!((clear - 75.0).abs() < 1e-6, "{id}: {clear}");
    }
}

/// Soft Mix mixes the color of the raised square over that of the other one where it is in front.
#[test]
fn soft_mix_mixes_in_the_order_that_shows() {
    let params = serde_json::json!({"mixingRate": 25.0});
    let g = with_effect(Node::group(NodeId(10), vec![Arc::new(red_under_blue(Some(UPPER_HALF)))]), effect("pathfinder.softMix", params));
    let pieces = pathfinder_children(None, &g, None).unwrap();
    assert_eq!(pieces.len(), 4);
    for (what, shade) in [("blue over red", Color::cmyk(0.8, 0.2, 0.2, 0.0)), ("red over blue", Color::cmyk(0.2, 0.8, 0.8, 0.0))] {
        assert_eq!(area_of(&pieces, shade), 25.0, "{what}: {pieces:?}");
    }
}

/// Trap makes its strips along the edges that show: where the yellow square is raised, inside the blue
/// one along the yellow one's far edge.
#[test]
fn trap_follows_the_edges_that_show() {
    let far_edge = |area: Option<Rect>| {
        let mut woven = red_under_blue(area);
        let yellow = Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0));
        Arc::make_mut(&mut woven.children_mut().unwrap()[0]).appearance = Appearance::basic(yellow, Paint::None, 0.0).into();
        let g = with_effect(Node::group(NodeId(10), vec![Arc::new(woven)]), effect(crate::trap::TRAP, serde_json::json!({"thickness": 1.0})));
        let out = pathfinder_children(None, &g, None).unwrap();
        assert_eq!(out.len(), 2, "the Intertwine and one trap");
        out[1].geometric_bounds().unwrap().x1
    };
    let (raised, plain) = (far_edge(Some(UPPER_HALF)), far_edge(None));
    assert!((raised - 11.0).abs() < 0.02 && (plain - 6.0).abs() < 0.02, "{raised} and {plain}");
}

/// The segments of raised areas count against the budget of an operation before it runs. Past it, the
/// operation takes the members in their stacking order.
#[test]
fn raised_areas_count_against_the_budget_of_an_operation() {
    // A closed polygon of `n` segments over the upper half of the overlap.
    let around = |n: usize| {
        let at = |i: usize| std::f64::consts::TAU * i as f64 / n as f64;
        let points = (0..n).map(|i| Point::new(7.5 + 9.0 * at(i).cos(), -4.0 + 9.0 * at(i).sin()));
        PathData { subpaths: vec![craft_geom::SubPath { anchors: points.map(craft_geom::Anchor::corner).collect(), closed: true }] }
    };
    // Each square has four segments.
    for (segments, fits) in [(PATHFINDER_MAX_SEGMENTS - 8, true), (PATHFINDER_MAX_SEGMENTS - 7, false)] {
        let mut woven = red_under_blue(None);
        Arc::make_mut(&mut woven.children_mut().unwrap()[0]).extras_mut().intertwine = Some(Box::new(around(segments)));
        let (mut found, nodes, paint) = (vec![], SymbolNodes::default(), OwnPaint::for_op(PathfinderOp::Divide));
        operand_leaves(None, &woven, None, &nodes, Some(&paint), &mut found);
        let raised = paint.take_raised();
        let weaves = weaves_of(&raised, true, found.iter());
        assert_eq!((found.len(), weaves.len()), (2, 1), "{segments} segments");
        assert_eq!(woven_within_budget(&found, &weaves), fits, "{segments} segments");
        assert_eq!(fitting_raised(found.iter(), raised, &nodes).unwrap().len(), usize::from(fits), "{segments} segments");
        if !fits {
            assert_eq!(red_and_blue(&Document::new(100.0, 100.0), "pathfinder.divide", vec![woven]), (50.0, 100.0, 3));
        }
    }
}

/// The marked copy of a raised symbol instance that has an effect of its own takes the art drawn for
/// the instance, which counts once in the allowance for symbol art.
#[test]
fn a_raised_instance_with_an_effect_is_drawn_once() {
    let doc = doc_with_nested(&sq(1, 0.0, RED));
    let hook = |c: &Node| crate::outline_object(Some(&doc), c);
    let mut symbol = with_effect(instance_of(6, "one"), effect("distort.transform", serde_json::json!({"moveH": 3})));
    symbol.extras_mut().intertwine = Some(Box::new(shapes::rectangle(UPPER_HALF)));
    let art = {
        let _marks = MarkRaised::enter();
        vectorcraft_doc::intertwine::expand(&[Arc::new(symbol), sq(2, 5.0, BLUE)])
    };
    assert_eq!(art.len(), 3, "two members and a copy");
    let drawn = |children: &[Node]| {
        let nodes = SymbolNodes::default();
        let mut group = Node::group(NodeId(10), children.iter().cloned().map(Arc::new).collect());
        draw_left_instances(Some(&doc), &mut group, &hook, &nodes);
        (nodes.left(), group.children().unwrap().clone())
    };
    let (left, members) = drawn(&art[..2]);
    assert!(matches!(members[0].kind, NodeKind::Group { .. }), "the instance is drawn");
    let (left_with_copy, all) = drawn(&art);
    assert_eq!(left_with_copy, left);
    assert_eq!(all[..2], members[..]);
    assert_eq!(all[2].children().unwrap()[1], members[0]);
}

/// Past the allowance for the art of raised copies, a plain member beside the instance keeps its stacking
/// order as well.
#[test]
fn past_the_allowance_no_member_of_the_group_is_raised() {
    let doc = doc_with_nested(&sq(1, 0.0, RED));
    let hook = |c: &Node| crate::outline_object(Some(&doc), c);
    let mut symbol = with_effect(instance_of(6, "one"), effect("distort.transform", serde_json::json!({"moveH": 3})));
    symbol.extras_mut().intertwine_tiers = vec![shapes::rectangle(UPPER_HALF)];
    let mut plain = sq(3, 2.0, BLUE);
    Arc::make_mut(&mut plain).extras_mut().intertwine = Some(Box::new(shapes::rectangle(UPPER_HALF)));
    let art = {
        let _marks = MarkRaised::enter();
        vectorcraft_doc::intertwine::expand(&[Arc::new(symbol), plain, sq(2, 5.0, BLUE)])
    };
    assert_eq!(art.len(), 5, "three members and two copies");
    for (room, raised) in [(true, 2), (false, 0)] {
        let nodes = SymbolNodes::default();
        assert!(nodes.charge_copies(if room { 0 } else { crate::SYMBOL_ART_MAX_NODES }));
        let mut group = Node::group(NodeId(10), art.iter().cloned().map(Arc::new).collect());
        draw_left_instances(Some(&doc), &mut group, &hook, &nodes);
        let (mut found, paint) = (vec![], OwnPaint::for_op(PathfinderOp::Divide));
        leaves_of_each(Some(&doc), group.children().unwrap(), Some(&hook), &nodes, Some(&paint), &mut found);
        assert_eq!(found.len(), 3, "room: {room}");
        assert_eq!(paint.raised.borrow().iter().map(Vec::len).sum::<usize>(), raised, "room: {room}");
    }
}

/// An effect that paints by the order of its members is incomplete once the areas of their marked copies
/// are left out for a limit. One that does not use those areas is whole, and so is one over a live
/// Intertwine, which has no such copies.
#[test]
fn an_effect_without_its_raised_areas_is_incomplete() {
    let doc = Document::new(100.0, 100.0);
    let hook = |c: &Node| crate::outline_object(Some(&doc), c);
    let woven = red_under_blue(Some(UPPER_HALF));
    let expanded = {
        let _marks = MarkRaised::enter();
        vectorcraft_doc::intertwine::expand(woven.children().unwrap())
    };
    assert_eq!(expanded.len(), 3, "two squares and a copy");
    let live = [woven];
    let whole = |id: &str, members: &[Node], compared: usize| {
        let g = Node::group(NodeId(10), members.iter().cloned().map(Arc::new).collect());
        let g = with_effect(g, effect(id, serde_json::json!({})));
        let nodes = SymbolNodes::default();
        nodes.compared.set(compared);
        crate::try_whole_effects(|| pathfinder_pieces(Some(&doc), &g, Some(&hook), Some(&nodes)).is_some())
    };
    for id in ["pathfinder.divide", crate::trap::TRAP] {
        assert_eq!(whole(id, &expanded, 0), Ok(true), "{id}");
        assert_eq!(whole(id, &expanded, usize::MAX), Err(crate::IncompleteEffect), "{id}");
        assert_eq!(whole(id, &live, usize::MAX), Ok(true), "{id}");
    }
    assert_eq!(whole("pathfinder.add", &expanded, usize::MAX), Ok(true));
    // Hard Mix uses the areas only for the transparency of the member in front.
    assert_eq!(whole("pathfinder.hardMix", &expanded, usize::MAX), Ok(true));
    let mut clear = expanded.clone();
    clear[1].opacity = 0.5;
    assert_eq!(whole("pathfinder.hardMix", &clear, usize::MAX), Err(crate::IncompleteEffect));
}

/// An effect that an edit gives the clipping path of an expanded copy reshapes the area where the member
/// is raised, as it reshapes what the canvas shows of the copy.
#[test]
fn an_effect_on_the_clipping_path_of_a_copy_moves_the_raised_area() {
    let mut expanded = {
        let _marks = MarkRaised::enter();
        vectorcraft_doc::intertwine::expand(red_under_blue(Some(UPPER_HALF)).children().unwrap())
    };
    let clip = Arc::make_mut(&mut expanded[2].children_mut().unwrap()[0]);
    *clip = with_effect(clip.clone(), effect("distort.transform", serde_json::json!({"moveV": 5})));
    // The area reaches over the whole overlap now.
    assert_eq!(red_and_blue(&Document::new(100.0, 100.0), "pathfinder.divide", expanded), (100.0, 50.0, 3));
}

/// The areas of marked copies are made only until they have more segments than an operation takes, and none
/// of them raises a member then. An effect that goes by no order makes none.
#[test]
fn the_areas_of_copies_are_made_up_to_the_budget() {
    const SEGMENTS: usize = PATHFINDER_MAX_SEGMENTS / 2;
    let turn = |i: usize| std::f64::consts::TAU * i as f64 / SEGMENTS as f64;
    let points = (0..SEGMENTS).map(|i| Point::new(7.5 + 9.0 * turn(i).cos(), -4.0 + 9.0 * turn(i).sin()));
    let area = PathData { subpaths: vec![craft_geom::SubPath { anchors: points.map(craft_geom::Anchor::corner).collect(), closed: true }] };
    let mut red = Node::clone(&sq(1, 0.0, RED));
    red.extras_mut().intertwine_tiers = vec![area; 5];
    let expanded = {
        let _marks = MarkRaised::enter();
        vectorcraft_doc::intertwine::expand(&[Arc::new(red), sq(2, 5.0, BLUE)])
    };
    let members: Vec<Arc<Node>> = expanded.iter().cloned().map(Arc::new).collect();
    assert_eq!(members.len(), 7, "two squares and five copies");
    // Without the blue square there is nothing to raise the red one over.
    let alone: Vec<Arc<Node>> = [&members[..1], &members[2..]].concat();
    // The third area is the first that does not fit.
    for (op, members, made) in
        [(PathfinderOp::Divide, &members, (2, 3 * SEGMENTS)), (PathfinderOp::Unite, &members, (2, 0)), (PathfinderOp::Divide, &alone, (1, 0))]
    {
        let (mut found, paint) = (vec![], OwnPaint::for_op(op));
        leaves_of_each(None, members, None, &SymbolNodes::default(), Some(&paint), &mut found);
        assert_eq!((found.len(), paint.area_segments.get()), made, "{op:?}");
        assert_eq!(paint.take_raised().len(), 0, "{op:?}");
    }
    assert_eq!(red_and_blue(&Document::new(100.0, 100.0), "pathfinder.divide", expanded), (50.0, 100.0, 3));
}

/// The art drawn for a raised instance counts once more for each of its copies, with its anchors. Past the
/// allowance for them no copy takes the art, and the members keep their stacking order while the operation
/// still runs.
#[test]
fn the_art_of_many_raised_copies_of_an_instance_is_limited() {
    const ANCHORS: usize = 30_000;
    let turn = |i: usize| std::f64::consts::TAU * i as f64 / ANCHORS as f64;
    let points = (0..ANCHORS).map(|i| Point::new(5.0 + 5.0 * turn(i).cos(), 5.0 + 5.0 * turn(i).sin()));
    let path = PathData { subpaths: vec![craft_geom::SubPath { anchors: points.map(craft_geom::Anchor::corner).collect(), closed: true }] };
    let doc = doc_with_nested(&Node::path(NodeId(1), path, Appearance::basic(Paint::solid(RED), Paint::None, 0.0)));
    let hook = |c: &Node| crate::outline_object(Some(&doc), c);
    for (copies, given) in [(8, 8), (9, 0)] {
        let mut symbol = with_effect(instance_of(6, "one"), effect("distort.transform", serde_json::json!({"moveH": 3})));
        symbol.extras_mut().intertwine_tiers = vec![shapes::rectangle(UPPER_HALF); copies];
        let art = {
            let _marks = MarkRaised::enter();
            vectorcraft_doc::intertwine::expand(&[Arc::new(symbol), sq(2, 5.0, BLUE)])
        };
        let mut group = Node::group(NodeId(10), art.into_iter().map(Arc::new).collect());
        let nodes = SymbolNodes::default();
        draw_left_instances(Some(&doc), &mut group, &hook, &nodes);
        let members = group.children().unwrap();
        assert_eq!(members.len(), 2 + copies);
        let shared = members[2..].iter().filter(|c| Arc::ptr_eq(&c.children().unwrap()[1], &members[0])).count();
        assert_eq!(shared, given, "{copies} copies");
        let size = objects_and_anchors(&members[0]);
        assert!(size > ANCHORS as u64 && 8 * size <= crate::SYMBOL_ART_MAX_NODES && 9 * size > crate::SYMBOL_ART_MAX_NODES, "{size}");
        assert_eq!((nodes.refused_copies(), nodes.spent()), (given == 0, false), "{copies} copies");
        let (mut found, paint) = (vec![], OwnPaint::for_op(PathfinderOp::Divide));
        leaves_of_each(Some(&doc), members, Some(&hook), &nodes, Some(&paint), &mut found);
        let raised: usize = paint.raised.borrow().iter().map(Vec::len).sum();
        assert_eq!((found.len(), raised, paint.unraised.get()), (2, given, given == 0), "{copies} copies");
        if given > 0 {
            // The count holds the art of each copy, and nothing more.
            assert!(nodes.charge_copies(crate::SYMBOL_ART_MAX_NODES - 8 * size));
        }
        assert!(!nodes.charge_copies(1), "{copies} copies");
    }
}

/// An Intertwine takes part as its members in their stacking order, without the area where one is
/// raised, and its opacity and blend mode reach them, in a symbol as well.
#[test]
fn an_intertwine_takes_part_as_its_members_with_its_transparency() {
    let mut woven = raised_squares();
    (woven.opacity, woven.blend) = (0.5, BlendMode::Multiply);
    let doc = doc_with_nested(&woven);
    let hook = |c: &Node| crate::outline_object(Some(&doc), c);
    for (what, n) in [("outside", woven), ("one", instance_of(6, "one")), ("two", instance_of(6, "two"))] {
        let leaves = member_leaves(Some(&doc), &n, Some(&hook));
        let looks: Vec<_> = leaves.iter().map(|l| (l.geometric_bounds().unwrap().x0, l.opacity, l.blend)).collect();
        assert_eq!(looks, [(0.0, 0.5, BlendMode::Multiply), (5.0, 0.5, BlendMode::Multiply)], "{what}");
    }
}

/// The geometry effects of an Intertwine itself reshape its members before the operation, and its
/// opacity reaches each of them once, without the area where one is raised, in a symbol as well.
#[test]
fn an_intertwine_with_an_effect_takes_part_as_its_reshaped_members() {
    let mut woven = with_effect(raised_squares(), effect("distort.transform", serde_json::json!({"moveH": 40})));
    woven.opacity = 0.5;
    let doc = doc_with_nested(&woven);
    let hook = |c: &Node| crate::outline_object(Some(&doc), c);
    for (what, n) in [("outside", woven), ("one", instance_of(6, "one")), ("two", instance_of(6, "two"))] {
        let leaves = member_leaves(Some(&doc), &n, Some(&hook));
        let boxes: Vec<_> = leaves.iter().map(|l| (l.geometric_bounds().unwrap(), l.opacity)).collect();
        let want = [40.0, 45.0].map(|x| (Rect::new(x, 0.0, x + 10.0, 10.0), 0.5));
        assert_eq!(boxes, want, "{what}");
    }
}

/// A blend, a repeat and a symbol instance in a compound shape keep their shape mode when a group
/// around the shape has an effect: each covers the right half of a 10 pt square and cuts it away.
#[test]
fn live_members_of_a_compound_shape_keep_their_shape_mode_under_a_group_effect() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, RepeatKind, RepeatSpec};

    let doc = doc_with_symbols(vec![("front", Node::group(NodeId(20), vec![sq(21, 5.0, Color::BLACK)]))]);
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
    let blend = NodeKind::Blend { children: vec![sq(2, 5.0, Color::BLACK), sq(3, 7.0, Color::BLACK)], spec };
    let mut repeat = RepeatSpec::grid(vec![sq(4, 5.0, Color::BLACK)], 0.0, 0.0);
    if let RepeatKind::Grid { rows, cols, .. } = &mut repeat.kind {
        (*rows, *cols) = (1, 1);
    }
    let fronts = [Node::new(NodeId(7), blend), Node::new(NodeId(7), NodeKind::Repeat(repeat)), instance_of(7, "front")];
    for (mut front, name) in fronts.into_iter().zip(["blend", "repeat", "instance"]) {
        front.extras_mut().shape_mode = ShapeMode::Subtract;
        let mut shape = Node::group(NodeId(8), vec![sq(1, 0.0, Color::BLACK), Arc::new(front)]);
        shape.extras_mut().compound_shape = true;
        shape.appearance = black().into();
        let art = drawn_group(&doc, vec![shape], effect("distort.transform", serde_json::json!({"moveH": 100})));
        let mut painted = vec![];
        art.walk(&mut |n| {
            if n.path_data().is_some() && !n.appearance.items.is_empty() {
                painted.push(area(n));
            }
        });
        let [painted] = painted.as_slice() else { panic!("{name}: one painted area, not {painted:?}") };
        assert!((painted - 50.0).abs() < 0.01, "{name}: {painted}");
    }
}

/// The pieces of two instances of one symbol, drawn with their own effects in the linked masks of a
/// group's members, have ids of their own in export.
#[test]
fn the_pieces_of_instances_in_masks_have_ids_of_their_own_in_export() {
    let mut art = square_at_100();
    art.id = NodeId(21);
    let mut d = doc_with_symbols(vec![("s", Node::group(NodeId(20), vec![Arc::new(art)]))]);
    let in_mask = [30, 31].map(|id| Arc::new(with_effect(instance_of(id, "s"), offset_10())));
    let mut member = square_at_100();
    member.id = NodeId(3);
    let member = masked_by(member, Node::group(NodeId(4), in_mask.into()), true);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, with_effect(Node::group(NodeId(10), vec![Arc::new(member)]), scaled(50.0))).unwrap();
    d.fix_next_id();
    let baked = crate::bake_document(&d).unwrap();
    let mut masks = vec![];
    baked.walk(|n| masks.extend(n.extras().mask.as_deref().map(|m| m.art.clone())));
    let [mask] = masks.as_slice() else { panic!("one mask, not {}", masks.len()) };
    let (paths, instances, effects) = paths_and_rest(mask);
    assert_eq!((paths.len(), instances, effects), (2, 0, 0));
    for path in paths {
        assert!((path.width() - 60.0).abs() < 1e-6, "{path:?}");
    }
    let mut ids = std::collections::HashSet::new();
    mask.walk(&mut |n| assert!(ids.insert(n.id), "duplicate id {}", n.id));
}

/// The mask of a symbol instance or an image without a document keeps its objects' effects to run
/// after the group's when the geometry effect of the member is on its fill or stroke, as when it is on
/// the object. With no geometry effect that paints on the member, and for one with a document, whose
/// own effects run first, the 100 pt square in the mask is offset to 120 pt before the group's
/// effects.
#[test]
fn the_mask_of_a_member_with_an_effect_on_its_fill_or_stroke_keeps_its_order() {
    let instance = || instance_of(1, "s");
    let fill = |e: Effect| {
        let mut fill = FillLayer::new(Paint::solid(Color::BLACK));
        fill.effects.push(e);
        AppearanceItem::Fill(fill)
    };
    let mut stroke = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
    stroke.effects.push(offset_10());
    let with_item = |mut n: Node, item: AppearanceItem| {
        n.appearance.items = vec![item];
        n
    };
    let hidden = Effect { visible: false, ..offset_10() };
    let rectangle = effect("convertToShape.rectangle", serde_json::json!({"relative": true, "extraW": 20, "extraH": 20}));
    let image = with_item(image_node(1), fill(rectangle));
    let doc = doc_with_symbols(vec![("s", square_at_100())]);
    let stroked = with_item(instance(), AppearanceItem::Stroke(stroke));
    for (what, doc, member, keeps) in [
        ("an instance's own effect without a document", None, with_effect(instance(), offset_10()), true),
        ("an instance's fill effect without a document", None, with_item(instance(), fill(offset_10())), true),
        ("an instance's stroke effect without a document", None, stroked.clone(), true),
        ("an instance's own effect", Some(&doc), with_effect(instance(), offset_10()), false),
        ("an instance's fill effect", Some(&doc), with_item(instance(), fill(offset_10())), false),
        ("an instance's stroke effect", Some(&doc), stroked, false),
        ("an image's fill effect without a document", None, image.clone(), true),
        ("an image's fill effect", Some(&doc), image, false),
        ("an instance's hidden fill effect", None, with_item(instance(), fill(hidden)), false),
        ("an instance without effects", None, instance(), false),
    ] {
        let member = masked_by(member, with_effect(square_at_100(), offset_10()), true);
        let mut group = Node::group(NodeId(10), vec![Arc::new(member)]);
        members_as_drawn(doc, &mut group);
        let mask = &group.children().unwrap()[0].extras().mask.as_deref().unwrap().art;
        let mut left = 0;
        mask.walk(&mut |c| left += crate::reshape::geometry_effects(c).len());
        let w = mask.geometric_bounds().unwrap().width();
        let (effects, width) = if keeps { (1, 100.0) } else { (0, 120.0) };
        assert_eq!(left, effects, "{what}: the effects left in the mask");
        assert!((w - width).abs() < 1e-6, "{what}: the mask is {w} pt wide");
    }
}

/// The path in a linked mask that a group's Transform effect copies keeps a linked mask of its own on
/// each copy when it has an Offset Path of its own.
#[test]
fn copies_of_a_mask_with_its_own_effect_each_carry_the_mask_on_it() {
    let mut mask_art = with_effect(square_at_100(), offset_10());
    mask_art.id = NodeId(4);
    let half = Node::path(NodeId(5), shapes::rectangle(Rect::new(100.0, 100.0, 150.0, 200.0)), black());
    let inner = Node::group(NodeId(6), vec![Arc::new(square_at_100())]);
    let g = Node::group(NodeId(10), vec![Arc::new(masked_by(inner, masked_by(mask_art, half, true), true))]);
    let g = with_effect(g, effect("distort.transform", serde_json::json!({"moveH": 300, "copies": 1})));
    let art = evaluate_container(None, &g).unwrap();
    let mask = &art.children().unwrap()[0].extras().mask.as_deref().unwrap().art;
    let copies = mask.children().unwrap();
    assert_eq!(copies.len(), 2, "the mask's path and its copy");
    for (c, x) in copies.iter().zip([400.0, 100.0]) {
        let half = c.extras().mask.as_deref().unwrap().art.geometric_bounds().unwrap();
        assert!((half.x0 - x).abs() < 1e-6 && (half.width() - 50.0).abs() < 1e-6, "{half:?}");
        let drawn = c.geometric_bounds().unwrap();
        assert!((drawn.x0 - (x - 10.0)).abs() < 1e-6 && (drawn.width() - 120.0).abs() < 1e-6, "{drawn:?}");
    }
}

/// A group's Transform effect copies a member whose linked mask art its own Offset Path shrinks to
/// nothing, with one path in the mask or two: the member, 100 pt to 200 pt, gets a copy that reaches
/// 500 pt.
#[test]
fn a_groups_transform_copies_a_member_whose_mask_its_own_effect_empties() {
    let shrunk = |id: u64| {
        let mut n = with_effect(square_at_100(), effect("path.offsetPath", serde_json::json!({"offset": -60})));
        n.id = NodeId(id);
        Arc::new(n)
    };
    for (what, in_mask) in [("one path", vec![shrunk(4)]), ("two paths", vec![shrunk(4), shrunk(5)])] {
        for strokes in [false, true] {
            let inner = Node::group(NodeId(6), vec![Arc::new(square_at_100())]);
            let member = masked_by(inner, Node::group(NodeId(7), in_mask.clone()), true);
            let params = serde_json::json!({"moveH": 300, "copies": 1, "strokes": strokes});
            let g = with_effect(Node::group(NodeId(10), vec![Arc::new(member)]), effect("distort.transform", params));
            let art = evaluate_container(None, &g).unwrap();
            let mask = &art.children().unwrap()[0].extras().mask.as_deref().unwrap().art;
            assert!(mask.geometric_bounds().is_none(), "{what}, strokes: {strokes}: {:?}", mask.geometric_bounds());
            let drawn = art.geometric_bounds().unwrap();
            assert!((drawn.x0 - 100.0).abs() < 1e-6 && (drawn.x1 - 500.0).abs() < 1e-6, "{what}, strokes: {strokes}: {drawn:?}");
        }
    }
}

/// The 10 pt length `key` of raster effect `id` on a member of a group whose Transform effect scales
/// by 200% with Scale Strokes & Effects on and `options`, after that effect. With `own` the member
/// has an Offset Path of its own, and with `masked` a linked opacity mask.
fn raster_length_in_a_scaled_group(own: bool, masked: bool, id: &str, key: &str, options: serde_json::Value) -> f64 {
    let mut member = square_at_100();
    if own {
        member = with_effect(member, offset_10());
    }
    member = with_effect(member, effect(id, serde_json::json!({key: 10})));
    if masked {
        member = masked_at_100(member, true);
    }
    let mut params = serde_json::json!({"scaleH": 200, "scaleV": 200, "strokes": true});
    params.as_object_mut().unwrap().extend(options.as_object().unwrap().clone());
    let g = with_effect(Node::group(NodeId(10), vec![Arc::new(member)]), effect("distort.transform", params));
    let art = evaluate_container(None, &g).unwrap();
    let effects = &art.children().unwrap()[0].appearance.effects;
    effects.iter().find(|e| e.id == id).unwrap().params[key].as_f64().unwrap()
}

/// A group's Transform effect with Scale Strokes & Effects on and no copies scales the raster effects
/// of a member with an effect of its own once, as it scales those of a member without one: with
/// Transform Objects on or off, and also a Rasterize effect, which does not follow the Transform.
#[test]
fn a_groups_transform_scales_the_raster_effects_of_a_member_with_its_own_effect() {
    for (own, masked) in [(false, false), (true, false), (true, true)] {
        for (id, key) in [("stylize.feather", "radius"), (crate::RASTERIZE, "addAround")] {
            for objects in [true, false] {
                let length = raster_length_in_a_scaled_group(own, masked, id, key, serde_json::json!({"objects": objects}));
                assert!((length - 20.0).abs() < 1e-9, "own: {own}, masked: {masked}, {id}, objects: {objects}: {length}");
            }
        }
    }
}

/// The user space of an SVG Filter on a member moves with it under a group's Transform effect that
/// scales strokes or moves patterns, also when the member has an effect of its own: doubled about
/// (150, 150) and moved by 300 pt, an origin at (100, 100) goes to (350, 50). With Transform Objects
/// off it stays, and only Scale Strokes & Effects scales the filter.
#[test]
fn a_groups_transform_moves_the_svg_filter_of_a_member_with_its_own_effect() {
    for (own, masked) in [(false, false), (true, false), (true, true)] {
        for (options, scale, origin) in [
            (serde_json::json!({"strokes": true}), 2.0, [350.0, 50.0]),
            (serde_json::json!({"patterns": true}), 1.0, [350.0, 50.0]),
            (serde_json::json!({"strokes": true, "objects": false}), 2.0, [100.0, 100.0]),
        ] {
            let mut member = square_at_100();
            if own {
                member = with_effect(member, offset_10());
            }
            member = with_effect(member, effect(crate::SVG_FILTER, serde_json::json!({"scale": 1.0, "origin": [100.0, 100.0]})));
            if masked {
                member = masked_at_100(member, true);
            }
            let mut params = serde_json::json!({"scaleH": 200, "scaleV": 200, "moveH": 300});
            params.as_object_mut().unwrap().extend(options.as_object().unwrap().clone());
            let g = with_effect(Node::group(NodeId(10), vec![Arc::new(member)]), effect("distort.transform", params));
            let art = evaluate_container(None, &g).unwrap();
            let effects = &art.children().unwrap()[0].appearance.effects;
            let filter = &effects.iter().find(|e| e.id == crate::SVG_FILTER).unwrap().params;
            let what = format!("own: {own}, masked: {masked}, {options}: {filter}");
            assert!((filter["scale"].as_f64().unwrap() - scale).abs() < 1e-9, "{what}");
            for (i, want) in origin.into_iter().enumerate() {
                assert!((filter["origin"][i].as_f64().unwrap() - want).abs() < 1e-6, "{what}");
            }
        }
    }
}

/// With Random on, that Transform scales the raster effects of a member with an effect of its own by
/// the same random share as those of a member without one.
#[test]
fn a_groups_random_transform_scales_the_raster_effects_of_a_member_with_its_own_effect() {
    for (id, key) in [("stylize.feather", "radius"), (crate::RASTERIZE, "addAround")] {
        let length = |own, masked| raster_length_in_a_scaled_group(own, masked, id, key, serde_json::json!({"random": true}));
        let plain = length(false, false);
        assert!(plain > 10.0 && plain < 20.0, "{id}: {plain}");
        for masked in [false, true] {
            let own = length(true, masked);
            assert!((own - plain).abs() < 1e-9, "{id}, masked: {masked}: {own}, not {plain}");
        }
    }
}

/// Export gives the pieces that the own effects of the objects in a mask draw ids of their own.
#[test]
fn the_pieces_of_a_masks_own_effects_have_ids_of_their_own_in_export() {
    let mut mask_art = with_effect(square_at_100(), offset_10());
    mask_art.id = NodeId(4);
    // The layer of a new document has the id 1.
    let mut member = square_at_100();
    member.id = NodeId(3);
    let g = with_effect(Node::group(NodeId(10), vec![Arc::new(masked_by(member, mask_art, true))]), scaled(50.0));
    let mut d = Document::new(800.0, 800.0);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, g).unwrap();
    d.fix_next_id();
    let baked = crate::bake_document(&d).unwrap();
    let mut masked = vec![];
    baked.walk(|n| masked.extend(n.extras().mask.is_some().then_some(n)));
    let [masked] = masked.as_slice() else { panic!("one object has the mask, not {}", masked.len()) };
    assert_eq!(masked.id, NodeId(3), "the member has the mask");
    let mask = &masked.extras().mask.as_deref().unwrap().art;
    let mut ids = vec![];
    mask.walk(&mut |n| ids.push(n.id));
    assert!(ids.first() == Some(&NodeId(4)) && ids.len() > 1, "{ids:?}");
    let unique: std::collections::HashSet<NodeId> = ids.iter().copied().collect();
    assert_eq!(unique.len(), ids.len(), "{ids:?}");
}

/// In a clip group, each Transform copy of generated art (id 0) with a linked mask and an Offset Path
/// of its own carries its mask, also beside a masked member that its own Offset Path shrinks to
/// nothing.
#[test]
fn copies_of_generated_masked_art_carry_their_masks_beside_a_member_that_draws_nothing() {
    let mut clip = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 700.0, 300.0)), Appearance::default());
    if let NodeKind::Path { clipping, .. } = &mut clip.kind {
        *clipping = true;
    }
    let mut generated = square_at_100();
    generated.id = NodeId(0);
    let mut shrunk = with_effect(square_at_100(), effect("path.offsetPath", serde_json::json!({"offset": -60})));
    shrunk.id = NodeId(3);
    let members = vec![Arc::new(clip), Arc::new(masked_at_100(with_effect(generated, offset_10()), true)), Arc::new(masked_at_100(shrunk, true))];
    let g = Node::new(NodeId(10), NodeKind::Group { children: members, clip: true });
    let g = with_effect(g, effect("distort.transform", serde_json::json!({"moveH": 300, "copies": 1})));
    let art = evaluate_container(None, &g).unwrap();
    let copies = art.children().unwrap()[1].children().unwrap();
    assert_eq!(copies.len(), 2, "the member and its copy");
    for (c, x) in copies.iter().zip([400.0, 100.0]) {
        let mask = c.extras().mask.as_deref().unwrap().art.geometric_bounds().unwrap();
        assert!((mask.x0 - x).abs() < 1e-6 && (mask.width() - 100.0).abs() < 1e-6, "the mask is at {mask:?}");
        let drawn = c.geometric_bounds().unwrap();
        assert!((drawn.x0 - (x - 10.0)).abs() < 1e-6 && (drawn.width() - 120.0).abs() < 1e-6, "{drawn:?}");
    }
}

/// A masked member with an effect of its own keeps the Transform copies that fit the budget, as one
/// without does.
#[test]
fn a_masked_member_with_its_own_effect_keeps_the_copies_that_fit() {
    let own = effect("distort.transform", serde_json::json!({"moveH": 5}));
    let mut art = Node::group(NodeId(10), vec![Arc::new(masked_by(with_effect(white_square(1), own), white_square(4), true))]);
    members_as_drawn(None, &mut art);
    assert!(crate::reshape::geometry_effects(&art.children().unwrap()[0]).is_empty(), "the member's own effect is applied");
    let one = crate::Budget::of(white_square(1).path_data().unwrap()).lines;
    // Room for the path, its mask and one copy of both, not for a second copy.
    let budget = crate::Budget { anchors: usize::MAX / 4, lines: 4 * one };
    let copies = effect("distort.transform", serde_json::json!({"moveH": 30, "copies": 2}));
    crate::reshape::reshape_leaves_within(&mut art, &[&copies], budget, None);
    let copies = art.children().unwrap()[0].children().expect("the object and its copy are objects of their own");
    assert_eq!(copies.len(), 2);
    for (c, x) in copies.iter().zip([30.0, 0.0]) {
        assert!((c.geometric_bounds().unwrap().x0 - (x + 5.0)).abs() < 1e-6, "{:?}", c.geometric_bounds());
        let mask = c.extras().mask.as_deref().unwrap().art.geometric_bounds().unwrap();
        assert!((mask.x0 - x).abs() < 1e-6, "the mask is at {mask:?}");
    }
}

/// Export and the art that a Pathfinder operation takes apply a masked member's own effects first,
/// as the canvas does.
#[test]
fn a_masked_members_own_effects_run_first_in_export_and_shape_art() {
    let g = with_effect(Node::group(NodeId(10), vec![Arc::new(masked_at_100(with_effect(square_at_100(), offset_10()), true))]), scaled(50.0));
    let w = drawn_bounds(&shape_art(None, &g, None).unwrap()).unwrap().width();
    assert!((w - 60.0).abs() < 1e-6, "shape art: {w}");
    let mut d = Document::new(800.0, 800.0);
    let layer = d.layers[0].id;
    d.raise_next_id(10_000);
    d.insert(Some(layer), 0, g).unwrap();
    d.fix_next_id();
    let baked = crate::bake_document(&d).unwrap();
    let w = baked.node(NodeId(10)).unwrap().geometric_bounds().unwrap().width();
    assert!((w - 60.0).abs() < 1e-6, "export: {w}");
}

/// The geometry effects of a live object in a linked opacity mask apply before those of the group
/// around the mask, as those of a live member do: an object that its own Transform effect moves
/// draws as one moved there by itself. Its Drop Shadow stays on it.
#[test]
fn a_live_object_in_a_mask_takes_its_own_effects_before_a_groups_effects() {
    use craft_geom::Affine;
    use vectorcraft_doc::RepeatSpec;
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};

    let square = |id, side| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(100.0, 100.0, 100.0 + side, 100.0 + side)), black()));
    let arc = EnvelopeKind::Warp { style: "arc".into(), bend: 35.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
    let envelope = NodeKind::Envelope {
        content: vec![square(21, 100.0)],
        kind: Box::new(arc),
        fidelity: 50.0,
        options: EnvelopeOptions::NEW,
        frame: Box::new(Affine::IDENTITY),
        editing: false,
    };
    let blend = NodeKind::Blend { children: vec![square(21, 50.0), square(22, 100.0)], spec: Default::default() };
    let repeat = NodeKind::Repeat(RepeatSpec::grid(vec![square(21, 20.0)], 5.0, 5.0));
    for (name, kind) in [("envelope", envelope), ("blend", blend), ("repeat", repeat)] {
        let live = with_effect(Node::new(NodeId(20), kind), effect("stylize.dropShadow", serde_json::json!({})));
        // The mask of a square in a group that scales it to half its size.
        let mask_of = |art: Node| {
            let mut masked = square_at_100();
            masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
            let group = with_effect(Node::group(NodeId(10), vec![Arc::new(masked)]), scaled(50.0));
            let art = crate::bake_container_appearance(None, &group, false).expect("the group's effect is baked");
            art.children().unwrap()[0].extras().mask.as_deref().unwrap().art.clone()
        };
        let mut moved = live.clone();
        moved.transform(Affine::translate((40.0, 0.0)), false);
        let want = mask_of(moved).geometric_bounds().unwrap();
        let art = mask_of(with_effect(live, effect("distort.transform", serde_json::json!({"moveH": 40}))));
        let got = art.geometric_bounds().unwrap();
        let apart = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1];
        assert!(apart.iter().all(|d| d.abs() < 1e-3), "{name}: {got:?}, moved by itself: {want:?}");
        let mut effects = vec![];
        art.walk(&mut |c| effects.extend(c.appearance.effects.iter().map(|e| e.id.clone())));
        assert_eq!(effects, ["stylize.dropShadow"], "{name}");
    }
}

/// Expanding an envelope keeps the effects of live objects in the disabled opacity masks and hidden
/// members of a group whose Transform effect it bends: they show again once turned on.
#[test]
fn expanding_an_envelope_keeps_the_effects_of_live_objects_that_do_not_show() {
    use craft_geom::Affine;
    use vectorcraft_doc::OpacityMask;
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};

    let shadowed_blend = |id| {
        let mut children = vec![square_at_100(), square_at_100()];
        children[0].id = NodeId(id + 1);
        children[1].id = NodeId(id + 2);
        let blend = NodeKind::Blend { children: children.into_iter().map(Arc::new).collect(), spec: Default::default() };
        with_effect(Node::new(NodeId(id), blend), effect("stylize.dropShadow", serde_json::json!({})))
    };
    let mut masked = square_at_100();
    masked.extras_mut().mask = Some(Box::new(OpacityMask { disabled: true, ..OpacityMask::new(shadowed_blend(20), true) }));
    let mut hidden = shadowed_blend(30);
    hidden.visible = false;
    for (name, member) in [("a disabled mask", masked), ("a hidden member", hidden)] {
        let group = with_effect(Node::group(NodeId(10), vec![Arc::new(square_at_100()), Arc::new(member)]), scaled(50.0));
        let envelope = NodeKind::Envelope {
            content: vec![Arc::new(group)],
            kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 35.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
            fidelity: 50.0,
            options: EnvelopeOptions::NEW,
            frame: Box::new(Affine::IDENTITY),
            editing: false,
        };
        let art = crate::try_live_outlines(|| crate::expanded_live_group(None, &Node::new(NodeId(40), envelope))).unwrap();
        let mut shadows = 0;
        vectorcraft_doc::swatches::walk_with_masks(&art, &mut |c| shadows += c.appearance.effects.len());
        assert_eq!(shadows, 1, "{name}");
    }
}

/// Without a document, a nested group with a 3D effect stays as it is, with its members: the
/// Transform listed after its Extrude still applies to its 3D art.
#[test]
fn a_nested_group_with_a_3d_effect_keeps_its_own_effects() {
    let inner = with_effect(square_at_100(), offset_10());
    let mut solid = with_effect(Node::group(NodeId(5), vec![Arc::new(inner)]), effect(crate::solids::EXTRUDE, serde_json::json!({})));
    solid.appearance.effects.push(scaled(50.0));
    let moved = effect("distort.transform", serde_json::json!({"moveH": 50}));
    let g = with_effect(Node::group(NodeId(10), vec![Arc::new(solid)]), moved);
    let art = evaluate_container(None, &g).unwrap();
    let ch = art.children().unwrap();
    assert!(
        matches!(ch[0].kind, NodeKind::Group { .. }) && ch[0].id == NodeId(5) && ch[0].appearance.effects.len() == 2,
        "{:?}",
        ch[0].appearance.effects
    );
    let member = &ch[0].children().unwrap()[0];
    assert!(matches!(member.kind, NodeKind::Path { .. }) && crate::reshape::geometry_effects(member).len() == 1, "{:?}", member.kind);
}

/// Members nested deeper than the depth limit keep their own effects as they are.
#[test]
fn members_past_the_depth_limit_stay_as_they_are() {
    let mut n = with_effect(square_at_100(), offset_10());
    for i in 0..vectorcraft_doc::depth::MAX_DEPTH {
        n = Node::group(NodeId(100 + i as u64), vec![Arc::new(n)]);
    }
    let g = with_effect(Node::group(NodeId(10), vec![Arc::new(n)]), scaled(50.0));
    let art = evaluate_container(None, &g).unwrap();
    let mut deepest = None;
    art.walk(&mut |c: &Node| {
        if c.id == NodeId(1) {
            deepest = Some(c.clone());
        }
    });
    let deepest = deepest.unwrap();
    assert!(matches!(deepest.kind, NodeKind::Path { .. }), "{:?}", deepest.kind);
    assert_eq!(crate::reshape::geometry_effects(&deepest).len(), 1);
}

/// The depth limit counts nested groups with effects of their own too.
#[test]
fn nested_groups_with_effects_count_toward_the_depth_limit() {
    let mut n = with_effect(square_at_100(), offset_10());
    for i in 0..vectorcraft_doc::depth::MAX_DEPTH {
        n = with_effect(Node::group(NodeId(100 + i as u64), vec![Arc::new(n)]), effect("distort.transform", serde_json::json!({"moveH": 1})));
    }
    let g = with_effect(Node::group(NodeId(10), vec![Arc::new(n)]), scaled(50.0));
    let art = evaluate_container(None, &g).unwrap();
    let mut deepest = None;
    art.walk(&mut |c: &Node| {
        if c.id == NodeId(1) && matches!(c.kind, NodeKind::Path { .. }) {
            deepest = Some(c.clone());
        }
    });
    assert!(deepest.is_some_and(|d| crate::reshape::geometry_effects(&d).len() == 1), "the deepest member keeps its effect");
}

/// The members of a clipping path count toward the member limit: with room for two more members,
/// the third member of a clipping group keeps its own effect as it is.
#[test]
fn clipping_path_members_past_the_member_limit_stay_as_they_are() {
    let member = |id: u64| {
        let mut m = with_effect(square_at_100(), offset_10());
        m.id = NodeId(id);
        Arc::new(m)
    };
    let clipping = Node::group(NodeId(20), vec![member(2), member(3), member(4)]);
    let mut clipped = Node::new(NodeId(5), NodeKind::Group { children: vec![Arc::new(clipping), Arc::new(square_at_100())], clip: true });
    // An enclosing call that has visited all the members it may but two.
    let _outer = DrawnFrame::enter().unwrap();
    DRAWN.with(|d| d.set((1, crate::SYMBOL_ART_MAX_NODES - 2)));
    members_as_drawn(None, &mut clipped);
    let clipping = clipped.children().unwrap()[0].clone();
    let effects: Vec<usize> = clipping.children().unwrap().iter().map(|m| crate::reshape::geometry_effects(m).len()).collect();
    assert_eq!(effects, [0, 0, 1], "the first two members take their Offset Path, the third keeps it");
    let widths: Vec<f64> = clipping.children().unwrap().iter().map(|m| m.geometric_bounds().unwrap().width()).collect();
    assert!((widths[0] - 120.0).abs() < 0.5 && (widths[1] - 120.0).abs() < 0.5 && (widths[2] - 100.0).abs() < 0.5, "{widths:?}");
}

/// The members a clipping group's Pathfinder effect takes count toward the member limit: with room
/// for both of them it leaves its result, and with room for one the group keeps them and the effect.
#[test]
fn a_clipping_groups_pathfinder_effect_stays_live_past_the_member_limit() {
    let member = |id: u64, x: f64| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 100.0, x + 100.0, 200.0)), black()));
    // Room for a result of the two members, visited after them, as well.
    for (room, cut) in [(4, true), (1, false)] {
        let subtract = Effect { id: "pathfinder.subtract".into(), params: serde_json::json!({}), visible: true };
        let clipping = with_effect(Node::group(NodeId(20), vec![member(2, 100.0), member(3, 150.0)]), subtract);
        let mut clipped = Node::new(NodeId(5), NodeKind::Group { children: vec![Arc::new(clipping), Arc::new(square_at_100())], clip: true });
        let _outer = DrawnFrame::enter().unwrap();
        DRAWN.with(|d| d.set((1, crate::SYMBOL_ART_MAX_NODES - room)));
        members_as_drawn(None, &mut clipped);
        let clipping = clipped.children().unwrap()[0].clone();
        assert_eq!(has_pathfinder(&clipping), !cut, "room for {room} members");
        assert_eq!(clipping.children().unwrap().len(), if cut { 1 } else { 2 }, "room for {room} members");
    }
}

/// The art that a nested clip group clips takes part in the Pathfinder effect of the clipping group
/// around it, so it counts toward the member limit too: this effect takes four members.
#[test]
fn a_clipping_groups_pathfinder_effect_counts_the_art_of_a_nested_clip_group() {
    let member = |id: u64, x: f64| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 100.0, x + 100.0, 200.0)), black()));
    for (room, cut) in [(8, true), (3, false)] {
        let subtract = Effect { id: "pathfinder.subtract".into(), params: serde_json::json!({}), visible: true };
        let nested = Node::new(NodeId(6), NodeKind::Group { children: vec![member(3, 150.0), member(4, 160.0)], clip: true });
        let clipping = with_effect(Node::group(NodeId(20), vec![member(2, 100.0), Arc::new(nested)]), subtract);
        let mut clipped = Node::new(NodeId(5), NodeKind::Group { children: vec![Arc::new(clipping), Arc::new(square_at_100())], clip: true });
        let _outer = DrawnFrame::enter().unwrap();
        DRAWN.with(|d| d.set((1, crate::SYMBOL_ART_MAX_NODES - room)));
        members_as_drawn(None, &mut clipped);
        assert_eq!(has_pathfinder(&clipped.children().unwrap()[0]), !cut, "room for {room} members");
    }
}

/// A compound clipping path with an effect of its own takes that effect when the member limit is
/// reached among its paths: with room for one more member, the first path (at 100 to 200) takes
/// its Offset Path, the second (at 300 to 400) goes in as it is, and the compound path's Offset
/// Path reshapes both, to 80 to 220 and 290 to 410.
#[test]
fn a_compound_clipping_path_takes_its_own_effect_at_the_member_limit() {
    let member = |id: u64, x: f64| {
        let path = Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 100.0, x + 100.0, 200.0)), black());
        Arc::new(with_effect(path, offset_10()))
    };
    let kind = NodeKind::Compound { children: vec![member(2, 100.0), member(3, 300.0)], rule: FillRule::NonZero };
    let clipping = with_effect(Node::new(NodeId(20), kind), offset_10());
    let mut clipped = Node::new(NodeId(5), NodeKind::Group { children: vec![Arc::new(clipping), Arc::new(square_at_100())], clip: true });
    // An enclosing call that has visited all the members it may but one.
    let _outer = DrawnFrame::enter().unwrap();
    DRAWN.with(|d| d.set((1, crate::SYMBOL_ART_MAX_NODES - 1)));
    members_as_drawn(None, &mut clipped);
    let clipping = clipped.children().unwrap()[0].clone();
    assert!(crate::reshape::geometry_effects(&clipping).is_empty(), "the compound path's Offset Path is in its geometry");
    let subpaths = clipping.path_data().unwrap().subpaths.clone();
    let bounds: Vec<(f64, f64)> = subpaths.into_iter().map(|sp| PathData::single(sp).bounds().unwrap()).map(|b| (b.x0, b.x1)).collect();
    let near = |(a, b): (f64, f64), (x0, x1): (f64, f64)| (a - x0).abs() < 0.5 && (b - x1).abs() < 0.5;
    assert!(bounds.len() == 2 && near(bounds[0], (80.0, 220.0)) && near(bounds[1], (290.0, 410.0)), "{bounds:?}");
}

/// An image or a symbol instance that a group's Transform effect moves takes the placed gradients
/// of its own fills along, as a path does, and each copy takes them as many times as it takes the
/// transform.
#[test]
fn a_groups_transform_moves_the_gradients_placed_on_an_images_own_fills() {
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
    use vectorcraft_doc::ImageObject;
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let ramp = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    let geom = GradientGeom { start: (0.0, 5.0).into(), end: (10.0, 5.0).into(), aspect: 1.0, focal: None };
    let placed = Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..ramp }));
    let image = || {
        NodeKind::Image(Box::new(ImageObject {
            key: "k".into(),
            width: 10,
            height: 10,
            xf: craft_geom::Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        }))
    };
    let instance = || NodeKind::SymbolInstance { symbol: "s".into(), xf: craft_geom::Affine::IDENTITY };
    let starts = |kind: NodeKind, params: serde_json::Value| {
        let mut object = Node::new(NodeId(1), kind);
        object.appearance = Appearance::basic(placed.clone(), Paint::None, 0.0).into();
        let mut g = Node::group(NodeId(10), vec![Arc::new(object), sq(2, 20.0, Color::BLACK)]);
        g.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
        let art = evaluate_container(None, &g).unwrap();
        let mut out = vec![];
        art.walk(&mut |c: &Node| {
            if let (NodeKind::Image(_) | NodeKind::SymbolInstance { .. }, Paint::Gradient(p)) = (&c.kind, c.appearance.fill_paint()) {
                out.push(p.geom.unwrap().start.x);
            }
        });
        out
    };
    for kind in [image as fn() -> NodeKind, instance] {
        assert_eq!(starts(kind(), serde_json::json!({"moveH": 30})), [30.0], "{:?}", kind());
        assert_eq!(starts(kind(), serde_json::json!({"moveH": 30, "copies": 2})), [60.0, 30.0, 0.0], "{:?}", kind());
    }
}

/// A group's Transform effect that turns its art turns the gradients fitted to its paths, to the
/// group's own fill, to a nested group's own fill and to an image's and a symbol instance's own
/// fills: each is fixed to its fit on its own object first. A move leaves the members' gradients
/// fitted.
#[test]
fn a_groups_transform_turns_the_gradients_fitted_to_its_members_and_its_own_fill() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    use vectorcraft_doc::ImageObject;
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let fitted = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let square = |id: u64, x: f64| {
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::basic(fitted.clone(), Paint::None, 0.0)))
    };
    let mut image = Node::new(
        NodeId(4),
        NodeKind::Image(Box::new(ImageObject {
            key: "k".into(),
            width: 10,
            height: 10,
            xf: craft_geom::Affine::translate((30.0, 0.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    image.appearance = Appearance::basic(fitted.clone(), Paint::None, 0.0).into();
    // A symbol instance whose symbol is not in a document is measured as the 20 pt square about
    // its origin: here 22.5..27.5 across and 2.5..7.5 down.
    let at = craft_geom::Affine::translate((25.0, 5.0)) * craft_geom::Affine::scale(0.25);
    let mut instance = Node::new(NodeId(6), NodeKind::SymbolInstance { symbol: "s".into(), xf: at });
    instance.appearance = Appearance::basic(fitted.clone(), Paint::None, 0.0).into();
    // Ends of each gradient by object id; none for a gradient still fitted.
    let ends = |params: serde_json::Value| {
        let mut inner = Node::group(NodeId(5), vec![square(2, 10.0)]);
        inner.appearance.items.push(AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(fitted.clone())));
        let mut g = Node::group(NodeId(10), vec![square(1, 0.0), Arc::new(inner), Arc::new(image.clone()), Arc::new(instance.clone())]);
        g.appearance.items.push(AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(fitted.clone())));
        g.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
        let art = evaluate_container(None, &g).unwrap();
        let mut out = std::collections::BTreeMap::new();
        art.walk(&mut |c: &Node| {
            if let Paint::Gradient(p) = c.appearance.fill_paint() {
                out.insert(c.id.0, p.geom.map(|g| (g.start, g.end)));
            }
        });
        out
    };
    let near = |a: Point, b: Point| a.distance(b) < 1e-6;
    // A quarter turn about the group's center (20, 5): (x, 5) goes to (20, 5 + 20 - x), so a ramp
    // from (x0, 5) to (x1, 5) runs from (20, 25 - x0) up to (20, 25 - x1).
    let turned = ends(serde_json::json!({"rotate": 90}));
    let want = [(1, 0.0, 10.0), (2, 10.0, 20.0), (5, 10.0, 20.0), (4, 30.0, 40.0), (6, 22.5, 27.5), (10, 0.0, 40.0)];
    for (id, x0, x1) in want {
        let got = turned.get(&id).copied().flatten();
        let ok = got.is_some_and(|(s, e)| near(s, Point::new(20.0, 25.0 - x0)) && near(e, Point::new(20.0, 25.0 - x1)));
        assert!(ok, "object {id}: {got:?} in {turned:?}");
    }
    // The group's own fill is fixed to its fit on the art it paints, which the move took to 30..70.
    let moved = ends(serde_json::json!({"moveH": 30}));
    let group = moved.get(&10).copied().flatten();
    assert!(group.is_some_and(|(s, e)| near(s, Point::new(30.0, 5.0)) && near(e, Point::new(70.0, 5.0))), "{moved:?}");
    assert!(moved.len() == 6 && [1, 2, 4, 5, 6].iter().all(|id| moved[id].is_none()), "{moved:?}");
}

#[test]
fn a_transform_on_a_group_paints_each_copy_with_its_own_gradient() {
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let ramp = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    let geom = GradientGeom { start: (0.0, 5.0).into(), end: (10.0, 5.0).into(), aspect: 1.0, focal: None };
    let paints = [Paint::Gradient(Box::new(ramp.clone())), Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..ramp }))];
    for (k, paint) in paints.into_iter().enumerate() {
        let square = Arc::new(Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(paint, Paint::None, 0.0)));
        let mut g = Node::group(NodeId(10), vec![square]);
        let params = serde_json::json!({"moveH": 30, "copies": 2});
        g.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
        let art = evaluate_container(None, &g).unwrap();
        let copies = art.children().unwrap()[0].children().expect("the object and its copies are objects of their own");
        assert_eq!(copies.len(), 3);
        // The original is on top, after the copies below it.
        for (i, c) in copies.iter().rev().enumerate() {
            // Each copy's own box: an unplaced gradient fits it, a placed one moved with it.
            assert!((c.geometric_bounds().unwrap().x0 - 30.0 * i as f64).abs() < 1e-6);
            match c.appearance.fill_paint() {
                Paint::Gradient(g) if k == 0 => assert!(g.geom.is_none(), "copy {i} fits its own box"),
                Paint::Gradient(g) => assert!((g.geom.unwrap().start.x - 30.0 * i as f64).abs() < 1e-6, "copy {i}"),
                p => panic!("a gradient: {p:?}"),
            }
        }
    }
}

/// A white 10 pt square with id `id` at the origin.
fn white_square(id: u64) -> Node {
    Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0))
}

/// `n` masked by `art`, linked or not.
fn masked_by(mut n: Node, art: Node, linked: bool) -> Node {
    let mut mask = vectorcraft_doc::OpacityMask::new(art, true);
    mask.linked = linked;
    n.extras_mut().mask = Some(Box::new(mask));
    n
}

/// The geometry effects that reshape a group's members, one at a time.
fn reshaping_effects() -> Vec<Effect> {
    let fx = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
    let corners = serde_json::json!({"corners": [[1.0 / 3.0, 0.0], [4.0 / 3.0, 0.0], [1.0, 1.0], [0.0, 1.0]]});
    vec![
        fx("distort.transform", serde_json::json!({"moveH": 30})),
        fx("distort.transform", serde_json::json!({"rotate": 90})),
        fx("distort.twist", serde_json::json!({"angle": 90})),
        fx("distort.freeDistort", corners),
        fx("warp.arc", serde_json::json!({})),
        fx("distort.roughen", serde_json::json!({"size": 5, "seed": 3})),
        fx("distort.zigZag", serde_json::json!({})),
        fx("distort.puckerBloat", serde_json::json!({"amount": 50})),
        fx("distort.tweak", serde_json::json!({})),
        fx("path.offsetPath", serde_json::json!({"offset": 3})),
        fx("stylize.roundCorners", serde_json::json!({"radius": 3})),
    ]
}

/// A group's geometry effect reshapes the art of a member's linked opacity mask as it reshapes the
/// member: a mask drawn over the member still covers it. An unlinked mask stays where it is.
#[test]
fn a_groups_geometry_effects_reshape_a_members_linked_mask_with_it() {
    let square = white_square(1);
    let original = square.path_data().cloned();
    for e in reshaping_effects() {
        for linked in [true, false] {
            let member = masked_by(square.clone(), white_square(4), linked);
            let mut g = Node::group(NodeId(10), vec![Arc::new(member), sq(2, 20.0, Color::BLACK)]);
            g.appearance.effects.push(e.clone());
            let art = evaluate_container(None, &g).unwrap();
            let member = &art.children().unwrap()[0];
            let mask = member.extras().mask.as_deref().unwrap();
            assert!(member.path_data().cloned() != original, "{}: the member is reshaped", e.id);
            let want = if linked { member.path_data().cloned() } else { original.clone() };
            assert_eq!(mask.art.path_data().cloned(), want, "{} (linked: {linked})", e.id);
            assert_eq!(mask.linked, linked);
        }
    }
}

/// A geometry effect on a graph, or on a group around one, reshapes the unlinked masks of the graph's
/// copies of its designs with the copies, also where a copy has an effect of its own, and leaves
/// them unlinked. Other unlinked masks in the graph, and those of copies outside a graph, stay.
#[test]
fn a_graphs_geometry_effects_reshape_the_unlinked_masks_of_its_design_copies() {
    let transform = |params| Effect { id: "distort.transform".into(), params, visible: true };
    let effects = reshaping_effects().into_iter().chain([transform(serde_json::json!({"moveH": 30, "copies": 2}))]);
    for e in effects {
        for (in_graph, design, around, own) in [
            (true, true, false, false),
            (true, true, true, false),
            (true, true, false, true),
            (true, false, false, false),
            (false, true, false, false),
        ] {
            let mut copy = masked_by(white_square(1), masked_by(white_square(4), white_square(5), false), false);
            if own {
                copy.appearance.effects.push(transform(serde_json::json!({"moveH": 0, "moveV": 0, "rotate": 0})));
            }
            copy.extras_mut().graph_design_art = design;
            let mut graph = Node::group(NodeId(10), vec![Arc::new(copy), sq(2, 20.0, Color::BLACK)]);
            graph.extras_mut().graph = in_graph.then(Default::default);
            let mut n = if around { Node::group(NodeId(11), vec![Arc::new(graph)]) } else { graph };
            n.appearance.effects.push(e.clone());
            let art = evaluate_container(None, &n).unwrap();
            let what = format!("{} {}, graph: {in_graph}, design: {design}, around: {around}, own: {own}", e.id, e.params);
            let mut seen = 0;
            vectorcraft_doc::swatches::walk_with_masks(&art, &mut |n| {
                let Some(mask) = n.extras().mask.as_deref() else { return };
                seen += 1;
                assert!(!mask.linked, "{what}: the mask stays unlinked");
                let want = if in_graph && design { n.geometric_bounds() } else { white_square(4).geometric_bounds() };
                let (want, at) = (want.unwrap(), mask.art.geometric_bounds().unwrap());
                let off = (want.x0 - at.x0).abs() + (want.y0 - at.y0).abs() + (want.x1 - at.x1).abs() + (want.y1 - at.y1).abs();
                assert!(off < 1e-9, "{what}: the mask is at {at:?}, not {want:?}");
            });
            assert!(seen >= 2, "{what}: the masks are kept");
        }
    }
}

/// A Transform with Scale Strokes & Effects moves a member's mask with the member, including the
/// mask of a graph's design copy whose own effect reshapes the art inside the mask.
#[test]
fn a_groups_transform_with_scaled_strokes_moves_masks_of_members_with_their_own_effects() {
    for linked in [true, false] {
        let mut member = masked_by(white_square(1), white_square(4), linked);
        member.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveV": 5})));
        member.extras_mut().graph_design_art = !linked;
        let mut g = Node::group(NodeId(10), vec![Arc::new(member), sq(2, 20.0, Color::BLACK)]);
        g.extras_mut().graph = (!linked).then(Default::default);
        g.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 30, "strokes": true})));
        let art = evaluate_container(None, &g).unwrap();
        let member = &art.children().unwrap()[0];
        let mask = member.extras().mask.as_deref().unwrap();
        // The member's own effect leaves its mask where it is, linked or not, so each mask's stored
        // art takes the group's horizontal move only.
        assert_eq!(mask.art.geometric_bounds(), Some(Rect::new(30.0, 0.0, 40.0, 10.0)), "linked: {linked}");
        assert_eq!(mask.linked, linked);
    }
}

/// A Transform with Scale Strokes & Effects moves the linked mask of type in the group with the
/// type, whose outlines have its id.
#[test]
fn a_groups_transform_with_scaled_strokes_moves_the_linked_mask_of_type() {
    if skip_without_craft_fonts() {
        return;
    }
    let text = masked_by(type_h(), white_square(4), true);
    let mut g = Node::group(NodeId(10), vec![Arc::new(text), sq(1, 20.0, Color::BLACK)]);
    g.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 30, "strokes": true})));
    let art = evaluate_container(None, &g).unwrap();
    let outlines = &art.children().unwrap()[0];
    assert!(outlines.children().unwrap().iter().any(|c| c.id == outlines.id), "the outlines have the id of the type");
    let mask = outlines.extras().mask.as_deref().unwrap();
    assert_eq!(mask.art.geometric_bounds(), Some(Rect::new(30.0, 0.0, 40.0, 10.0)));
    assert!(mask.linked);
}

/// In generated art, whose objects share one id, only the unlinked masks of a graph's copies of its
/// designs take the effect with the linked ones. Every mask keeps its Link setting and every object
/// its id.
#[test]
fn masks_of_graph_designs_are_told_apart_in_art_that_shares_ids() {
    for e in reshaping_effects() {
        let mut copy = masked_by(white_square(0), white_square(0), false);
        copy.name = Some("design".into());
        copy.extras_mut().graph_design_art = true;
        let mut graph = Node::group(NodeId(0), vec![Arc::new(copy)]);
        graph.extras_mut().graph = Some(Default::default());
        let members = [graph, masked_by(white_square(0), white_square(0), true), masked_by(white_square(0), white_square(0), false)];
        let mut n = Node::group(NodeId(10), members.into_iter().map(Arc::new).collect());
        n.appearance.effects.push(e.clone());
        let art = evaluate_container(None, &n).unwrap();
        let [graph, linked, unlinked] = art.children().unwrap().as_slice() else { panic!("{}: three members", e.id) };
        let copy = &graph.children().unwrap()[0];
        assert_eq!(copy.name.as_deref(), Some("design"));
        for (n, link, moves) in [(copy, false, true), (linked, true, true), (unlinked, false, false)] {
            let mask = n.extras().mask.as_deref().unwrap();
            let still = white_square(0);
            assert_eq!((n.id, mask.art.id, mask.linked), (NodeId(0), NodeId(0), link), "{}", e.id);
            assert!(n.path_data() != still.path_data(), "{}: the object is reshaped", e.id);
            let want = if moves { n.path_data() } else { still.path_data() };
            assert!(mask.art.path_data() == want, "{}: linked {link}, moves {moves}", e.id);
        }
    }
}

/// The copies that a Repeat in the art of a design's mask draws have no ids. The unlinked masks of
/// its objects stay unlinked when a geometry effect or a projection evaluates it, and the linked
/// ones stay linked.
#[test]
fn unlinked_masks_in_a_repeat_in_a_designs_mask_stay_unlinked() {
    let graph = || {
        let mut source = [5, 7].map(|id| Arc::new(masked_by(white_square(id), white_square(id + 1), id == 7)));
        for (n, name) in source.iter_mut().zip(["unlinked", "linked"]) {
            Arc::make_mut(n).name = Some(name.into());
        }
        let mut grid = vectorcraft_doc::RepeatSpec::grid(source.to_vec(), 0.0, 0.0);
        if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
            (*rows, *cols) = (1, 2);
        }
        let repeat = Node::new(NodeId(4), NodeKind::Repeat(grid));
        let mut copy = masked_by(white_square(1), repeat, false);
        copy.extras_mut().graph_design_art = true;
        let mut graph = Node::group(NodeId(10), vec![Arc::new(copy), sq(2, 20.0, Color::BLACK)]);
        graph.extras_mut().graph = Some(Default::default());
        graph
    };
    let mut results: Vec<(String, Node)> = reshaping_effects()
        .into_iter()
        .map(|e| {
            let mut n = graph();
            n.appearance.effects.push(e.clone());
            (format!("{} {}", e.id, e.params), evaluate_container(None, &n).unwrap())
        })
        .collect();
    let mut projected = graph();
    let map = craft_geom::Homography::from_array([1.0, 0.0, 30.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]).unwrap();
    crate::reshape::project_leaves(&mut projected, &map, None);
    results.push(("projection".into(), projected));
    for (what, art) in results {
        let design = &art.children().unwrap()[0];
        let mask = design.extras().mask.as_deref().unwrap();
        assert!(!mask.linked, "{what}: the design's mask");
        let mut links = [vec![], vec![]];
        vectorcraft_doc::swatches::walk_with_masks(&mask.art, &mut |n| {
            assert_eq!(n.extras().design_mask_link, None, "{what}: no mark is left");
            let Some(m) = n.extras().mask.as_deref() else { return };
            match n.name.as_deref() {
                Some("unlinked") => links[0].push(m.linked),
                Some("linked") => links[1].push(m.linked),
                other => panic!("{what}: a mask on {other:?}"),
            }
        });
        assert_eq!(links, [vec![false; 2], vec![true; 2]], "{what}");
    }
}

/// The live art in the mask of a design is evaluated with the masks in it as they are, and the
/// result takes the effect or the projection with its unlinked masks: an envelope bends a square and
/// leaves the square's unlinked mask, and a placed document brings both.
#[test]
fn unlinked_masks_of_live_art_in_a_designs_mask_only_follow_the_graph() {
    use vectorcraft_doc::{EnvelopeKind, live};
    let masked = || {
        let mut n = masked_by(white_square(5), white_square(6), false);
        n.name = Some("masked".into());
        n
    };
    let warp = EnvelopeKind::Warp { style: "arc".into(), bend: 50.0, h: 0.0, v: 0.0, horizontal: true, version: live::WARP_NET };
    let envelope = NodeKind::Envelope {
        content: vec![Arc::new(masked())],
        kind: Box::new(warp),
        fidelity: 100.0,
        editing: false,
        options: Default::default(),
        frame: Box::new(craft_geom::Affine::IDENTITY),
    };
    let placed = vectorcraft_doc::PlacedDocument {
        link: vectorcraft_doc::LinkInfo::new("/art/design-mask.vectorcraft"),
        key: "design-mask-with-unlinked-mask".into(),
        bounding: false,
        page_box: Default::default(),
        width: 10.0,
        height: 10.0,
        xf: craft_geom::Affine::IDENTITY,
        placement: Default::default(),
    };
    let file = (Document::new(0.0, 0.0), Node::group(NodeId(0), vec![Arc::new(masked())]), Rect::new(0.0, 0.0, 10.0, 10.0));
    vectorcraft_doc::placed_document::prime(&placed, Default::default(), file);
    let moved = |n: &Node| {
        let b = n.geometric_bounds().unwrap();
        (b.x0 - 30.0).abs() + b.y0.abs() + (b.x1 - 40.0).abs() + (b.y1 - 10.0).abs() < 1e-9
    };
    for (what, kind, bends) in [("an envelope", envelope, true), ("a placed document", NodeKind::PlacedDocument(Box::new(placed)), false)] {
        let mut copy = masked_by(white_square(1), Node::group(NodeId(3), vec![Arc::new(Node::new(NodeId(4), kind))]), false);
        copy.extras_mut().graph_design_art = true;
        let mut graph = Node::group(NodeId(10), vec![Arc::new(copy), sq(2, 20.0, Color::BLACK)]);
        graph.extras_mut().graph = Some(Default::default());
        let mut projected = graph.clone();
        let map = craft_geom::Homography::from_array([1.0, 0.0, 30.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]).unwrap();
        crate::reshape::project_leaves(&mut projected, &map, None);
        graph.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 30})));
        for (how, art) in [("Transform", evaluate_container(None, &graph).unwrap()), ("projection", projected)] {
            let mut seen = 0;
            vectorcraft_doc::swatches::walk_with_masks(&art, &mut |n| {
                if n.name.as_deref() != Some("masked") {
                    return;
                }
                seen += 1;
                let mask = n.extras().mask.as_deref().unwrap();
                assert!(!mask.linked, "{what}, {how}");
                assert!(moved(&mask.art), "the mask in {what}, {how}: {:?}", mask.art.geometric_bounds());
                assert_eq!(!moved(n), bends, "the square in {what}, {how}: {:?}", n.geometric_bounds());
            });
            assert_eq!(seen, 1, "{what}, {how}");
        }
    }
}

/// The linked mask of an image and the unlinked one of a group can share their art, a graph with a
/// masked design copy. Only the image's mask follows a Transform effect; the other keeps the shared
/// art with its Link settings.
#[test]
fn a_mask_that_stays_keeps_the_art_it_shares_with_one_that_moves() {
    let graph = |id: u64| {
        let mut copy = masked_by(white_square(id + 1), white_square(id + 2), false);
        copy.extras_mut().graph_design_art = true;
        let mut graph = Node::group(NodeId(id), vec![Arc::new(copy)]);
        graph.extras_mut().graph = Some(Default::default());
        Arc::new(graph)
    };
    let shared = graph(20);
    let share = |mut n: Node, linked: bool| {
        let mut mask = vectorcraft_doc::OpacityMask::new(white_square(0), true);
        (mask.art, mask.linked) = (shared.clone(), linked);
        n.extras_mut().mask = Some(Box::new(mask));
        Arc::new(n)
    };
    let holder = Node::group(NodeId(3), vec![graph(30)]);
    let mut group = Node::group(NodeId(1), vec![share(image_node(2), true), share(holder, false)]);
    group.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 30})));
    let art = evaluate_container(None, &group).unwrap();
    let mask = |i: usize| &art.children().unwrap()[i].extras().mask.as_deref().unwrap().art;
    assert_eq!(mask(1), &shared, "the art of the mask that stays");
    let copy = &mask(0).children().unwrap()[0];
    let design = copy.extras().mask.as_deref().unwrap();
    assert!(!design.linked);
    let moved = Some(Rect::new(30.0, 0.0, 40.0, 10.0));
    assert_eq!((copy.geometric_bounds(), design.art.geometric_bounds()), (moved, moved), "the design's mask moves with the copy");
}

/// A projected image takes its linked mask along, with the unlinked masks of the design copies of a
/// graph in that mask's art.
#[test]
fn unlinked_masks_of_a_graph_in_a_projected_images_mask_follow_the_projection() {
    let mut copy = masked_by(white_square(1), white_square(4), false);
    copy.extras_mut().graph_design_art = true;
    let mut graph = Node::group(NodeId(10), vec![Arc::new(copy)]);
    graph.extras_mut().graph = Some(Default::default());
    let mut image = masked_by(image_node(2), graph, true);
    let map = craft_geom::Homography::from_array([1.0, 0.0, 30.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]).unwrap();
    crate::reshape::project_leaves(&mut image, &map, None);
    let mask = image.extras().mask.as_deref().unwrap();
    let copy = &mask.art.children().unwrap()[0];
    let design = copy.extras().mask.as_deref().unwrap();
    assert!(mask.linked && !design.linked, "the masks keep their Link settings");
    // The projection rounds in the last bits.
    for (what, n) in [("the copy", copy), ("the design's mask", &design.art)] {
        let b = n.geometric_bounds().unwrap();
        let off = (b.x0 - 30.0).abs() + b.y0.abs() + (b.x1 - 40.0).abs() + (b.y1 - 10.0).abs();
        assert!(off < 1e-9, "{what} moves with the image: {b:?}");
    }
}

/// Linking the masks of a graph's design copies and unlinking them again copies the objects that
/// hold those masks and the outlined art of the masks that move, and no other object.
#[test]
fn linking_design_masks_copies_only_the_objects_that_hold_them() {
    let parts = |id: u64| Node::group(NodeId(id), vec![Arc::new(white_square(id + 1)), Arc::new(white_square(id + 2))]);
    let mut copy = masked_by(parts(20), white_square(30), false);
    copy.extras_mut().graph_design_art = true;
    let mut graph = Node::group(NodeId(10), vec![Arc::new(copy), Arc::new(parts(40))]);
    graph.extras_mut().graph = Some(Default::default());
    let linked = masked_by(parts(50), parts(60), true);
    let still = masked_by(parts(70), masked_by(parts(80), parts(90), true), false);
    let source = Node::group(NodeId(1), vec![Arc::new(graph), Arc::new(linked), Arc::new(still)]);
    let mut shared = std::collections::HashSet::new();
    vectorcraft_doc::swatches::walk_with_masks(&source, &mut |n| {
        shared.insert(std::ptr::from_ref(n));
    });
    let mut art = source.clone();
    crate::reshape::linking_design_masks(&mut art, None, &Node::clone, |_| ());
    let mut copied = vec![];
    vectorcraft_doc::swatches::walk_with_masks(&art, &mut |n| {
        if !shared.contains(&std::ptr::from_ref(n)) {
            copied.push(n.id.0);
        }
    });
    copied.sort_unstable();
    assert_eq!(copied, [1, 10, 20, 30, 50, 60], "the objects that hold a mask that moves, and its art");
    assert_eq!(art, source, "every mask has its Link setting again");
}

/// Masked objects that share an id take a Transform effect's copies each by the art of its own mask,
/// in either order and through a second effect: as objects with ids of their own do. The masks are
/// linked ones, or the unlinked ones of a graph's design copies. Side by side, the objects are
/// copied whole with their masks. One in the other, they hold one path, which is copied in its
/// place, and each mask takes the copies on its own.
#[test]
fn masks_of_objects_that_share_an_id_are_copied_each_by_their_own_art() {
    let transform = |by: f64| effect("distort.transform", serde_json::json!({"moveH": by, "copies": 1, "strokes": true}));
    for (in_graph, flip, nested) in [false, true].into_iter().flat_map(|g| [(g, false, false), (g, true, false), (g, false, true), (g, true, true)]) {
        let what = format!("in a graph: {in_graph}, flipped: {flip}, nested: {nested}");
        let masks = |[first, second]: [u64; 2]| -> Vec<Node> {
            let mut art = [white_square(4), Node::group(NodeId(5), vec![Arc::new(white_square(6)), sq(7, 5.0, Color::WHITE)])];
            if flip {
                art.reverse();
            }
            let [a, b] = art;
            let member = |id: u64, child: Node, art: Node| {
                let mut n = masked_by(Node::group(NodeId(id), vec![Arc::new(child)]), art, !in_graph);
                n.extras_mut().graph_design_art = in_graph;
                n
            };
            let members = if nested {
                vec![Arc::new(member(first, member(second, white_square(1), b), a))]
            } else {
                vec![Arc::new(member(first, white_square(1), a)), Arc::new(member(second, white_square(1), b))]
            };
            let mut g = Node::group(NodeId(10), members);
            g.extras_mut().graph = in_graph.then(Default::default);
            g.appearance.effects.extend([transform(30.0), transform(100.0)]);
            let out = evaluate_container(None, &g).unwrap();
            let mut found = vec![];
            vectorcraft_doc::swatches::walk_with_masks(&out, &mut |n| {
                assert_eq!(n.extras().mask_copied_whole, None, "no mark is left, {what}");
                found.extend(n.extras().mask.as_deref().map(|m| (*m.art).clone()));
            });
            found
        };
        let apart = masks([2, 3]);
        // Copied whole, the two objects are there twice after the first effect and four times after
        // the second.
        assert_eq!(apart.len(), if nested { 2 } else { 8 }, "the masks of the result, {what}");
        assert_ne!(apart[0], apart[1], "{what}");
        if nested {
            // Each mask holds the squares of its art four times.
            for (mask, squares) in apart.iter().zip(if flip { [2, 1] } else { [1, 2] }) {
                let mut count = 0;
                vectorcraft_doc::swatches::walk_with_masks(mask, &mut |n| count += usize::from(n.path_data().is_some()));
                assert_eq!(count, 4 * squares, "the copies in a mask, {what}");
            }
        }
        for id in [0, 2] {
            assert!(masks([id, id]) == apart, "objects with id {id}, {what}");
        }
    }
}

/// Reshaping a graph does not copy the art of the other unlinked masks around it, which stay where
/// they are: the result shares it with the source.
#[test]
fn reshaping_a_graph_shares_the_art_of_masks_that_stay() {
    let mut copy = masked_by(white_square(1), white_square(4), false);
    copy.extras_mut().graph_design_art = true;
    let mut graph = Node::group(NodeId(10), vec![Arc::new(copy)]);
    graph.extras_mut().graph = Some(Default::default());
    let still = masked_by(white_square(2), white_square(5), false);
    let source = Node::group(NodeId(11), vec![Arc::new(graph), Arc::new(still)]);
    let mut art = source.clone();
    let map = craft_geom::Homography::from_array([1.0, 0.0, 30.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]).unwrap();
    crate::reshape::project_leaves(&mut art, &map, None);
    let mask = |n: &Node| n.children().unwrap()[1].extras().mask.as_deref().unwrap().art.clone();
    assert!(Arc::ptr_eq(&mask(&source), &mask(&art)), "the mask that stays is not copied");
    let copy = &art.children().unwrap()[0].children().unwrap()[0];
    let design = copy.extras().mask.as_deref().unwrap();
    assert!(!design.linked);
    assert_eq!(design.art.path_data(), copy.path_data(), "the design's mask moves with the copy");
    assert_ne!(copy.path_data(), white_square(1).path_data());
}

/// The mask of a group inside the group, the mask of a path in it, a mask inside that mask's art and
/// an inverted mask all take the outer group's effect with the paths they mask.
#[test]
fn a_groups_geometry_effects_reshape_nested_and_inverted_masks() {
    for e in reshaping_effects() {
        let innermost = masked_by(white_square(7), white_square(8), true);
        let path = masked_by(white_square(1), masked_by(white_square(6), innermost, true), true);
        let mut inner = masked_by(Node::group(NodeId(5), vec![Arc::new(path)]), white_square(4), true);
        if let Some(m) = inner.extras_if_any().and_then(|x| x.mask.as_mut()) {
            m.invert = true;
        }
        let mut g = Node::group(NodeId(10), vec![Arc::new(inner), sq(2, 20.0, Color::BLACK)]);
        g.appearance.effects.push(e.clone());
        let art = evaluate_container(None, &g).unwrap();
        let inner = &art.children().unwrap()[0];
        let path = &inner.children().unwrap()[0];
        let want = path.path_data().cloned();
        let mask_of = |n: &Node| n.extras().mask.as_deref().map(|m| (*m.art).clone()).unwrap();
        let (outer_mask, path_mask) = (mask_of(inner), mask_of(path));
        assert!(inner.extras().mask.as_deref().is_some_and(|m| m.invert));
        assert_eq!(outer_mask.path_data().cloned(), want, "{}: the inner group's inverted mask", e.id);
        assert_eq!(path_mask.path_data().cloned(), want, "{}: the path's mask", e.id);
        assert_eq!(mask_of(&path_mask).path_data().cloned(), want, "{}: the mask inside the mask's art", e.id);
        assert_eq!(mask_of(&mask_of(&path_mask)).path_data().cloned(), want, "{}: one level deeper", e.id);
    }
}

/// A Transform effect's copies of a path with a linked mask are objects of their own, each with the
/// mask moved with it; the original keeps its mask where it was.
#[test]
fn each_transform_copy_of_a_masked_member_carries_its_mask() {
    let member = masked_by(white_square(1), white_square(4), true);
    let mut g = Node::group(NodeId(10), vec![Arc::new(member)]);
    let params = serde_json::json!({"moveH": 30, "copies": 2});
    g.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
    let art = evaluate_container(None, &g).unwrap();
    let copies = art.children().unwrap()[0].children().expect("the object and its copies are objects of their own");
    assert_eq!(copies.len(), 3);
    for c in copies {
        let mask = c.extras().mask.as_deref().unwrap();
        assert_eq!(mask.art.geometric_bounds(), c.geometric_bounds());
    }
}

/// A Transform effect's copies of the paths of a member group give the group's linked mask the same
/// copies: the mask covers each copy.
#[test]
fn a_member_groups_mask_takes_the_transform_copies_of_its_paths() {
    let inner = masked_by(Node::group(NodeId(2), vec![Arc::new(white_square(1))]), white_square(4), true);
    let mut g = Node::group(NodeId(10), vec![Arc::new(inner)]);
    let params = serde_json::json!({"moveH": 30, "copies": 1});
    g.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
    let art = evaluate_container(None, &g).unwrap();
    let inner = &art.children().unwrap()[0];
    let want = inner.geometric_bounds();
    assert_eq!(want, Some(Rect::new(0.0, 0.0, 40.0, 10.0)), "the path and its copy");
    assert_eq!(inner.extras().mask.as_deref().unwrap().art.geometric_bounds(), want);
}

/// A mask's art of several objects takes Transform copies whole, as the art it masks does: each copy
/// of the mask's art is a group of its objects, so the copies do not interleave object by object.
#[test]
fn a_masks_art_of_several_objects_is_copied_whole() {
    let mask_art = Node::group(NodeId(3), vec![Arc::new(white_square(4)), sq(5, 5.0, Color::WHITE)]);
    let inner = masked_by(Node::group(NodeId(2), vec![Arc::new(white_square(1))]), mask_art, true);
    let mut g = Node::group(NodeId(10), vec![Arc::new(inner)]);
    let params = serde_json::json!({"moveH": 30, "copies": 1});
    g.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
    let art = evaluate_container(None, &g).unwrap();
    let mask = &art.children().unwrap()[0].extras().mask.as_deref().unwrap().art;
    let copies = mask.children().unwrap();
    assert_eq!(copies.len(), 2, "the mask's art and its copy");
    for c in copies {
        let ids: Vec<NodeId> = c.children().into_iter().flatten().map(|m| m.id).collect();
        assert_eq!(ids, [NodeId(4), NodeId(5)], "each copy holds the mask's objects");
    }
    assert_eq!(mask.geometric_bounds(), Some(Rect::new(0.0, 0.0, 45.0, 10.0)));
}

/// The linked mask of a mask's art that is copied whole takes the same Transform copies.
#[test]
fn the_mask_of_a_masks_art_copied_whole_takes_its_copies() {
    let parts = Node::group(NodeId(3), vec![Arc::new(white_square(4)), sq(5, 5.0, Color::WHITE)]);
    let mask_art = masked_by(parts, white_square(6), true);
    let inner = masked_by(Node::group(NodeId(2), vec![Arc::new(white_square(1))]), mask_art, true);
    let mut g = Node::group(NodeId(10), vec![Arc::new(inner)]);
    let params = serde_json::json!({"moveH": 30, "copies": 1});
    g.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
    let art = evaluate_container(None, &g).unwrap();
    let mask = &art.children().unwrap()[0].extras().mask.as_deref().unwrap().art;
    assert_eq!(mask.geometric_bounds(), Some(Rect::new(0.0, 0.0, 45.0, 10.0)), "the mask's art and its copy");
    let own = &mask.extras().mask.as_deref().expect("the mask's art keeps its own mask").art;
    assert_eq!(own.geometric_bounds(), Some(Rect::new(0.0, 0.0, 40.0, 10.0)), "its mask covers the copy too");
}

/// The mask of a mask's art copied whole stays in the budget while that art is copied: when the
/// budget has no room for that mask's copy, the art keeps its shape with its masks.
#[test]
fn the_mask_of_a_masks_art_copied_whole_counts_against_the_budget() {
    let transform = Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 30, "copies": 1}), visible: true };
    let parts = Node::group(NodeId(3), vec![Arc::new(white_square(4)), sq(5, 5.0, Color::WHITE)]);
    let mask_art = masked_by(parts, white_square(6), true);
    let inner = masked_by(Node::group(NodeId(2), vec![Arc::new(white_square(1))]), mask_art, true);
    let mut art = Node::group(NodeId(10), vec![Arc::new(inner)]);
    let one = crate::Budget::of(white_square(1).path_data().unwrap()).lines;
    // Room for the four squares and the copies of three of them, not for the copy of the fourth.
    let budget = crate::Budget { anchors: usize::MAX / 4, lines: 7 * one };
    crate::reshape::reshape_leaves_within(&mut art, &[&transform], budget, None);
    let inner = &art.children().unwrap()[0];
    let square = Some(Rect::new(0.0, 0.0, 10.0, 10.0));
    assert_eq!(inner.geometric_bounds(), square, "the path keeps its shape");
    let mask = &inner.extras().mask.as_deref().unwrap().art;
    assert_eq!(mask.geometric_bounds(), Some(Rect::new(0.0, 0.0, 15.0, 10.0)), "and so does its mask");
}

/// When a member group's linked mask can't take all the Transform copies its paths take (past the
/// budget), the art keeps its shape under the effect, so the mask still covers the paths.
#[test]
fn art_whose_mask_would_take_fewer_copies_keeps_its_shape() {
    let transform = Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 30, "copies": 1}), visible: true };
    let member = masked_by(Node::group(NodeId(2), vec![Arc::new(white_square(1))]), white_square(4), true);
    let mut art = Node::group(NodeId(10), vec![Arc::new(member)]);
    let one = crate::Budget::of(white_square(1).path_data().unwrap()).lines;
    // Room for the path, its mask and a copy of the path, not for a copy of the mask.
    let budget = crate::Budget { anchors: usize::MAX / 4, lines: 3 * one };
    crate::reshape::reshape_leaves_within(&mut art, &[&transform], budget, None);
    let member = &art.children().unwrap()[0];
    let square = Some(Rect::new(0.0, 0.0, 10.0, 10.0));
    assert_eq!(member.geometric_bounds(), square, "the path keeps its shape");
    assert_eq!(member.extras().mask.as_deref().unwrap().art.geometric_bounds(), square, "and so does its mask");
}

/// The same where the mask's art, copied whole, is a clip group whose clipping path holds a group that
/// clips by the overlap of members that do not overlap: its copies count although it shows nothing yet.
#[test]
fn art_whose_mask_of_members_apart_would_take_fewer_copies_keeps_its_shape() {
    let transform = Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 30, "copies": 1}), visible: true };
    let part = |id, x: f64| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default()));
    let mut overlap = Node::group(NodeId(5), vec![part(6, 0.0), part(7, 20.0)]);
    overlap.extras_mut().clip_intersect = true;
    let clip = Node::group(NodeId(9), vec![Arc::new(overlap)]);
    let clipped = Node::new(NodeId(4), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(white_square(8))], clip: true });
    let mask_art = Node::group(NodeId(3), vec![Arc::new(clipped)]);
    assert_eq!(mask_art.geometric_bounds(), None, "the members do not overlap");
    let member = masked_by(Node::group(NodeId(2), vec![Arc::new(white_square(1))]), mask_art.clone(), true);
    let mut art = Node::group(NodeId(10), vec![Arc::new(member)]);
    let one = crate::Budget::of(white_square(1).path_data().unwrap()).lines;
    // Room for the path, the three squares of its mask and a copy of the path, not for a copy of the mask.
    let budget = crate::Budget { anchors: usize::MAX / 4, lines: 7 * one };
    crate::reshape::reshape_leaves_within(&mut art, &[&transform], budget, None);
    let member = &art.children().unwrap()[0];
    assert_eq!(member.geometric_bounds(), Some(Rect::new(0.0, 0.0, 10.0, 10.0)), "the path keeps its shape");
    assert_eq!(*member.extras().mask.as_deref().unwrap().art, mask_art, "and so does its mask");
}

/// The copies of a path with a linked mask count the art of the mask each copy carries against the
/// budget: they stop where the masks would pass it.
#[test]
fn transform_copies_count_the_art_of_their_masks() {
    let transform = Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 30, "copies": 2}), visible: true };
    let member = masked_by(white_square(1), white_square(4), true);
    let mut art = Node::group(NodeId(10), vec![Arc::new(member)]);
    let one = crate::Budget::of(white_square(1).path_data().unwrap()).lines;
    // Room for the path, its mask and one copy of both, not for a second copy.
    let budget = crate::Budget { anchors: usize::MAX / 4, lines: 4 * one };
    crate::reshape::reshape_leaves_within(&mut art, &[&transform], budget, None);
    let copies = art.children().unwrap()[0].children().expect("the object and its copy are objects of their own");
    assert_eq!(copies.len(), 2);
    for c in copies {
        assert_eq!(c.extras().mask.as_deref().unwrap().art.geometric_bounds(), c.geometric_bounds());
    }
}

/// A Transform effect that scales strokes moves a group's paths as objects, their masks with them.
/// The mask of a member group, whose art holds a path with a mask of its own, moves with the group's
/// paths too.
#[test]
fn a_transform_that_moves_paths_as_objects_moves_a_member_groups_nested_mask() {
    let mask_art = masked_by(white_square(4), white_square(5), true);
    let inner = masked_by(Node::group(NodeId(2), vec![Arc::new(white_square(1))]), mask_art, true);
    let mut g = Node::group(NodeId(10), vec![Arc::new(inner), sq(3, 20.0, Color::BLACK)]);
    let params = serde_json::json!({"moveH": 30, "strokes": true});
    g.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
    let art = evaluate_container(None, &g).unwrap();
    let inner = &art.children().unwrap()[0];
    let want = inner.children().unwrap()[0].geometric_bounds();
    assert_eq!(want, Some(Rect::new(30.0, 0.0, 40.0, 10.0)));
    let mask = &inner.extras().mask.as_deref().unwrap().art;
    assert_eq!(mask.geometric_bounds(), want, "the group's mask");
    assert_eq!(mask.extras().mask.as_deref().unwrap().art.geometric_bounds(), want, "the mask inside its art");
}

/// A group's Transform effect moves an image member's linked opacity mask with the image, and its
/// copies' masks with the copies; an unlinked mask stays.
#[test]
fn a_groups_transform_moves_an_image_members_linked_mask() {
    for linked in [true, false] {
        for copies in [0, 2] {
            let im = vectorcraft_doc::ImageObject {
                key: "k".into(),
                width: 10,
                height: 10,
                xf: craft_geom::Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            let image = masked_by(Node::new(NodeId(1), NodeKind::Image(Box::new(im))), white_square(4), linked);
            let mut g = Node::group(NodeId(10), vec![Arc::new(image)]);
            let params = serde_json::json!({"moveH": 30, "copies": copies});
            g.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
            let art = evaluate_container(None, &g).unwrap();
            let first = &art.children().unwrap()[0];
            let images: Vec<&Node> = match first.children() {
                Some(ch) => ch.iter().map(|c| &**c).collect(),
                None => vec![first],
            };
            assert_eq!(images.len(), copies + 1);
            for im in images {
                let mask = im.extras().mask.as_deref().unwrap();
                let want = if linked { im.geometric_bounds() } else { Some(Rect::new(0.0, 0.0, 10.0, 10.0)) };
                assert_eq!(mask.art.geometric_bounds(), want, "linked {linked}, copies {copies}");
            }
        }
    }
}

/// When a path in a member's mask art would pass the effects' budget, the whole mask stays as it
/// was, rather than part of its art moving with the member, and the member keeps its shape with it.
#[test]
fn a_mask_whose_art_passes_the_budget_stays_whole() {
    // Bloat bends a path's sides into curves drawn with more lines the larger they are: many more
    // on the mask's large square.
    let bloat = Effect { id: "distort.puckerBloat".into(), params: serde_json::json!({"amount": 50}), visible: true };
    let large = Node::path(NodeId(5), shapes::rectangle(Rect::new(0.0, 0.0, 1000.0, 1000.0)), Appearance::default());
    let mask_art = Node::group(NodeId(3), vec![Arc::new(white_square(4)), Arc::new(large.clone())]);
    let member = masked_by(white_square(1), mask_art.clone(), true);
    let mut art = Node::group(NodeId(10), vec![Arc::new(member)]);
    // Room for the member and the mask's small square to take the effect, not for the large one.
    let bounds = art.geometric_bounds().unwrap();
    let ctx = crate::GeomContext { seed: 10, ..crate::GeomContext::of(&art) };
    let square = white_square(1).path_data().cloned().unwrap();
    let made = crate::Budget::of(&crate::apply_geometry_with(std::slice::from_ref(&bloat), &square, bounds, &ctx)).lines;
    let budget = crate::Budget { anchors: usize::MAX / 4, lines: 2 * made + crate::Budget::of(large.path_data().unwrap()).lines };
    let large_made = crate::Budget::of(&crate::apply_geometry_with(std::slice::from_ref(&bloat), large.path_data().unwrap(), bounds, &ctx)).lines;
    assert!(large_made > crate::Budget::of(large.path_data().unwrap()).lines, "the large square's curves cost more lines");
    crate::reshape::reshape_leaves_within(&mut art, &[&bloat], budget, None);
    let member = &art.children().unwrap()[0];
    assert_eq!(member.path_data(), Some(&square), "the member keeps its shape with its mask");
    assert_eq!(*member.extras().mask.as_deref().unwrap().art, mask_art, "the mask stays whole");
}

/// Live objects in a member's linked mask are evaluated before the group's geometry effects run
/// over the mask's art, so the mask still covers the member: a Repeat in it moves and bends with
/// the member.
#[test]
fn a_groups_effects_reshape_a_live_object_in_a_members_mask() {
    let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(white_square(5))], 0.0, 0.0);
    if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
        (*rows, *cols) = (1, 1);
    }
    let repeat = Node::new(NodeId(4), NodeKind::Repeat(grid));
    let drawn: Vec<Node> = crate::expand_live(None, &repeat);
    let leaf = |n: &Node| {
        let mut found = None;
        n.walk(&mut |c| found = found.take().or_else(|| c.path_data().cloned()));
        found
    };
    assert_eq!(drawn.iter().find_map(leaf), white_square(1).path_data().cloned(), "the Repeat draws one square over the member");
    for e in [reshaping_effects()[0].clone(), reshaping_effects()[4].clone()] {
        let member = masked_by(white_square(1), repeat.clone(), true);
        let mut g = Node::group(NodeId(10), vec![Arc::new(member), sq(2, 20.0, Color::BLACK)]);
        g.appearance.effects.push(e.clone());
        let art = evaluate_container(None, &g).unwrap();
        let member = &art.children().unwrap()[0];
        let mask = &member.extras().mask.as_deref().unwrap().art;
        assert!(member.path_data() != white_square(1).path_data(), "{}: the member is reshaped", e.id);
        assert_eq!(leaf(mask), member.path_data().cloned(), "{}: the mask's square takes the effect with it", e.id);
    }
}

/// Type in a member's linked mask is outlined before the group's Transform effect moves the mask's
/// art with the member.
#[test]
fn a_groups_transform_moves_type_in_a_members_mask() {
    if skip_without_craft_fonts() {
        return;
    }
    let member = masked_by(white_square(1), type_h(), true);
    let before = crate::reshape::outline_text(&type_h()).unwrap().geometric_bounds().unwrap();
    let mut g = Node::group(NodeId(10), vec![Arc::new(member)]);
    g.appearance.effects.push(reshaping_effects()[0].clone());
    let art = evaluate_container(None, &g).unwrap();
    let mask = &art.children().unwrap()[0].extras().mask.as_deref().unwrap().art;
    let mut text = false;
    mask.walk(&mut |c| text |= matches!(c.kind, NodeKind::Text(_)));
    assert!(!text, "the type is outlined");
    let after = mask.geometric_bounds().unwrap();
    assert!((after.x0 - before.x0 - 30.0).abs() < 0.5 && (after.y0 - before.y0).abs() < 0.5, "{before:?} -> {after:?}");
}

/// The linked mask of a compound path in a group, and of a path in a layer, takes the geometry
/// effects with the art it masks.
#[test]
fn a_compound_paths_and_a_layers_members_masks_take_the_effects() {
    let geometry = |n: &Node| crate::reshape::leaf_geometry(n).map(|(p, _)| p);
    for e in reshaping_effects() {
        let square = white_square(1);
        let compound = Node::new(NodeId(1), NodeKind::Compound { children: vec![Arc::new(square.clone())], rule: FillRule::NonZero });
        let compound = masked_by(compound, white_square(4), true);
        let mut g = Node::group(NodeId(10), vec![Arc::new(compound), sq(2, 20.0, Color::BLACK)]);
        g.appearance.effects.push(e.clone());
        let art = evaluate_container(None, &g).unwrap();
        let member = &art.children().unwrap()[0];
        assert!(geometry(member) != square.path_data().cloned(), "{}: the compound path is reshaped", e.id);
        assert_eq!(geometry(&member.extras().mask.as_deref().unwrap().art), geometry(member), "{}: compound path", e.id);

        let mut layer = Node::layer(NodeId(10), "Layer", vectorcraft_doc::LayerColor::Preset(0));
        if let Some(ch) = layer.children_mut() {
            ch.extend([Arc::new(masked_by(square.clone(), white_square(4), true)), sq(2, 20.0, Color::BLACK)]);
        }
        layer.appearance.effects.push(e.clone());
        let art = evaluate_container(None, &layer).unwrap();
        let member = &art.children().unwrap()[0];
        assert!(member.path_data() != square.path_data(), "{}: the layer's path is reshaped", e.id);
        assert_eq!(member.extras().mask.as_deref().unwrap().art.path_data(), member.path_data(), "{}: layer", e.id);
    }
}

/// A group's Transform effect moves a symbol instance member's linked mask with the instance.
#[test]
fn a_groups_transform_moves_a_symbol_instance_members_linked_mask() {
    let instance = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "s".into(), xf: craft_geom::Affine::IDENTITY });
    let mut g = Node::group(NodeId(10), vec![Arc::new(masked_by(instance, white_square(4), true)), sq(2, 20.0, Color::BLACK)]);
    g.appearance.effects.push(reshaping_effects()[0].clone());
    let art = evaluate_container(None, &g).unwrap();
    let instance = &art.children().unwrap()[0];
    let NodeKind::SymbolInstance { xf, .. } = &instance.kind else { panic!("an instance: {instance:?}") };
    assert!((xf.translation().x - 30.0).abs() < 1e-9, "the instance moves: {xf:?}");
    let mask = instance.extras().mask.as_deref().unwrap().art.geometric_bounds().unwrap();
    assert!((mask.x0 - 30.0).abs() < 1e-9 && (mask.x1 - 40.0).abs() < 1e-9, "its mask moves with it: {mask:?}");
}

/// With Scale Strokes & Effects on, a group's Transform effect scales the stroke of an image
/// member's linked mask as it scales that of a path member's mask.
#[test]
fn a_transform_with_scale_strokes_scales_the_masks_of_images_and_paths_alike() {
    let stroked =
        Node::path(NodeId(4), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(Paint::None, Paint::solid(Color::WHITE), 2.0));
    let im = vectorcraft_doc::ImageObject {
        key: "k".into(),
        width: 10,
        height: 10,
        xf: craft_geom::Affine::IDENTITY,
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let image = masked_by(Node::new(NodeId(1), NodeKind::Image(Box::new(im))), stroked.clone(), true);
    let path = masked_by(white_square(2), stroked, true);
    let mut g = Node::group(NodeId(10), vec![Arc::new(image), Arc::new(path)]);
    let params = serde_json::json!({"scaleH": 200, "scaleV": 200, "strokes": true});
    g.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
    let art = evaluate_container(None, &g).unwrap();
    let width = |n: &Node| n.extras().mask.as_deref().unwrap().art.appearance.stroke().map(|s| s.width);
    let ch = art.children().unwrap();
    assert_eq!(width(&ch[1]), Some(4.0), "the path's mask");
    assert_eq!(width(&ch[0]), width(&ch[1]), "the image's mask");
}

/// With Transform Objects off and Scale Strokes & Effects on, a group's Transform effect scales the
/// strokes of a member's linked mask as it scales the member's, and moves neither.
#[test]
fn a_transform_of_strokes_only_scales_a_members_mask_strokes() {
    let stroked = |id: u64| {
        Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(Paint::None, Paint::solid(Color::WHITE), 2.0))
    };
    let mut g = Node::group(NodeId(10), vec![Arc::new(masked_by(stroked(1), stroked(4), true))]);
    let params = serde_json::json!({"scaleH": 200, "scaleV": 200, "objects": false, "strokes": true});
    g.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
    let art = evaluate_container(None, &g).unwrap();
    let member = &art.children().unwrap()[0];
    let mask = &member.extras().mask.as_deref().unwrap().art;
    assert_eq!(member.appearance.stroke().map(|s| s.width), Some(4.0), "the member's stroke");
    assert_eq!(mask.appearance.stroke().map(|s| s.width), Some(4.0), "the mask's stroke");
    assert_eq!(mask.geometric_bounds(), member.geometric_bounds());
}

/// The art of a member group's mask is copied as it was before the first effect: a mask of one
/// path takes a second Transform effect's copies path by path, as the path it masks does, though
/// the first effect (with Scale Strokes & Effects) made it a group of copies.
#[test]
fn a_masks_art_is_copied_as_it_was_before_the_first_effect() {
    let inner = masked_by(Node::group(NodeId(2), vec![Arc::new(white_square(1))]), white_square(4), true);
    let mut g = Node::group(NodeId(10), vec![Arc::new(inner)]);
    for strokes in [true, false] {
        let params = serde_json::json!({"moveH": 30, "copies": 2, "strokes": strokes});
        g.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
    }
    let art = evaluate_container(None, &g).unwrap();
    let inner = &art.children().unwrap()[0];
    let mask = &inner.extras().mask.as_deref().unwrap().art;
    assert_eq!(mask.geometric_bounds(), inner.geometric_bounds());
    let kinds = |n: &Node| n.children().unwrap().iter().map(|c| std::mem::discriminant(&c.kind)).collect::<Vec<_>>();
    let paths = &inner.children().unwrap()[0];
    assert_eq!(kinds(paths).len(), 3, "the first effect's three paths");
    assert!(paths.children().unwrap().iter().all(|c| matches!(c.kind, NodeKind::Compound { .. })), "each with its copies");
    assert_eq!(kinds(mask), kinds(paths), "the mask's art takes the copies as the paths do");
}

/// A 10 × 10 image with id `id` at the origin.
fn image_node(id: u64) -> Node {
    let im = vectorcraft_doc::ImageObject {
        key: "k".into(),
        width: 10,
        height: 10,
        xf: craft_geom::Affine::IDENTITY,
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    Node::new(NodeId(id), NodeKind::Image(Box::new(im)))
}

/// A linked mask whose art is an image moves with the path it masks under a group's Transform
/// effect, and a member group's image mask takes the copies its paths take.
#[test]
fn a_groups_transform_moves_a_linked_mask_whose_art_is_an_image() {
    let mut g = Node::group(NodeId(10), vec![Arc::new(masked_by(white_square(1), image_node(4), true)), sq(2, 20.0, Color::BLACK)]);
    g.appearance.effects.push(reshaping_effects()[0].clone());
    let art = evaluate_container(None, &g).unwrap();
    let member = &art.children().unwrap()[0];
    assert_eq!(member.geometric_bounds(), Some(Rect::new(30.0, 0.0, 40.0, 10.0)));
    assert_eq!(member.extras().mask.as_deref().unwrap().art.geometric_bounds(), member.geometric_bounds());

    let inner = masked_by(Node::group(NodeId(2), vec![Arc::new(white_square(1))]), image_node(4), true);
    let mut g = Node::group(NodeId(10), vec![Arc::new(inner)]);
    let params = serde_json::json!({"moveH": 30, "copies": 2});
    g.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
    let art = evaluate_container(None, &g).unwrap();
    let inner = &art.children().unwrap()[0];
    assert_eq!(inner.geometric_bounds(), Some(Rect::new(0.0, 0.0, 70.0, 10.0)));
    let mask = &inner.extras().mask.as_deref().unwrap().art;
    assert_eq!(mask.geometric_bounds(), inner.geometric_bounds(), "the image and its copies");
}

/// An image in a linked mask's art takes no geometry effect but Transform, so under a Warp effect
/// the art keeps its shape with its mask.
#[test]
fn art_whose_mask_holds_an_image_keeps_its_shape_under_a_warp() {
    let member = masked_by(white_square(1), Node::group(NodeId(3), vec![Arc::new(image_node(4))]), true);
    let mut g = Node::group(NodeId(10), vec![Arc::new(member), sq(2, 20.0, Color::BLACK)]);
    g.appearance.effects.push(reshaping_effects()[4].clone());
    let art = evaluate_container(None, &g).unwrap();
    let member = &art.children().unwrap()[0];
    assert_eq!(member.path_data(), white_square(1).path_data(), "the path keeps its shape");
    assert_eq!(member.extras().mask.as_deref().unwrap().art.geometric_bounds(), Some(Rect::new(0.0, 0.0, 10.0, 10.0)));
}

/// A Warp effect bends an image's pixels but not the art of its linked mask, so art with such an
/// image keeps its shape under the warp, with the image and its mask.
#[test]
fn art_with_a_masked_image_keeps_its_shape_under_a_warp() {
    let image = masked_by(image_node(1), white_square(4), true);
    let mut g = Node::group(NodeId(10), vec![Arc::new(image.clone()), sq(2, 20.0, Color::BLACK)]);
    g.appearance.effects.push(reshaping_effects()[4].clone());
    let art = evaluate_container(None, &g).unwrap();
    let ch = art.children().unwrap();
    assert_eq!(*ch[0], image, "the image and its mask");
    assert_eq!(ch[1].path_data(), sq(2, 20.0, Color::BLACK).path_data(), "the path keeps its shape");
}

/// A symbol instance in perspective projects the linked masks of the objects in its art with them.
#[test]
fn perspective_projects_the_masks_in_a_symbols_art() {
    let art = Node::group(NodeId(20), vec![Arc::new(masked_by(white_square(21), white_square(22), true))]);
    let mut instance = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "s".into(), xf: craft_geom::Affine::IDENTITY });
    let mut at = vectorcraft_doc::PerspectiveAttachment::new("left", 0.0);
    at.projection = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.01, 0.0, 1.0]);
    instance.extras_mut().perspective = Some(Box::new(at));
    let out = crate::reshape::reshape(None, &instance, Some(&art)).unwrap();
    let mut masked = vec![];
    out.walk(&mut |c| masked.extend(c.extras().mask.as_deref().map(|m| (c.path_data().cloned(), m.art.path_data().cloned()))));
    let [(path, mask)] = masked.as_slice() else { panic!("one masked path: {masked:?}") };
    assert!(path != &white_square(21).path_data().cloned(), "the path is projected");
    assert_eq!(mask, path, "and so is its mask");
}

/// The images in the art of a symbol instance drawn through a projection have their corners where
/// the projection takes them, beside a path, in a group and in the art of a linked mask, and an
/// image's own linked mask is projected with it.
#[test]
fn a_projection_puts_the_corners_of_the_images_in_a_symbols_art_where_it_takes_them() {
    let masked = masked_by(white_square(22), image_node(23), true);
    let art = Node::group(NodeId(20), vec![Arc::new(image_node(21)), Arc::new(Node::group(NodeId(24), vec![Arc::new(masked)]))]);
    // An image with a linked mask of its own, whose path has a linked mask too.
    let inner = masked_by(white_square(32), white_square(33), true);
    let own = Node::group(NodeId(30), vec![Arc::new(masked_by(image_node(31), inner, true))]);
    let at = vectorcraft_doc::PerspectiveAttachment { projection: Some([1.0, 0.2, 3.0, 0.1, 1.0, 2.0, 0.01, 0.02, 1.0]), ..Default::default() };
    let h = at.homography().unwrap();
    let mut instance = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "t".into(), xf: craft_geom::Affine::IDENTITY });
    instance.extras_mut().perspective = Some(Box::new(at.clone()));
    let out = crate::reshape::reshape(None, &instance, Some(&own)).unwrap();
    let mut masks = vec![];
    out.walk(&mut |c| masks.extend(c.image_corners().and(c.extras().mask.as_deref()).map(|m| m.art.clone())));
    let [mask] = masks.as_slice() else { panic!("one masked image: {out:?}") };
    assert!(mask.path_data() != white_square(32).path_data(), "the image's mask is projected");
    let inner = mask.extras().mask.as_deref().map(|m| m.art.path_data().cloned());
    assert_eq!(inner, Some(mask.path_data().cloned()), "and so is the mask on that mask's path");
    let mut instance = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "s".into(), xf: craft_geom::Affine::IDENTITY });
    instance.extras_mut().perspective = Some(Box::new(at));
    let out = crate::reshape::reshape(None, &instance, Some(&art)).unwrap();
    let want = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)].map(|(x, y)| h.apply(craft_geom::Point::new(x, y)).unwrap());
    let mut images = vec![];
    out.walk(&mut |c| {
        images.extend(c.image_corners());
        images.extend(c.extras().mask.as_deref().and_then(|m| m.art.image_corners()));
    });
    assert_eq!(images.len(), 2, "{out:?}");
    for q in images {
        for (got, want) in q.iter().zip(want) {
            assert!(got.distance(want) < 1e-9, "{q:?} against {want:?}");
        }
    }
}

/// A group with `effect` holding `n` vertical then `n` horizontal bars, 2 wide on a 4-unit
/// pitch, each crossing every bar of the other direction: n² crossings.
fn crossing_bars(n: usize, effect: &str) -> Node {
    let len = 4.0 * n as f64;
    let paint = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let mut children = vec![];
    for i in 0..n {
        let at = 4.0 * i as f64;
        children.push(Arc::new(Node::path(NodeId(100 + i as u64), shapes::rectangle(Rect::new(at, 0.0, at + 2.0, len)), paint.clone())));
    }
    for i in 0..n {
        let at = 4.0 * i as f64;
        let id = NodeId(100 + (n + i) as u64);
        children.push(Arc::new(Node::path(id, shapes::rectangle(Rect::new(0.0, at, len, at + 2.0)), paint.clone())));
    }
    let mut g = Node::group(NodeId(10), children);
    g.appearance.effects.push(Effect { id: effect.into(), params: serde_json::json!({}), visible: true });
    g
}

#[test]
fn pathfinder_past_its_budget_draws_the_source_art() {
    // n² crossings past the cap: no evaluation (#3591), the source art as it is.
    for n in [130, 800] {
        let g = crossing_bars(n, "pathfinder.divide");
        let out = pathfinder_children(None, &g, None).unwrap();
        assert_eq!(out.len(), 2 * n, "{n} x {n} bars");
        let ids: Vec<NodeId> = out.iter().map(|c| c.id).collect();
        let src: Vec<NodeId> = g.children().unwrap().iter().map(|c| c.id).collect();
        assert_eq!(ids, src, "{n} x {n} bars");
        assert!(out.iter().zip(g.children().unwrap()).all(|(a, b)| a.path_data() == b.path_data()));
    }
}

/// Baking a Pathfinder or Trap effect past its budget would drop it, so an evaluation that requires
/// whole effects fails there, and only there.
#[test]
fn an_effect_on_a_group_past_its_budget_is_incomplete() {
    for effect in ["pathfinder.divide", crate::trap::TRAP] {
        let evaluate = |n: usize| crate::try_whole_effects(|| pathfinder_children(None, &crossing_bars(n, effect), None).is_some());
        assert_eq!(evaluate(130), Err(crate::IncompleteEffect), "{effect}");
        assert_eq!(evaluate(4), Ok(true), "{effect}");
    }
    let mut shape = crossing_bars(130, "pathfinder.divide");
    shape.extras_mut().compound_shape = true;
    assert_eq!(crate::try_whole_effects(|| pathfinder_children(None, &shape, None).is_some()), Err(crate::IncompleteEffect), "compound shape");
}

/// The back square, 0 to 10, less the front one, 5 to 15, as a nested group with a live Subtract
/// effect: it draws 0 to 5.
fn nested_subtract() -> Node {
    let g = Node::group(NodeId(11), vec![sq(1, 0.0, Color::rgb(1.0, 0.0, 0.0)), sq(2, 5.0, Color::rgb(0.0, 0.0, 1.0))]);
    with_effect(g, effect("pathfinder.subtract", serde_json::json!({})))
}

/// A square from `x` to `x + 10` whose only fill has effect `e`.
fn sq_with_fill_effect(id: u64, x: f64, e: Effect) -> Arc<Node> {
    let mut n = (*sq(id, x, Color::rgb(0.0, 0.0, 1.0))).clone();
    n.appearance.items.first_mut().unwrap().effects_mut().push(e);
    Arc::new(n)
}

/// The total area and the bounds of what the Pathfinder effect `op` over `members` leaves.
fn combined(members: Vec<Arc<Node>>, op: &str) -> (f64, Option<Rect>) {
    let g = with_effect(Node::group(NodeId(10), members), effect(op, serde_json::json!({})));
    let out = pathfinder_children(None, &g, None).unwrap();
    (out.iter().map(|n| area(n)).sum(), out.iter().filter_map(|n| n.geometric_bounds()).reduce(|a, b| a.union(b)))
}

/// A group with a Pathfinder effect takes part in the operation around it as the shapes its own
/// effect leaves, at any depth of plain groups.
#[test]
fn a_nested_pathfinder_effect_applies_before_the_one_around_it() {
    let third = || sq(3, 3.0, Color::BLACK);
    for (op, want) in [("pathfinder.add", 130.0), ("pathfinder.subtract", 30.0), ("pathfinder.intersect", 20.0), ("pathfinder.exclude", 110.0)] {
        for inner in [nested_subtract(), Node::group(NodeId(12), vec![Arc::new(nested_subtract())])] {
            let (got, _) = combined(vec![Arc::new(inner), third()], op);
            assert!((got - want).abs() < 0.01, "{op}: {got}, not {want}");
        }
    }
}

/// A clip group's own Pathfinder effect does nothing: its clipping path and the art it clips take
/// part whole in the operation around it.
#[test]
fn a_nested_clip_groups_own_pathfinder_effect_does_nothing() {
    let mut nested = nested_subtract();
    nested.kind = NodeKind::Group { children: nested.children().unwrap().clone(), clip: true };
    assert!(!has_pathfinder(&nested));
    let (got, _) = combined(vec![Arc::new(nested), sq(3, 3.0, Color::BLACK)], "pathfinder.add");
    // 0 to 15. Its Subtract would leave 0 to 5, which makes 130 with the square from 3 to 13.
    assert!((got - 150.0).abs() < 0.01, "{got}");
}

/// The fill of a clip group whose clipping type has a stroke is on the clip group inside once that type is
/// outlined. It stays there when the effects of the group run for a 3D effect around it.
#[test]
fn a_clip_group_with_stroked_type_keeps_its_fill_in_a_solid() {
    let mut text = type_h();
    let NodeKind::Text(t) = &mut text.kind else { panic!("text fixture") };
    for r in &mut t.runs {
        (r.style.stroke, r.style.stroke_width) = (Paint::solid(Color::BLACK), 2.0);
    }
    let mut clip = Node::new(NodeId(5), NodeKind::Group { children: vec![Arc::new(text), Arc::new(square_at_100())], clip: true });
    clip.appearance = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0).into();
    clip.appearance.effects.push(moved_by_1());
    crate::reshape::paint_type_clip(None, &mut clip);
    assert_eq!(clip.appearance.items.len(), 0, "the clip group inside has the fill");

    let art = evaluate_for_solid(None, &clip).unwrap();
    let inner = crate::reshape::painted_clip_inner(&art).expect("the stroke is art beside the clip");
    let painted: Vec<_> = inner.appearance.items.iter().map(|i| (i.is_fill(), i.paint().clone())).filter(|(_, p)| !p.is_none()).collect();
    assert_eq!((painted, art.appearance.items.len()), (vec![(true, Paint::solid(Color::WHITE))], 0));
}

/// For a 3D effect around it, each copy that a Transform effect makes of a group with a shadow has the
/// placed gradient of the group at its own place, also after an effect that runs on the copies.
#[test]
fn the_copies_of_a_group_in_a_solid_carry_their_own_placed_gradients() {
    use vectorcraft_color::GradientGeom;
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let ramp = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    let geom = GradientGeom { start: (100.0, 120.0).into(), end: (140.0, 120.0).into(), aspect: 1.0, focal: None };
    let paint = Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..ramp }));
    let starts = |later: Option<Effect>| {
        let mut group = Node::group(NodeId(5), vec![Arc::new(square_at_100())]);
        group.appearance = Appearance::basic(paint.clone(), Paint::None, 0.0).into();
        group.appearance.effects = vec![
            effect("path.offsetPath", serde_json::json!({"offset": 2})),
            effect("stylize.dropShadow", serde_json::json!({})),
            effect("distort.transform", serde_json::json!({"moveH": 200, "copies": 2})),
        ];
        group.appearance.effects.extend(later);
        let _solid = SolidShapes::enter();
        let art = evaluate_for_solid(None, &group).unwrap();
        let mut starts = vec![];
        for copy in art.children().unwrap() {
            assert_eq!(copy.appearance.items.len(), 2, "the fill and stroke of the group");
            let Paint::Gradient(g) = copy.appearance.fill_paint() else { panic!("a gradient fill") };
            starts.push(g.geom.unwrap().start.x.round());
        }
        starts.sort_by(f64::total_cmp);
        starts
    };
    assert_eq!(starts(None), [100.0, 300.0, 500.0]);
    let moved = effect("distort.transform", serde_json::json!({"moveH": 30}));
    assert_eq!(starts(Some(moved)), [130.0, 330.0, 530.0]);
}

/// A clip group whose clipping type has a stroke becomes a plain group of the clip and the stroke
/// when its geometry effects are evaluated: its own Pathfinder effect does not run there either.
#[test]
fn a_nested_clip_group_with_stroked_type_does_not_run_its_pathfinder_effect() {
    let nested = |subtract: bool| {
        let mut text = type_h();
        let NodeKind::Text(t) = &mut text.kind else { panic!("text fixture") };
        for r in &mut t.runs {
            (r.style.stroke, r.style.stroke_width) = (Paint::solid(Color::BLACK), 2.0);
        }
        let art = Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)), black());
        let mut clip = Node::new(NodeId(5), NodeKind::Group { children: vec![Arc::new(text), Arc::new(art)], clip: true });
        clip.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 20})));
        if subtract {
            clip.appearance.effects.push(effect("pathfinder.subtract", serde_json::json!({})));
        }
        clip
    };
    let mut painted = nested(true);
    crate::reshape::paint_type_clip(None, &mut painted);
    assert!(crate::reshape::painted_clip_inner(&painted).is_some(), "the stroke is art beside the clip");
    assert!(!has_pathfinder(&painted));
    for subtract in [false, true] {
        // The whole rectangle, which holds the letter and its stroke. The Subtract would leave less.
        let (got, _) = combined(vec![Arc::new(nested(subtract))], "pathfinder.add");
        assert!((got - 20_000.0).abs() < 0.5, "subtract {subtract}: {got}");
    }
}

#[test]
fn clipping_type_with_fill_and_stroke_keeps_one_image_slice() {
    let mut text = type_h();
    let NodeKind::Text(t) = &mut text.kind else { panic!("text fixture") };
    for r in &mut t.runs {
        (r.style.stroke, r.style.stroke_width) = (Paint::solid(Color::BLACK), 2.0);
    }
    let slice = SliceOptions { kind: SliceKind::Image, alt: "A blue letter H".into(), ..Default::default() };
    text.extras_mut().slice = Some(Box::new(slice.clone()));
    let art = Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)), black());
    let mut clip = Node::new(NodeId(5), NodeKind::Group { children: vec![Arc::new(text), Arc::new(art)], clip: true });

    crate::reshape::paint_type_clip(None, &mut clip);

    let inner = crate::reshape::painted_clip_inner(&clip).expect("the stroke is art beside the clip");
    let fill = &inner.children().unwrap()[1];
    let stroke = &clip.children().unwrap()[1];
    assert_eq!(fill.extras().slice.as_deref(), Some(&slice));
    assert!(stroke.extras().slice.is_none());
    let mut slices = 0;
    clip.walk(&mut |node| slices += usize::from(node.extras().slice.is_some()));
    assert_eq!(slices, 1);
}

/// Past the limits of a live Pathfinder, the members of a nested group with an effect take part
/// with their own shapes.
#[test]
fn a_nested_pathfinder_effect_past_its_limits_takes_part_as_its_members() {
    let within = member_leaves(None, &crossing_bars(4, "pathfinder.subtract"), None);
    // The back bar, 2 by 16, less the four bars that cross it.
    let left: f64 = within.iter().map(area).sum();
    assert!((left - 16.0).abs() < 0.01, "{left}");
    let bars = crossing_bars(130, "pathfinder.subtract");
    let past = member_leaves(None, &bars, None);
    assert_eq!(past.len(), 260);
    assert!(past.iter().zip(bars.children().unwrap()).all(|(a, b)| a.path_data() == b.path_data()));
}

/// The nested operation runs before the geometry effects of its group: the effect moves what the
/// operation leaves.
#[test]
fn a_nested_pathfinder_effect_applies_before_its_groups_geometry_effects() {
    let moved = with_effect(nested_subtract(), effect("distort.transform", serde_json::json!({"moveH": 20})));
    let (got, bounds) = combined(vec![Arc::new(moved), sq(3, 40.0, Color::BLACK)], "pathfinder.add");
    let b = bounds.unwrap();
    assert!((got - 150.0).abs() < 0.01, "{got}");
    assert!((b.x0 - 20.0).abs() < 0.01 && (b.x1 - 50.0).abs() < 0.01, "{b:?}");
}

/// A nested operation that leaves nothing takes part as a shape without area: what intersects it is
/// empty, cutting it away leaves the back object whole, and cutting from it leaves nothing.
#[test]
fn a_nested_pathfinder_effect_that_leaves_nothing_takes_part_without_area() {
    let nothing = || {
        let cover = Node::path(NodeId(2), shapes::rectangle(Rect::new(-5.0, -5.0, 20.0, 20.0)), black());
        let g = Node::group(NodeId(11), vec![sq(1, 0.0, Color::BLACK), Arc::new(cover)]);
        Arc::new(with_effect(g, effect("pathfinder.subtract", serde_json::json!({}))))
    };
    let square = || sq(3, 0.0, Color::BLACK);
    for (members, op, want) in [
        (vec![square(), nothing()], "pathfinder.intersect", 0.0),
        (vec![nothing(), square()], "pathfinder.subtract", 0.0),
        (vec![square(), nothing()], "pathfinder.minusBack", 0.0),
        (vec![square(), nothing()], "pathfinder.subtract", 100.0),
        (vec![square(), nothing()], "pathfinder.add", 100.0),
        // The front member crops the others.
        (vec![square(), sq(4, 0.0, Color::BLACK), nothing()], "pathfinder.crop", 0.0),
        (vec![square(), Arc::new(Node::group(NodeId(12), vec![sq(4, 0.0, Color::BLACK), nothing()]))], "pathfinder.crop", 0.0),
        (vec![square(), nothing(), sq(4, 0.0, Color::BLACK)], "pathfinder.crop", 100.0),
    ] {
        let (got, _) = combined(members, op);
        assert!((got - want).abs() < 0.01, "{op}: {got}, not {want}");
    }
    assert!(member_leaves(None, &nothing(), None).is_empty());
}

/// A symbol instance whose symbol holds an operation that leaves nothing takes part as a shape
/// without area, with or without a geometry effect of its own or of a group around it.
#[test]
fn an_instance_of_an_operation_that_leaves_nothing_takes_part_without_area() {
    let moved = |n: Node| Arc::new(with_effect(n, effect("distort.transform", serde_json::json!({"moveH": 5}))));
    let instance = || Node::new(NodeId(11), NodeKind::SymbolInstance { symbol: "Symbol".into(), xf: craft_geom::Affine::IDENTITY });
    let hook: OutlineHook = &|n| {
        matches!(n.kind, NodeKind::SymbolInstance { .. }).then(|| {
            let g = Node::group(NodeId(12), vec![sq(1, 0.0, Color::BLACK), sq(2, 20.0, Color::BLACK)]);
            Node::group(NodeId(13), vec![Arc::new(with_effect(g, effect("pathfinder.intersect", serde_json::json!({}))))])
        })
    };
    for (case, member) in [
        ("plain", Arc::new(instance())),
        ("moved", moved(instance())),
        ("in a moved group", moved(Node::group(NodeId(14), vec![Arc::new(instance())]))),
    ] {
        let g = Node::group(NodeId(10), vec![sq(3, 0.0, Color::BLACK), member]);
        let out = pathfinder_children(None, &with_effect(g, effect("pathfinder.intersect", serde_json::json!({}))), Some(hook)).unwrap();
        assert!(out.is_empty(), "{case}: {out:?}");
    }
}

/// A nested Shaper group with a Pathfinder effect takes part as what it draws: all its faces, and
/// not the original shapes it keeps as its first member.
#[test]
fn a_nested_shaper_groups_original_shapes_take_no_part_in_its_operation() {
    // The original shapes cover 0 to 15, and the one face it draws covers 0 to 10.
    let group = |faces: Vec<Arc<Node>>| {
        let mut originals = Node::group(NodeId(12), vec![sq(1, 0.0, Color::BLACK), sq(2, 5.0, Color::BLACK)]);
        originals.opacity = 0.0;
        let mut g = Node::group(NodeId(11), std::iter::once(Arc::new(originals)).chain(faces).collect());
        g.extras_mut().shaper = Some(Box::default());
        Arc::new(with_effect(g, effect("pathfinder.add", serde_json::json!({}))))
    };
    let shaper = || group(vec![sq(3, 0.0, Color::BLACK)]);
    // One without a face draws nothing.
    let erased = || group(vec![]);
    for (members, op, want) in [
        (vec![erased(), sq(4, 0.0, Color::BLACK)], "pathfinder.intersect", 100.0),
        (vec![erased(), sq(4, 0.0, Color::BLACK)], "pathfinder.subtract", 100.0),
        (vec![sq(4, 0.0, Color::BLACK), erased()], "pathfinder.minusBack", 100.0),
        (vec![shaper(), sq(4, 40.0, Color::BLACK)], "pathfinder.add", 200.0),
        (vec![shaper(), sq(4, 12.0, Color::BLACK)], "pathfinder.intersect", 0.0),
        (vec![sq(4, 12.0, Color::BLACK), shaper()], "pathfinder.subtract", 100.0),
        (vec![sq(4, 5.0, Color::BLACK), shaper()], "pathfinder.subtract", 50.0),
    ] {
        let (got, _) = combined(members, op);
        assert!((got - want).abs() < 0.01, "{op}: {got}, not {want}");
    }
}

/// A Shaper group with `effects` that keeps original shapes from 0 to 15 and draws one face from 0
/// to 10.
fn shaper_group(effects: Vec<Effect>) -> Node {
    let mut originals = Node::group(NodeId(12), vec![sq(1, 0.0, Color::BLACK), sq(2, 5.0, Color::BLACK)]);
    originals.opacity = 0.0;
    let mut g = Node::group(NodeId(11), vec![Arc::new(originals), sq(3, 0.0, Color::BLACK)]);
    g.extras_mut().shaper = Some(Box::default());
    effects.into_iter().fold(g, with_effect)
}

/// A nested Shaper group without a Pathfinder effect takes part as its face too, and a geometry
/// effect of its own works about the face.
#[test]
fn a_nested_shaper_group_without_an_operation_takes_part_as_its_face() {
    for (x, op, want) in [(12.0, "pathfinder.intersect", 0.0), (5.0, "pathfinder.intersect", 50.0), (40.0, "pathfinder.add", 200.0)] {
        for nested in [shaper_group(vec![]), Node::group(NodeId(13), vec![Arc::new(shaper_group(vec![]))])] {
            let (got, _) = combined(vec![Arc::new(nested), sq(4, x, Color::BLACK)], op);
            assert!((got - want).abs() < 0.01, "{op} at {x}: {got}, not {want}");
        }
    }
    // Half the width about the middle of the face.
    let halved = shaper_group(vec![effect("distort.transform", serde_json::json!({"scaleH": 50}))]);
    let (got, bounds) = combined(vec![Arc::new(halved)], "pathfinder.add");
    let b = bounds.unwrap();
    assert!((got - 50.0).abs() < 0.01, "{got}");
    assert!((b.x0 - 2.5).abs() < 0.01 && (b.x1 - 7.5).abs() < 0.01, "{b:?}");
}

/// A Pathfinder effect on a Shaper group itself combines its faces. The art it leaves is no Shaper
/// group, whose first member is not drawn, also with a fill of the group's own below the contents.
#[test]
fn a_shaper_groups_own_pathfinder_effect_leaves_out_its_original_shapes() {
    let g = shaper_group(vec![effect("pathfinder.add", serde_json::json!({}))]);
    let made = pathfinder_children(None, &g, None).unwrap();
    let total: f64 = made.iter().map(|n| area(n)).sum();
    assert!((total - 100.0).abs() < 0.01, "{total}");
    let mut filled = g.clone();
    filled.appearance.items = black().items;
    let below = filled.appearance.items.len();
    filled.appearance.set_contents_at(below);
    for (case, g, pieces) in [("plain", g, 1), ("filled", filled, 2)] {
        let art = evaluate_container(None, &g).unwrap();
        assert!(art.extras().shaper.is_none(), "{case}");
        assert_eq!(art.children().unwrap().len(), pieces, "{case}");
        let b = art.geometric_bounds().unwrap();
        assert!(b.x0.abs() < 0.01 && (b.x1 - 10.0).abs() < 0.01, "{case}: {b:?}");
    }
}

/// Art made from a Shaper group whose first member is drawn is no Shaper group: the copies of a
/// Transform effect, the group's own fill below its contents and the pieces of a 3D effect. A
/// Pathfinder effect around it, or listed after the 3D effect, then takes all of it.
#[test]
fn the_art_of_a_shaper_group_keeps_its_first_piece() {
    let copies = || shaper_group(vec![effect("distort.transform", serde_json::json!({"moveH": 20, "copies": 1}))]);
    let mut filled = shaper_group(vec![effect("distort.transform", serde_json::json!({"moveH": 5}))]);
    filled.appearance.items = black().items;
    let below = filled.appearance.items.len();
    filled.appearance.set_contents_at(below);
    // The left and right ends of the paths each draws, the lowest first: the face and its copy, and
    // the fill, which paints both original shapes and the face, below the face.
    for (case, g, want) in
        [("copies", copies(), vec![(0.0, 10.0), (20.0, 30.0)]), ("filled", filled, vec![(5.0, 15.0), (10.0, 20.0), (5.0, 15.0), (5.0, 15.0)])]
    {
        let art = evaluate_container(None, &g).unwrap();
        assert!(art.extras().shaper.is_none(), "{case}");
        let mut ends = vec![];
        art.walk(&mut |c| ends.extend(c.path_data().and_then(PathData::bounds).map(|b| (b.x0, b.x1))));
        let same = ends.len() == want.len() && ends.iter().zip(want).all(|(e, w)| (e.0 - w.0).abs() < 0.01 && (e.1 - w.1).abs() < 0.01);
        assert!(same, "{case}: {ends:?}");
    }
    let (got, bounds) = combined(vec![Arc::new(copies())], "pathfinder.add");
    let b = bounds.unwrap();
    assert!((got - 200.0).abs() < 0.01, "{got}");
    assert!(b.x0.abs() < 0.01 && (b.x1 - 30.0).abs() < 0.01, "{b:?}");
    for id in ["threeD.extrude", "threeD.revolve"] {
        let g = shaper_group(vec![effect(id, serde_json::json!({})), effect("pathfinder.add", serde_json::json!({}))]);
        let art = crate::solids::solid_art(&g).or_else(|| crate::revolve::revolve_art(&g)).unwrap();
        assert!(art.extras().shaper.is_none(), "{id}");
        // The original shapes make no solid, also inside another group.
        for g in [g.clone(), Node::group(NodeId(13), vec![Arc::new(g)])] {
            assert_eq!(crate::solids::members(&g, "").unwrap().len(), 1, "{id}");
        }
    }
}

/// A nested Pathfinder group without visible geometry takes no part in the operation around it.
#[test]
fn a_nested_pathfinder_group_without_visible_geometry_takes_no_part() {
    let mut hidden = sq(1, 0.0, Color::BLACK);
    Arc::make_mut(&mut hidden).visible = false;
    let mut hidden_group = Node::group(NodeId(12), vec![sq(1, 0.0, Color::BLACK)]);
    hidden_group.visible = false;
    let empty = Arc::new(Node::path(NodeId(2), PathData::default(), black()));
    for members in [vec![], vec![hidden.clone()], vec![Arc::new(hidden_group)], vec![empty.clone()], vec![empty, hidden]] {
        let inner = with_effect(Node::group(NodeId(11), members), effect("pathfinder.subtract", serde_json::json!({})));
        let outer = Node::group(NodeId(13), vec![Arc::new(inner.clone())]);
        let moved = with_effect(outer, effect("distort.transform", serde_json::json!({"moveH": 20})));
        for nested in [inner, moved] {
            let (got, _) = combined(vec![sq(3, 0.0, Color::BLACK), Arc::new(nested)], "pathfinder.intersect");
            assert!((got - 100.0).abs() < 0.01, "{got}");
        }
    }
}

/// A nested Pathfinder group containing only a guide takes no part in the surrounding operation.
#[test]
fn a_nested_pathfinder_group_with_only_a_guide_takes_no_part() {
    let mut guide = sq(1, 0.0, Color::BLACK);
    if let NodeKind::Path { guide, .. } = &mut Arc::make_mut(&mut guide).kind {
        *guide = true;
    }
    let inner = with_effect(Node::group(NodeId(11), vec![guide]), effect("pathfinder.subtract", serde_json::json!({})));
    let (got, _) = combined(vec![sq(3, 0.0, Color::BLACK), Arc::new(inner)], "pathfinder.intersect");
    assert!((got - 100.0).abs() < 0.01, "{got}");
}

/// Members without path operands do not make a nested Pathfinder operation participate.
#[test]
fn a_nested_pathfinder_group_without_path_operands_takes_no_part() {
    let symbol = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "Symbol".into(), xf: craft_geom::Affine::IDENTITY });
    for member in [image_node(1), type_h(), symbol] {
        let inner = with_effect(Node::group(NodeId(11), vec![Arc::new(member)]), effect("pathfinder.subtract", serde_json::json!({})));
        let (got, _) = combined(vec![sq(3, 0.0, Color::BLACK), Arc::new(inner)], "pathfinder.intersect");
        assert!((got - 100.0).abs() < 0.01, "{got}");
    }
}

/// A missing symbol supplies no operand to a nested Pathfinder operation.
#[test]
fn a_nested_pathfinder_group_with_a_missing_symbol_takes_no_part() {
    let symbol = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "Missing".into(), xf: craft_geom::Affine::IDENTITY });
    let inner = with_effect(Node::group(NodeId(11), vec![Arc::new(symbol)]), effect("pathfinder.subtract", serde_json::json!({})));
    let outer = Node::group(NodeId(12), vec![sq(3, 0.0, Color::BLACK), Arc::new(inner)]);
    let outer = with_effect(outer, effect("pathfinder.intersect", serde_json::json!({})));
    let hook: OutlineHook = &|_| None;
    let out = pathfinder_children(None, &outer, Some(hook)).unwrap();
    let got: f64 = out.iter().map(|n| area(n)).sum();
    assert!((got - 100.0).abs() < 0.01, "{got}");
}

/// Checking an empty operation's source geometry shares its symbol art budget and stops after the budget is exceeded.
#[test]
fn an_empty_nested_pathfinder_operation_checks_geometry_within_its_symbol_budget() {
    let symbols = (1..=3)
        .map(|id| Arc::new(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "Symbol".into(), xf: craft_geom::Affine::IDENTITY })))
        .collect();
    let inner = with_effect(Node::group(NodeId(11), symbols), effect("pathfinder.add", serde_json::json!({})));
    // The operation and the geometry check each call the hook for the three symbols, and both stop at the
    // first refused charge. The members of a refused operation are gathered once more, which stops there too.
    for (left, expected_calls, spent) in [(0, 2, true), (1, 4, true), (2, 6, true), (3, 4, true), (4, 5, true), (6, 6, false)] {
        let nodes = SymbolNodes::default();
        nodes.restart_with(left);
        let calls = std::cell::Cell::new(0);
        let hook = |n: &Node| {
            if !matches!(n.kind, NodeKind::SymbolInstance { .. }) {
                return None;
            }
            calls.set(calls.get() + 1);
            Some(Node::path(NodeId(4), PathData::default(), black()))
        };
        let mut out = vec![];
        leaves(None, &inner, Some(&hook), &nodes, &mut out);
        assert_eq!(calls.get(), expected_calls, "budget: {left}");
        assert_eq!(nodes.spent(), spent, "budget: {left}");
        // The shapes of the operation alone are incomplete too when only the geometry check passes the budget.
        let nodes = SymbolNodes::default();
        nodes.restart_with(left);
        let shapes = crate::try_whole_effects(|| member_leaves_in(None, &inner, Some(&hook), &nodes).len());
        assert_eq!(shapes, if spent { Err(crate::IncompleteEffect) } else { Ok(0) }, "whole effects, budget: {left}");
    }
}

/// Reshaping a group whose nested operation removes its visible geometry preserves its participation without area.
#[test]
fn a_reshaped_group_with_an_empty_nested_operation_takes_part_without_area() {
    let inner = Node::group(NodeId(11), vec![sq(1, 0.0, Color::BLACK), sq(2, 20.0, Color::BLACK)]);
    let inner = with_effect(inner, effect("pathfinder.intersect", serde_json::json!({})));
    let outer = Node::group(NodeId(12), vec![Arc::new(Node::group(NodeId(13), vec![Arc::new(inner)]))]);
    let moved = with_effect(outer, effect("distort.transform", serde_json::json!({"moveH": 20})));
    assert_eq!(combined(vec![sq(3, 0.0, Color::BLACK), Arc::new(moved)], "pathfinder.intersect"), (0.0, None));
}

/// A group with an Intertwine takes part without area where the same group of the plain members does:
/// when its effect leaves nothing of them, and when a nested operation on a member leaves nothing. An
/// Intertwine without geometry takes no part.
#[test]
fn an_intertwine_that_effects_leave_nothing_of_takes_part_without_area() {
    let intertwine = |members: Vec<Arc<Node>>| Arc::new(Node::new(NodeId(32), NodeKind::Intertwine { children: members }));
    let group = |member: Arc<Node>, e: Effect| Arc::new(with_effect(Node::group(NodeId(33), vec![member]), e));
    let inset = || effect("path.offsetPath", serde_json::json!({"offset": -10}));
    let moved = || effect("distort.transform", serde_json::json!({"moveH": 20}));
    let nested = Node::group(NodeId(11), vec![sq(1, 0.0, Color::BLACK), sq(2, 20.0, Color::BLACK)]);
    let nested = Arc::new(with_effect(nested, effect("pathfinder.intersect", serde_json::json!({}))));
    let point_free = Arc::new(Node::path(NodeId(1), PathData::default(), black()));
    for (what, member, want) in [
        ("inset", group(Arc::new(raised_squares()), inset()), 0.0),
        ("a nested operation", group(intertwine(vec![nested]), moved()), 0.0),
        ("no geometry", group(intertwine(vec![point_free]), inset()), 100.0),
    ] {
        let (got, _) = combined(vec![sq(3, 0.0, Color::BLACK), member], "pathfinder.intersect");
        assert!((got - want).abs() < 0.01, "{what}: {got}, not {want}");
    }
}

/// The marked copy of a raised member alone is no geometry for a nested operation: the group takes no
/// part. Without its mark, the copy is a clip group whose shapes take part.
#[test]
fn a_nested_operation_on_a_marked_copy_alone_takes_no_part() {
    for (marked, want) in [(true, 100.0), (false, 0.0)] {
        let members = vec![sq(1, 20.0, Color::BLACK), sq(2, 20.0, Color::BLACK)];
        let mut copy = Node::new(NodeId(0), NodeKind::Group { children: members, clip: true });
        copy.extras_mut().raised_copy = marked;
        let nested = Node::group(NodeId(11), vec![Arc::new(copy)]);
        let nested = with_effect(nested, effect("pathfinder.subtract", serde_json::json!({})));
        let (got, _) = combined(vec![sq(3, 0.0, Color::BLACK), Arc::new(nested)], "pathfinder.intersect");
        assert!((got - want).abs() < 0.01, "marked {marked}: {got}, not {want}");
    }
}

/// So is one that holds an operation, in a group with a geometry effect: the group takes no part, although
/// the operation in the copy has geometry. Without its mark, the shapes of the copy take part.
#[test]
fn an_operation_in_a_marked_copy_gives_a_group_with_an_effect_no_part() {
    for (marked, want) in [(true, 100.0), (false, 0.0)] {
        let nested = Node::group(NodeId(11), vec![sq(1, 20.0, Color::BLACK), sq(2, 40.0, Color::BLACK)]);
        let nested = with_effect(nested, effect("pathfinder.intersect", serde_json::json!({})));
        let mut copy = Node::new(NodeId(0), NodeKind::Group { children: vec![sq(4, 20.0, Color::BLACK), Arc::new(nested)], clip: true });
        copy.extras_mut().raised_copy = marked;
        let moved = effect("distort.transform", serde_json::json!({"moveH": 20}));
        let group = with_effect(Node::group(NodeId(12), vec![Arc::new(copy)]), moved);
        let (got, _) = combined(vec![sq(3, 0.0, Color::BLACK), Arc::new(group)], "pathfinder.intersect");
        assert!((got - want).abs() < 0.01, "marked {marked}: {got}, not {want}");
    }
}

/// A Pathfinder effect of a live object's own does nothing to its art in an operation around it, alone
/// and beside a geometry effect: a blend of five 100 square pt squares takes part as all of them.
#[test]
fn a_live_objects_own_pathfinder_effect_leaves_its_art_whole_in_an_operation() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec};
    for moved in [false, true] {
        let children = vec![sq(1, 0.0, Color::BLACK), sq(2, 40.0, Color::BLACK), sq(3, 80.0, Color::BLACK)];
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
        let mut blend = with_effect(Node::new(NodeId(5), NodeKind::Blend { children, spec }), effect("pathfinder.subtract", serde_json::json!({})));
        if moved {
            blend = with_effect(blend, effect("distort.transform", serde_json::json!({"moveH": 5})));
        }
        let (got, _) = combined(vec![sq(4, 200.0, Color::BLACK), Arc::new(blend)], "pathfinder.add");
        assert!((got - 600.0).abs() < 0.1, "moved {moved}: {got}");
    }
}

/// A path whose fill an inward Offset Path effect removes before a Transform effect with Scale
/// Strokes & Effects takes part without area too, in a group with an effect.
#[test]
fn a_fill_emptied_before_its_transform_takes_part_without_area() {
    let moved = |strokes: bool| effect("distort.transform", serde_json::json!({"moveH": 1, "strokes": strokes}));
    let intersected = |offset: f64| {
        let mut n = sq_with_fill_effect(2, 0.0, effect("path.offsetPath", serde_json::json!({"offset": offset})));
        Arc::make_mut(&mut n).appearance.items[0].effects_mut().push(moved(true));
        let group = with_effect(Node::group(NodeId(12), vec![n]), moved(false));
        combined(vec![sq(3, 0.0, Color::BLACK), Arc::new(group)], "pathfinder.intersect")
    };
    // The offset of -1 leaves 1 to 9, moved by 2: 3 to 10 of the square in x and 1 to 9 in y.
    let (area, _) = intersected(-1.0);
    assert!((area - 56.0).abs() < 0.01, "{area}");
    assert_eq!(intersected(-100.0), (0.0, None));
}

/// The geometry effects of a member's only fill reshape it before the operation, once: the result
/// doesn't keep them.
#[test]
fn a_members_fill_effect_reshapes_it_before_the_operation() {
    let moved = |by: f64| effect("distort.transform", serde_json::json!({"moveH": by}));
    // In front, the fill draws 0 to 10, over the back square.
    let front = combined(vec![sq(1, 5.0, Color::BLACK), sq_with_fill_effect(2, 20.0, moved(-20.0))], "pathfinder.subtract");
    assert!((front.0 - 50.0).abs() < 0.01, "{front:?}");
    // At the back, it draws 20 to 30, and the front square covers 25 to 35.
    let members = vec![sq_with_fill_effect(1, 0.0, moved(20.0)), sq(2, 25.0, Color::BLACK)];
    let g = with_effect(Node::group(NodeId(10), members), effect("pathfinder.subtract", serde_json::json!({})));
    let out = pathfinder_children(None, &g, None).unwrap();
    let [one] = out.as_slice() else { panic!("one shape: {out:?}") };
    let b = one.geometric_bounds().unwrap();
    assert!((b.x0 - 20.0).abs() < 0.01 && (b.x1 - 25.0).abs() < 0.01, "{b:?}");
    assert!(!one.appearance.items.is_empty());
    for i in one.appearance.items.iter() {
        assert!(i.effects().is_empty(), "the effect applies once");
    }
}

/// A fill and a stroke with the same geometry effects draw one shape, which takes part. When their
/// effects differ, the member's own path does, and the result keeps them.
#[test]
fn a_members_paints_reshape_it_when_their_effects_agree() {
    let moved = effect("distort.transform", serde_json::json!({"moveH": 20}));
    let member = |stroke_effect: bool| {
        let mut n = (*sq(1, 0.0, Color::BLACK)).clone();
        n.appearance = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::BLACK), 1.0).into();
        for i in n.appearance.items.iter_mut().filter(|i| i.is_fill() || stroke_effect) {
            i.effects_mut().push(moved.clone());
        }
        n
    };
    for (stroke_effect, x0, kept) in [(true, 20.0, 0), (false, 0.0, 1)] {
        let g = with_effect(Node::group(NodeId(10), vec![Arc::new(member(stroke_effect))]), effect("pathfinder.add", serde_json::json!({})));
        let out = pathfinder_children(None, &g, None).unwrap();
        let [one] = out.as_slice() else { panic!("one shape: {out:?}") };
        let b = one.geometric_bounds().unwrap();
        assert!((b.x0 - x0).abs() < 0.01 && (b.x1 - x0 - 10.0).abs() < 0.01, "same effects {stroke_effect}: {b:?}");
        assert_eq!(one.appearance.items.iter().map(|i| i.effects().len()).sum::<usize>(), kept, "same effects {stroke_effect}");
    }
}

/// A stroke of no weight that draws through a Rasterize on white counts among a member's fills and
/// strokes: the effect it shares with a fill reshapes the member once and leaves both, and one that
/// only the fill has stays on the fill.
#[test]
fn a_weightless_stroke_that_draws_reshapes_a_member_with_its_fill() {
    let white = effect("rasterize", serde_json::json!({"background": "white"}));
    for (shared, x0, kept) in [(true, -10.0, 0), (false, 0.0, 1)] {
        let mut n = (*sq(1, 0.0, Color::BLACK)).clone();
        n.appearance = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::BLACK), 0.0).into();
        n.appearance.fill_mut().unwrap().effects = vec![offset_10()];
        n.appearance.stroke_mut().unwrap().effects = shared.then(offset_10).into_iter().chain([white.clone()]).collect();
        let g = with_effect(Node::group(NodeId(10), vec![Arc::new(n)]), effect("pathfinder.add", serde_json::json!({})));
        let out = pathfinder_children(None, &g, None).unwrap();
        let [one] = out.as_slice() else { panic!("one shape: {out:?}") };
        let b = one.geometric_bounds().unwrap();
        assert!((b.x0 - x0).abs() < 0.01 && (b.x1 - (10.0 - x0)).abs() < 0.01, "shared {shared}: {b:?}");
        let ids: Vec<&str> = one.appearance.items.iter().flat_map(|i| i.effects().iter().map(|e| e.id.as_str())).collect();
        assert_eq!(ids.iter().filter(|id| **id == "path.offsetPath").count(), kept, "shared {shared}: {ids:?}");
        assert_eq!(ids.iter().filter(|id| **id == "rasterize").count(), 1, "shared {shared}: {ids:?}");
    }
}

/// A stroke of no weight draws when the effects that count, taken in their order, leave pixels: a
/// Create Clipping Mask clips an image without an outline to nothing, only the last 16 Rasterize
/// effects are drawn, and an SVG filter must be able to draw on clear input.
#[test]
fn a_stroke_of_no_weight_draws_when_its_effects_in_order_leave_pixels() {
    let image = |background: &str, mask: bool| effect("rasterize", serde_json::json!({"background": background, "clippingMask": mask}));
    let filter = |xml: &str| effect(crate::SVG_FILTER, serde_json::json!({"xml": xml}));
    let flood = r#"<filter id="f"><feFlood flood-color="red"/></filter>"#;
    let offset = r#"<filter id="f"><feOffset dx="4"/></filter>"#;
    let white_under = |count: usize| -> Vec<Effect> {
        std::iter::once(image("white", false)).chain(std::iter::repeat_n(image("transparent", false), count)).collect()
    };
    let mut moved_under = white_under(16);
    moved_under.insert(1, effect("distort.transform", serde_json::json!({"moveH": 20})));
    let cases = [
        ("a white image that a Transform effect places under 16 clear ones", moved_under, true),
        ("a white image", vec![image("white", false)], true),
        ("a clear image", vec![image("transparent", false)], false),
        ("a flood filter", vec![filter(flood)], true),
        ("an offset filter", vec![filter(offset)], false),
        ("an unreadable filter", vec![filter("no filter")], false),
        ("a masked white image and an unreadable filter", vec![image("white", true), filter("no filter")], false),
        ("a white image under 15 clear ones", white_under(15), true),
        ("a white image under 16 clear ones", white_under(16), false),
        ("a white image under 16 clear ones and an unreadable filter", white_under(16).into_iter().chain([filter("no filter")]).collect(), false),
    ];
    for (what, effects, drawn) in cases {
        let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.0);
        ap.stroke_mut().unwrap().effects = effects;
        assert_eq!(ap.items.iter().any(draws), drawn, "{what}");
        let mut g = Node::group(NodeId(10), vec![sq(1, 0.0, Color::BLACK)]);
        g.appearance = ap.into();
        let art = evaluate_container(None, &g);
        assert_eq!(art.map(|art| art.children().unwrap().len()), drawn.then_some(2), "{what}: the member and the row over it");
    }
}

/// A group's fill at 50% paints its two shapes as one layer, also with an SVG filter on it. With a
/// Rasterize on white, each shape keeps the opacity for the paint under its own white image.
#[test]
fn a_groups_faded_fill_is_one_layer_unless_it_has_a_white_background() {
    let filter = serde_json::json!({"xml": r#"<filter id="f"><feOffset dx="0" dy="0"/></filter>"#});
    let white = serde_json::json!({"background": "white"});
    let cases = [("a filter", effect(crate::SVG_FILTER, filter), 0.5, 1.0), ("a white image", effect("rasterize", white), 1.0, 0.5)];
    for (what, fx, layer, each) in cases {
        let mut g = Node::group(NodeId(10), vec![sq(1, 0.0, Color::BLACK), sq(2, 5.0, Color::BLACK)]);
        let fill = FillLayer { opacity: 0.5, effects: vec![fx], ..FillLayer::new(Paint::solid(Color::WHITE)) };
        g.appearance.items.push(AppearanceItem::Fill(fill));
        let art = evaluate_container(None, &g).unwrap();
        let row = art.children().unwrap().last().unwrap();
        assert_eq!(row.opacity, layer, "{what}");
        let [a, b] = row.children().unwrap().as_slice() else { panic!("{what}: two shapes: {row:?}") };
        for shape in [a, b] {
            assert_eq!(shape.appearance.items[0].opacity(), each, "{what}");
        }
    }
}

/// Two strokes of different weights with Outline Stroke draw two shapes, so each keeps its effect.
#[test]
fn strokes_that_one_effect_shapes_differently_keep_it() {
    let mut n = (*sq(1, 0.0, Color::BLACK)).clone();
    let strokes = [4.0, 1.0].map(|w| AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), w)));
    n.appearance = Appearance { items: strokes.into(), ..Default::default() }.into();
    for i in n.appearance.items.iter_mut() {
        i.effects_mut().push(effect("path.outlineStroke", serde_json::json!({})));
    }
    let g = with_effect(Node::group(NodeId(10), vec![Arc::new(n)]), effect("pathfinder.add", serde_json::json!({})));
    let out = pathfinder_children(None, &g, None).unwrap();
    let [one] = out.as_slice() else { panic!("one shape: {out:?}") };
    assert!((area(one) - 100.0).abs() < 0.01);
    assert!(!one.appearance.items.is_empty());
    for i in one.appearance.items.iter() {
        assert_eq!(i.effects().len(), 1);
    }
}

/// Outline Stroke on a fill needs the object's stroke when the fill's Transform requires separate art.
#[test]
fn a_fill_that_outlines_the_objects_stroke_keeps_its_effects() {
    let mut n = (*sq(1, 0.0, Color::BLACK)).clone();
    n.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 4.0).into();
    let item = n.appearance.items.iter_mut().find(|i| i.is_fill()).unwrap();
    item.effects_mut().push(effect("path.outlineStroke", serde_json::json!({})));
    item.effects_mut().push(effect("distort.transform", serde_json::json!({"moveH": 20, "strokes": true})));
    let item = n.appearance.items.iter().find(|i| i.is_fill()).unwrap();
    let (path, rule) = geometry(&n).unwrap();
    let ctx = crate::GeomContext::of(&n);
    assert!(shaped_item(None, item, (&path, rule), &ctx).is_none());
}

/// A group's Outline Stroke takes the 4 pt width of a member's stroke for its fill also when the
/// fill has an effect of its own, which moves it 20 pt: the 10 pt square fills 18..32. The same goes
/// for a member of a group in it, and for the region of a path that clips.
#[test]
fn a_groups_outline_stroke_takes_the_stroke_beside_a_fill_with_its_own_effect() {
    fn fills(n: &Node, out: &mut Vec<Rect>) {
        // The outline of a square is a ring, a compound path.
        if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
            out.extend(n.geometric_bounds().filter(|_| n.appearance.items.iter().any(|i| i.is_fill())));
            return;
        }
        n.children().into_iter().flatten().for_each(|c| fills(c, out));
    }
    let outline = || effect("path.outlineStroke", serde_json::json!({}));
    let member = |params: serde_json::Value| {
        let mut n = (*sq(1, 0.0, Color::BLACK)).clone();
        n.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 4.0).into();
        let fill = n.appearance.items.iter_mut().find(|i| i.is_fill()).unwrap();
        fill.effects_mut().push(effect("distort.transform", params));
        n
    };
    let grouped = |id: u64, n: Node| Node::group(NodeId(id), vec![Arc::new(n)]);
    for (what, art) in [
        ("moved", member(serde_json::json!({"moveH": 20}))),
        ("moved with its strokes and patterns", member(serde_json::json!({"moveH": 20, "strokes": true, "patterns": true}))),
        ("in a group", grouped(11, member(serde_json::json!({"moveH": 20})))),
        (
            "in a group with an effect",
            with_effect(grouped(11, member(serde_json::json!({"moveH": 10}))), effect("distort.transform", serde_json::json!({"moveH": 10}))),
        ),
    ] {
        let drawn = evaluate_container(None, &with_effect(grouped(10, art), outline())).unwrap();
        let mut found = vec![];
        fills(&drawn, &mut found);
        let [fill] = found.as_slice() else { panic!("{what}: one fill: {found:?}") };
        assert!((fill.x0 - 18.0).abs() < 0.01 && (fill.x1 - 32.0).abs() < 0.01, "{what}: {fill:?}");
    }

    // After a Transform effect that copies a shadow with the group.
    let shadow = effect("stylize.dropShadow", serde_json::json!({"x": 0, "y": 5, "blur": 0}));
    let mut copied = with_effect(grouped(10, member(serde_json::json!({"moveH": 20}))), shadow);
    copied.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveV": 100, "copies": 1})));
    copied.appearance.effects.push(outline());
    let mut found = vec![];
    fills(&evaluate_container(None, &copied).unwrap(), &mut found);
    assert_eq!(found.len(), 2, "copied: {found:?}");
    assert!(found.iter().all(|f| (f.x0 - 18.0).abs() < 0.01 && (f.x1 - 32.0).abs() < 0.01), "copied: {found:?}");

    // In the art of a symbol instance with the effect.
    let doc = doc_with_symbols(vec![("s", member(serde_json::json!({"moveH": 20})))]);
    let drawn = drawn_group(&doc, vec![with_effect(instance_of(6, "s"), outline())], effect("distort.transform", serde_json::json!({"moveV": 5})));
    let mut found = vec![];
    fills(&drawn, &mut found);
    let [fill] = found.as_slice() else { panic!("instance: one fill: {found:?}") };
    assert!((fill.x0 - 18.0).abs() < 0.01 && (fill.x1 - 32.0).abs() < 0.01, "instance: {fill:?}");

    // As a shape of a Pathfinder operation, where the outline of the stroke is a shape as well.
    let operand = with_effect(grouped(11, member(serde_json::json!({"moveH": 20}))), outline());
    let united = Node::group(NodeId(10), vec![Arc::new(operand), sq(2, 0.0, Color::BLACK)]);
    let shapes = pathfinder_children(None, &with_effect(united, effect("pathfinder.add", serde_json::json!({}))), None).unwrap();
    let x1 = shapes.iter().filter_map(|n| n.geometric_bounds()).map(|b| b.x1).fold(f64::MIN, f64::max);
    assert!((x1 - 32.0).abs() < 0.01, "operand: {x1}");

    // The region of a clipping path is that of its fill and of its stroke, which stays in place. A
    // Transform effect of the path that scales it 200 % with its stroke makes the square 20 pt wide,
    // its fill's move 40 pt and the stroke 8 pt, clipping or not. The fill is painted once, below
    // the clipped art.
    let scale = effect("distort.transform", serde_json::json!({"scaleH": 200, "scaleV": 200, "strokes": true}));
    for (scaled, x0, x1) in [(false, -2.0, 32.0), (true, -9.0, 59.0)] {
        let mut path = member(serde_json::json!({"moveH": 20}));
        if scaled {
            path = with_effect(path, scale.clone());
        }
        let mut found = vec![];
        fills(&evaluate_container(None, &with_effect(grouped(10, path.clone()), outline())).unwrap(), &mut found);
        let [fill] = found.as_slice() else { panic!("scaled {scaled}: one fill: {found:?}") };
        assert!((fill.x1 - x1).abs() < 0.01, "not clipping, scaled {scaled}: {fill:?}");
        path.set_clipping_path(true);
        let mut clipped = with_effect(Node::group(NodeId(10), vec![Arc::new(path), sq(2, 0.0, Color::BLACK)]), outline());
        clipped.set_clips(true);
        let drawn = evaluate_container(None, &clipped).unwrap();
        let clip = &drawn.children().unwrap()[0];
        let b = craft_geom::Shape::bounding_box(&crate::clip_outline(clip).unwrap().0);
        assert!((b.x0 - x0).abs() < 0.01 && (b.x1 - x1).abs() < 0.01, "clipping path, scaled {scaled}: {b:?}");
        let mut found = vec![];
        fills(&clip.clip_paint().stroke.expect("the stroke paints"), &mut found);
        assert!(found.is_empty(), "the fill paints above the art too, scaled {scaled}: {found:?}");
    }

    // Where the path stood is no part of the region once its fill and stroke both moved away.
    let mut path = member(serde_json::json!({"moveH": 20, "strokes": true}));
    for i in path.appearance.items.iter_mut().filter(|i| !i.is_fill()) {
        i.effects_mut().push(effect("distort.transform", serde_json::json!({"moveH": 20})));
    }
    let mut path = with_effect(path, scale);
    path.set_clipping_path(true);
    let mut clipped = with_effect(Node::group(NodeId(10), vec![Arc::new(path), sq(2, 0.0, Color::BLACK)]), outline());
    clipped.set_clips(true);
    let drawn = evaluate_container(None, &clipped).unwrap();
    let b = craft_geom::Shape::bounding_box(&crate::clip_outline(&drawn.children().unwrap()[0]).unwrap().0);
    assert!((b.x0 - 31.0).abs() < 0.01 && (b.x1 - 59.0).abs() < 0.01, "moved with its stroke: {b:?}");
}

/// A member that an inset of its fill, of its own or of a group around it shrinks to nothing takes
/// part as a shape without area. A path without points takes no part, in a group or not.
#[test]
fn a_member_its_effect_shrinks_to_nothing_takes_part_without_area() {
    let inset = || effect("path.offsetPath", serde_json::json!({"offset": -10}));
    let square = || sq(2, 0.0, Color::BLACK);
    let empty = || Node::path(NodeId(1), PathData::default(), black());
    let gone = [
        sq_with_fill_effect(1, 0.0, inset()),
        Arc::new(with_effect((*sq(1, 0.0, Color::BLACK)).clone(), inset())),
        Arc::new(with_effect(Node::group(NodeId(11), vec![sq(1, 0.0, Color::BLACK)]), inset())),
    ];
    for (k, gone) in gone.iter().enumerate() {
        for (members, op, want) in [
            (vec![square(), gone.clone()], "pathfinder.intersect", 0.0),
            (vec![gone.clone(), square()], "pathfinder.subtract", 0.0),
            (vec![square(), gone.clone()], "pathfinder.subtract", 100.0),
        ] {
            let (got, _) = combined(members, op);
            assert!((got - want).abs() < 0.01, "member {k}, {op}: {got}, not {want}");
        }
    }
    for nothing in [empty(), with_effect(empty(), inset()), Node::group(NodeId(11), vec![Arc::new(empty())])] {
        let (got, _) = combined(vec![square(), Arc::new(nothing)], "pathfinder.intersect");
        assert!((got - 100.0).abs() < 0.01, "{got}");
    }
}

/// A fill inset that removes all geometry before a Transform affecting appearance takes part without area.
#[test]
fn a_fill_inset_before_a_transform_that_reaches_appearance_takes_part_without_area() {
    let mut inset = sq_with_fill_effect(1, 0.0, effect("path.offsetPath", serde_json::json!({"offset": -10})));
    let moved = effect("distort.transform", serde_json::json!({"moveH": 20, "strokes": true}));
    Arc::make_mut(&mut inset).appearance.items[0].effects_mut().push(moved);
    assert_eq!(combined(vec![sq(2, 0.0, Color::BLACK), inset], "pathfinder.intersect"), (0.0, None));
}

/// A group with a collapsed operand and a point-free path takes part without area. A group of
/// point-free paths alone takes no part.
#[test]
fn a_collapsed_member_with_point_free_leaves_takes_part_without_area() {
    let empty = |id| Arc::new(Node::path(NodeId(id), PathData::default(), black()));
    let gone = sq_with_fill_effect(1, 0.0, effect("path.offsetPath", serde_json::json!({"offset": -10})));
    let square = || sq(4, 0.0, Color::BLACK);
    let collapsed = Arc::new(Node::group(NodeId(11), vec![gone, empty(2)]));
    let (got, _) = combined(vec![square(), collapsed], "pathfinder.intersect");
    assert!(got.abs() < 0.01, "{got}");
    let point_free = Arc::new(Node::group(NodeId(12), vec![empty(2), empty(3)]));
    let (got, _) = combined(vec![square(), point_free], "pathfinder.intersect");
    assert!((got - 100.0).abs() < 0.01, "{got}");
}

/// A member of a compound shape that only has paths without points takes no part, alone or in an
/// Intertwine. One that its effect shrinks to nothing takes part without area, and so does a compound
/// shape whose members leave none.
#[test]
fn a_member_without_points_takes_no_part_in_a_compound_shape() {
    let empty = || Arc::new(Node::path(NodeId(2), PathData::default(), black()));
    let woven = |member| Arc::new(Node::new(NodeId(11), NodeKind::Intertwine { children: vec![member] }));
    let gone = sq_with_fill_effect(2, 0.0, effect("path.offsetPath", serde_json::json!({"offset": -10})));
    let gone = Arc::new(with_effect(Node::group(NodeId(12), vec![gone]), effect("pathfinder.add", serde_json::json!({}))));
    let shape_of = |mut front: Arc<Node>| {
        Arc::make_mut(&mut front).extras_mut().shape_mode = ShapeMode::Intersect;
        let mut shape = Node::group(NodeId(13), vec![sq(14, 0.0, Color::BLACK), front]);
        shape.extras_mut().compound_shape = true;
        Arc::new(shape)
    };
    for (what, mut member, want) in [
        ("a path", empty(), 100.0),
        ("an Intertwine", woven(empty()), 100.0),
        ("an Intertwine shrunk to nothing", woven(gone), 0.0),
        ("a compound shape without area", shape_of(sq(15, 50.0, Color::BLACK)), 0.0),
        ("a compound shape beside a path without points", shape_of(empty()), 100.0),
    ] {
        Arc::make_mut(&mut member).extras_mut().shape_mode = ShapeMode::Intersect;
        let mut shape = Node::group(NodeId(10), vec![sq(1, 0.0, Color::BLACK), member]);
        shape.extras_mut().compound_shape = true;
        let got = po::area(&compound_shape_area(None, &shape, None).unwrap(), FillRule::NonZero).abs();
        assert!((got - want).abs() < 0.01, "{what}: {got}, not {want}");
    }
}

/// A compound shape whose shape modes leave nothing of two squares apart takes part in the operation
/// around it as a shape without area: Intersect with it and Subtract from it leave nothing, and
/// Subtract with it in front and Add leave the other square. So it does in a plain group and in a group
/// with a Transform effect. One whose members have no points, or are hidden, takes no part.
#[test]
fn a_compound_shape_whose_modes_leave_no_area_takes_part_without_one() {
    let shape = |members: Vec<Arc<Node>>| {
        let mut shape = Node::group(NodeId(13), members);
        shape.extras_mut().compound_shape = true;
        Arc::new(shape)
    };
    let mut apart = sq(3, 50.0, Color::BLACK);
    Arc::make_mut(&mut apart).extras_mut().shape_mode = ShapeMode::Intersect;
    let empty = || shape(vec![sq(2, 0.0, Color::BLACK), apart.clone()]);
    let grouped = Arc::new(Node::group(NodeId(12), vec![empty()]));
    let square = || sq(1, 0.0, Color::BLACK);
    for (what, member) in [("alone", empty()), ("in a group", grouped), ("in a moved group", Arc::new(moved_group(vec![empty()], 5.0, 0.0)))] {
        assert!(takes_part_without_area(&member), "{what}");
        for (op, members, want) in [
            ("pathfinder.intersect", [square(), member.clone()], 0.0),
            ("pathfinder.subtract", [member.clone(), square()], 0.0),
            ("pathfinder.subtract", [square(), member.clone()], 100.0),
            ("pathfinder.add", [square(), member.clone()], 100.0),
        ] {
            let (got, _) = combined(members.into(), op);
            assert!((got - want).abs() < 0.01, "{what}, {op}: {got}, not {want}");
        }
    }
    let mut hidden = sq(2, 50.0, Color::BLACK);
    Arc::make_mut(&mut hidden).visible = false;
    let point_free = Arc::new(Node::path(NodeId(2), PathData::default(), black()));
    for (what, member) in [("without points", point_free), ("hidden", hidden)] {
        for member in [shape(vec![member.clone()]), Arc::new(moved_group(vec![shape(vec![member.clone()])], 5.0, 0.0))] {
            let (got, _) = combined(vec![square(), member], "pathfinder.intersect");
            assert!((got - 100.0).abs() < 0.01, "{what}: {got}");
        }
    }
}

/// A compound shape whose members the path operations refuse to combine, here one too far from the
/// origin to tell its sides apart, takes part as its members and leaves the evaluation incomplete,
/// also in a group with a Transform effect and with one of its own. The original shapes of a Shaper group
/// take no part.
#[test]
fn a_compound_shape_that_cannot_be_combined_takes_part_as_its_members() {
    let far = Arc::new(Node::path(NodeId(2), shapes::rectangle(Rect::new(1e14, 1e14, 1e14 + 100.0, 1e14 + 100.0)), black()));
    let shape = compound_of(13, vec![far.clone()]);
    let moved = moved_group(vec![Arc::new(shape.clone())], 500.0, 0.0);
    let with_own = with_effect(shape.clone(), moved_by_1());
    let originals = Node::group(NodeId(14), vec![sq(1, 0.0, Color::BLACK)]);
    let mut shaper = compound_of(15, vec![Arc::new(originals), far]);
    shaper.extras_mut().shaper = Some(Box::default());
    for (what, member) in [("alone", shape), ("in a moved group", moved), ("with a Transform effect", with_own), ("a Shaper group", shaper)] {
        let ids: Vec<NodeId> = member_leaves(None, &member, None).iter().map(|l| l.id).collect();
        assert_eq!(ids, [NodeId(2)], "{what}");
        assert_eq!(crate::try_whole_effects(|| member_leaves(None, &member, None).len()), Err(crate::IncompleteEffect), "{what}");
    }
}

/// A refused path takes part once through all its enclosing compound shapes, and the effect is incomplete.
#[test]
fn nested_compound_shapes_keep_a_refused_member_without_walking_it_again() {
    let far = shapes::rectangle(Rect::new(1e14, 1e14, 1e14 + 100.0, 1e14 + 100.0));
    let mut member = Node::path(NodeId(2), far, black());
    for id in 10..18 {
        member = compound_of(id, vec![Arc::new(member)]);
    }
    let ((leaves, walked), incomplete) = crate::noting_incomplete_effects(|| counting_walked(|| member_leaves(None, &member, None)));
    assert_eq!(leaves.len(), 1);
    assert_eq!(leaves[0].id, NodeId(2));
    assert_eq!(walked, member.count());
    assert!(incomplete);
}

/// A symbol instance whose art has no points takes no part in a compound shape. A bounded placement is
/// charged for that art once, and not again for the look at whether it had geometry, for an instance
/// with an effect of its own too.
#[test]
fn a_member_without_points_is_charged_to_a_placement_once() {
    use vectorcraft_doc::live::with_placement_work;

    let doc = doc_with_symbols(vec![("s", Node::path(NodeId(1), PathData::default(), black()))]);
    let outline = |n: &Node| crate::live::outline_object(Some(&doc), n);
    let hook = Some(&outline as OutlineHook);
    let cost = |evaluate: &dyn Fn()| {
        let mut left = 1000;
        let made = with_placement_work(&mut left, || {
            evaluate();
            ((), 0)
        });
        assert!(made.is_some(), "there is room");
        1000 - left
    };
    let moved = with_effect(instance_of(2, "s"), effect("distort.transform", serde_json::json!({"moveH": 20})));
    for (what, mut member) in [("an instance", instance_of(2, "s")), ("an instance with an effect", moved)] {
        let nodes = SymbolNodes::default;
        let once = cost(&|| {
            instance_as_drawn(Some(&doc), &member, &outline, &nodes()).expect("the instance has art");
        });
        assert!(once > 0, "{what}: the art is charged");
        let taken = cost(&|| leaves(Some(&doc), &member, hook, &nodes(), &mut vec![]));
        assert_eq!(taken, once, "{what}: the member alone");
        member.extras_mut().shape_mode = ShapeMode::Intersect;
        let mut shape = Node::group(NodeId(10), vec![sq(3, 0.0, Color::BLACK), Arc::new(member)]);
        shape.extras_mut().compound_shape = true;
        let mut left = once;
        let made = with_placement_work(&mut left, || (compound_shape_area(Some(&doc), &shape, hook), 0));
        let (area, _) = made.unwrap_or_else(|| panic!("{what}: room for the art once is enough"));
        assert!((po::area(&area.unwrap(), FillRule::NonZero).abs() - 100.0).abs() < 0.01, "{what}: it takes no part");
    }
}

/// A compound shape with an effect of its own that takes part in an operation inside a group with an
/// effect charges a bounded placement for its symbol art once. When its area is empty, the look at
/// whether it had geometry charges nothing more.
#[test]
fn an_empty_compound_shape_operand_is_charged_to_a_placement_once() {
    use vectorcraft_doc::live::with_placement_work;

    let doc = doc_with_symbols(vec![("s", Node::path(NodeId(1), PathData::default(), black()))]);
    let mut shape = Node::group(NodeId(10), vec![Arc::new(instance_of(2, "s"))]);
    shape.extras_mut().compound_shape = true;
    let shape = with_effect(shape, effect("distort.transform", serde_json::json!({"moveH": 20})));
    let cost = |evaluate: &dyn Fn()| {
        let mut left = 1000;
        let made = with_placement_work(&mut left, || {
            evaluate();
            ((), 0)
        });
        assert!(made.is_some(), "there is room");
        1000 - left
    };
    let once = cost(&|| {
        let area = compound_shape_area(Some(&doc), &shape, Some(&|n: &Node| member_art(Some(&doc), n)));
        assert!(area.is_some_and(|area| area.is_empty()), "the shape has no area");
    });
    assert!(once > 0, "the art is charged");
    let taken = cost(&|| {
        let _operand = OperandArt::enter();
        let art = compound_shape_operand(Some(&doc), &shape).expect("the shape takes part");
        assert!(art.children().is_some_and(|ch| ch.is_empty()) && !art.extras().drawn_object, "without an area or a mark");
    });
    assert_eq!(taken, once, "the art is charged once");
}

/// Once a compound shape has no room left for symbol art, it places no more of it to look at whether a
/// member had geometry, and it has no area.
#[test]
fn a_compound_shape_past_its_symbol_art_places_no_more_of_it() {
    let calls = std::cell::Cell::new(0);
    let hook = |_: &Node| {
        calls.set(calls.get() + 1);
        Some(Node::path(NodeId(4), PathData::default(), black()))
    };
    let mut shape = Node::group(NodeId(10), (1..=3).map(|id| Arc::new(instance_of(id, "s"))).collect());
    shape.extras_mut().compound_shape = true;
    let nodes = SymbolNodes::default();
    nodes.restart_with(0);
    let area = compound_shape_area_in(None, &shape, Some(&hook), &nodes);
    assert!(area.is_err() && nodes.spent());
    assert_eq!(calls.get(), 1, "only the first instance is placed, which spends the room");
}

/// A fill whose Transform copies each carry a shadow keeps both effects on the result.
#[test]
fn a_fill_effect_that_copies_its_shadow_stays_on_the_result() {
    let shadow = effect("stylize.dropShadow", serde_json::json!({"x": 3, "y": 0, "blur": 0}));
    let copies = effect("distort.transform", serde_json::json!({"moveH": 20, "copies": 1}));
    let mut n = sq_with_fill_effect(1, 0.0, shadow.clone());
    Arc::make_mut(&mut n).appearance.items.first_mut().unwrap().effects_mut().push(copies.clone());
    let g = with_effect(Node::group(NodeId(10), vec![n]), effect("pathfinder.add", serde_json::json!({})));
    let out = pathfinder_children(None, &g, None).unwrap();
    let [one] = out.as_slice() else { panic!("one shape: {out:?}") };
    assert!((area(one) - 100.0).abs() < 0.01);
    assert_eq!(one.appearance.items.first().unwrap().effects(), &[shadow, copies]);
}

/// A Transform effect that scales the stroke of each copy it makes stays on the stroke, since one
/// stroke can't paint copies of several weights.
#[test]
fn a_stroke_effect_that_scales_copies_stays_on_the_result() {
    let mut n = (*sq(1, 0.0, Color::BLACK)).clone();
    let copies = effect("distort.transform", serde_json::json!({"scaleH": 200, "scaleV": 200, "copies": 1, "strokes": true}));
    let mut stroke = AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 1.0));
    stroke.effects_mut().push(copies.clone());
    n.appearance = Appearance { items: vec![stroke], ..Default::default() }.into();
    let g = with_effect(Node::group(NodeId(10), vec![Arc::new(n)]), effect("pathfinder.add", serde_json::json!({})));
    let out = pathfinder_children(None, &g, None).unwrap();
    let [one] = out.as_slice() else { panic!("one shape: {out:?}") };
    assert!((area(one) - 100.0).abs() < 0.01);
    assert_eq!(one.appearance.items.first().unwrap().effects(), &[copies]);
}

/// A Transform effect with Scale Strokes & Effects on a member's stroke scales the stroke of the
/// result with the shape.
#[test]
fn a_members_stroke_effect_scales_the_results_stroke() {
    let mut n = (*sq(1, 0.0, Color::BLACK)).clone();
    n.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
    let twice = effect("distort.transform", serde_json::json!({"scaleH": 200, "scaleV": 200, "strokes": true}));
    for i in n.appearance.items.iter_mut().filter(|i| !i.is_fill()) {
        i.effects_mut().push(twice.clone());
    }
    let g = with_effect(Node::group(NodeId(10), vec![Arc::new(n)]), effect("pathfinder.add", serde_json::json!({})));
    let out = pathfinder_children(None, &g, None).unwrap();
    let [one] = out.as_slice() else { panic!("one shape: {out:?}") };
    let b = one.geometric_bounds().unwrap();
    assert!((b.width() - 20.0).abs() < 0.01, "{b:?}");
    assert!((one.appearance.stroke_width() - 2.0).abs() < 1e-9);
}

/// A compound shape takes a member group with a Pathfinder effect as the shapes the effect leaves,
/// and any other member as its path: a member's own paint isn't drawn there, nor are its effects.
#[test]
fn a_compound_shape_takes_a_nested_pathfinder_result() {
    let area_of = |members: Vec<Arc<Node>>| {
        let mut g = Node::group(NodeId(10), members);
        g.extras_mut().compound_shape = true;
        po::area(&compound_shape_area(None, &g, None).unwrap(), FillRule::NonZero).abs()
    };
    let got = area_of(vec![Arc::new(nested_subtract()), sq(3, 20.0, Color::BLACK)]);
    assert!((got - 150.0).abs() < 0.01, "{got}");
    let twice = effect("distort.transform", serde_json::json!({"scaleH": 200, "scaleV": 200}));
    let got = area_of(vec![sq(1, 0.0, Color::BLACK), sq_with_fill_effect(2, 40.0, twice)]);
    assert!((got - 200.0).abs() < 0.01, "{got}");
}

/// A green 30 by 30 square with a 10 by 10 hole in its middle, as a compound shape with effect `id`.
fn framed_shape(id: &str, params: serde_json::Value) -> Node {
    let square = |id: u64, r: Rect| Node::path(NodeId(id), shapes::rectangle(r), black());
    let mut hole = square(12, Rect::new(10.0, 10.0, 20.0, 20.0));
    hole.extras_mut().shape_mode = ShapeMode::Subtract;
    let mut g = Node::group(NodeId(10), vec![Arc::new(square(11, Rect::new(0.0, 0.0, 30.0, 30.0))), Arc::new(hole)]);
    g.extras_mut().compound_shape = true;
    g.appearance = Appearance::basic(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), Paint::None, 0.0).into();
    with_effect(g, effect(id, params))
}

/// Does `n` take part in an operation around it as one shape without area?
fn takes_part_without_area(n: &Node) -> bool {
    let mut out = vec![];
    leaves(None, n, None, &SymbolNodes::default(), &mut out);
    matches!(out.as_slice(), [one] if is_empty_operand(one))
}

/// A compound shape takes part in the operation around it as one path of the area it draws. Outline
/// leaves the two outlines of an area with a hole, and the shape's fill fills both, so the hole is
/// filled: in a group with a Pathfinder effect, in a plain group and in a group with a Transform effect
/// there, and in another compound shape. The path has the shape's own paint, without Outline's stroke.
/// Divide leaves the hole open, and so does Outline without a fill that paints.
#[test]
fn a_nested_compound_shapes_outline_takes_part_with_its_hole_filled() {
    let mut unfilled = framed_shape("pathfinder.outline", serde_json::json!({}));
    unfilled.appearance.items = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).items;
    let shapes = [
        ("outline", framed_shape("pathfinder.outline", serde_json::json!({})), 900.0),
        ("divide", framed_shape("pathfinder.divide", serde_json::json!({})), 800.0),
        ("outline without a fill", unfilled, 800.0),
    ];
    for (what, shape, want) in shapes {
        let own = || Arc::new(shape.clone());
        for member in [own(), Arc::new(Node::group(NodeId(13), vec![own()])), Arc::new(moved_group(vec![own()], 5.0, 0.0))] {
            let leaves = member_leaves(None, &member, None);
            assert_eq!(leaves.len(), 1, "{what}: one path");
            assert_eq!(leaves[0].appearance.items, shape.appearance.items, "{what}: its own paint");
            for op in ["pathfinder.add", "pathfinder.divide"] {
                let g = with_effect(Node::group(NodeId(20), vec![member.clone()]), effect(op, serde_json::json!({})));
                let out = pathfinder_children(None, &g, None).unwrap();
                let got: f64 = out.iter().map(|n| area(n)).sum();
                assert!((got - want).abs() < 0.01, "{what}, {op}: {got}, not {want}");
            }
        }
        let mut outer = Node::group(NodeId(20), vec![own()]);
        outer.extras_mut().compound_shape = true;
        let got = po::area(&compound_shape_area(None, &outer, None).unwrap(), FillRule::NonZero).abs();
        assert!((got - want).abs() < 0.01, "{what}, in a compound shape: {got}, not {want}");
    }
}

/// The area a compound shape takes part as is the one its own effects leave: with a fill that paints
/// only closed paths, the open outlines of Outline stay unfilled and the hole open, and a part of the
/// area thinner than the precision of its Divide effect is gone. Add after Outline closes the outlines,
/// so the hole is filled.
#[test]
fn a_nested_compound_shape_takes_part_as_the_area_its_effects_leave() {
    let mut closed_only = framed_shape("pathfinder.outline", serde_json::json!({}));
    let mut fill = FillLayer::new(Paint::solid(Color::rgb(0.0, 1.0, 0.0)));
    fill.effects.push(effect(open_fills::CLOSED_PARTS, serde_json::Value::Null));
    closed_only.appearance.items = vec![AppearanceItem::Fill(fill)];
    let bar = Arc::new(Node::path(NodeId(2), shapes::rectangle(Rect::new(20.0, 0.0, 20.5, 20.0)), black()));
    let mut thin =
        with_effect(Node::group(NodeId(10), vec![sq(1, 0.0, Color::BLACK), bar]), effect("pathfinder.divide", serde_json::json!({"precision": 1.0})));
    thin.extras_mut().compound_shape = true;
    let united = with_effect(closed_only.clone(), effect("pathfinder.add", serde_json::json!({})));
    let outlined = with_effect(thin.clone(), effect("pathfinder.outline", serde_json::json!({})));
    for (what, shape, want) in [
        ("a fill of closed paths", closed_only, 800.0),
        ("closed outlines", united, 900.0),
        ("a thin part", thin, 100.0),
        ("a thin part, then outlines", outlined, 100.0),
    ] {
        let out = member_leaves(None, &shape, None);
        let [one] = &out[..] else { panic!("{what}: one path: {out:?}") };
        assert!((area(one) - want).abs() < 0.01, "{what}: {}, not {want}", area(one));
    }
}

/// An effect that leaves nothing of a compound shape's area, or nothing its fills paint, makes it
/// take part without area: Crop, which has nothing below the area to crop, and Divide or Outline with
/// Remove Unpainted Artwork on a compound shape without a visible fill that has a paint.
#[test]
fn a_nested_compound_shape_its_effect_leaves_nothing_of_takes_part_without_area() {
    let mut unfilled = framed_shape("pathfinder.divide", serde_json::json!({"removeUnpainted": true}));
    unfilled.appearance.items = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).items;
    let moved = with_effect(framed_shape("pathfinder.crop", serde_json::json!({})), effect("distort.transform", serde_json::json!({"moveH": 2})));
    // Only a visible fill that has a paint keeps the pieces and outlines.
    let hidden_fill = |id: &str| {
        let mut shape = framed_shape(id, serde_json::json!({"removeUnpainted": true}));
        assert!(!takes_part_without_area(&shape), "{id}: its fill paints");
        let mut fill = FillLayer::new(Paint::solid(Color::rgb(0.0, 1.0, 0.0)));
        fill.visible = false;
        shape.appearance.items = vec![AppearanceItem::Fill(fill)];
        shape
    };
    let mut no_paint = framed_shape("pathfinder.outline", serde_json::json!({"removeUnpainted": true}));
    no_paint.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(Paint::None))];
    let gone = [
        framed_shape("pathfinder.crop", serde_json::json!({})),
        unfilled,
        moved,
        hidden_fill("pathfinder.divide"),
        hidden_fill("pathfinder.outline"),
        no_paint,
    ];
    for (k, gone) in gone.into_iter().enumerate() {
        assert!(takes_part_without_area(&gone), "member {k}");
        let gone = Arc::new(gone);
        assert_eq!(combined(vec![sq(1, 0.0, Color::BLACK), gone.clone()], "pathfinder.intersect"), (0.0, None), "member {k}");
        let (got, _) = combined(vec![sq(1, 0.0, Color::BLACK), gone], "pathfinder.subtract");
        assert!((got - 100.0).abs() < 0.01, "member {k}: {got}");
    }
}

/// Crop crops to the front shape alone: the whole area of a compound shape of two squares apart, also
/// with a Divide effect of its own, and one of the two squares of a group with that effect.
#[test]
fn crop_takes_a_nested_compound_shape_with_an_effect_as_one_shape() {
    let bar = || Arc::new(Node::path(NodeId(3), shapes::rectangle(Rect::new(-5.0, 2.0, 35.0, 4.0)), black()));
    let mut shape = Node::group(NodeId(11), vec![sq(1, 0.0, Color::BLACK), sq(2, 20.0, Color::BLACK)]);
    shape.extras_mut().compound_shape = true;
    let divided = with_effect(shape.clone(), effect("pathfinder.divide", serde_json::json!({})));
    let mut group = divided.clone();
    group.extras_mut().compound_shape = false;
    for (front, want, width) in [(shape, 40.0, 30.0), (divided, 40.0, 30.0), (group, 20.0, 10.0)] {
        let (got, bounds) = combined(vec![bar(), Arc::new(front)], "pathfinder.crop");
        assert!((got - want).abs() < 0.01, "{got}, not {want}");
        assert!((bounds.unwrap().width() - width).abs() < 0.01, "{bounds:?}");
    }
}

/// A compound shape's Pathfinder effect runs before its geometry effects, and its opacity and blend
/// mode apply once to the one path it takes part as.
#[test]
fn a_nested_compound_shapes_effect_runs_before_its_geometry_effects() {
    let moved = effect("distort.transform", serde_json::json!({"moveH": 100}));
    let mut shape = with_effect(framed_shape("pathfinder.outline", serde_json::json!({})), moved);
    (shape.opacity, shape.blend) = (0.5, BlendMode::Multiply);
    let out = member_leaves(None, &shape, None);
    let [one] = &out[..] else { panic!("one path: {out:?}") };
    assert!((area(one) - 900.0).abs() < 0.01, "{}", area(one));
    let bounds = one.geometric_bounds().unwrap();
    assert!((bounds.x0 - 100.0).abs() < 0.01 && (bounds.x1 - 130.0).abs() < 0.01, "{bounds:?}");
    assert!((one.opacity - 0.5).abs() < 1e-6, "{}", one.opacity);
    assert_eq!(one.blend, BlendMode::Multiply);
}

/// The area that Outline leaves of a filled compound shape takes part with its hole filled after the
/// compound shape's geometry effects too: a Transform effect that copies it, and Roughen, which moves
/// its sides. The pieces of a Divide around it cover the hole.
#[test]
fn a_nested_compound_shapes_reshaped_outlines_take_part_filled() {
    let copied = effect("distort.transform", serde_json::json!({"moveH": 40, "copies": 1}));
    let rough = effect("distort.roughen", serde_json::json!({"size": 1, "relative": false, "points": "corner"}));
    // Two 30 by 30 squares apart; one whose sides move by up to 1 in or out.
    for (e, least, most, right) in [(copied, 1799.9, 1800.1, 70.0), (rough, 784.0, 1024.0, 30.0)] {
        let id = e.id.clone();
        let shape = with_effect(framed_shape("pathfinder.outline", serde_json::json!({})), e);
        let g = with_effect(Node::group(NodeId(20), vec![Arc::new(shape)]), effect("pathfinder.divide", serde_json::json!({})));
        let out = pathfinder_children(None, &g, None).unwrap();
        let got: f64 = out.iter().map(|n| area(n)).sum();
        assert!(got > least && got < most, "{id}: {got}");
        let bounds = out.iter().filter_map(|n| n.geometric_bounds()).reduce(|a, b| a.union(b)).unwrap();
        assert!(bounds.x0.abs() < 1.01 && (bounds.x1 - right).abs() < 1.01, "{id}: {bounds:?}");
        for n in &out {
            assert_eq!(n.appearance.fill_paint().color(), Some(Color::rgb(0.0, 1.0, 0.0)), "{id}: the compound shape's fill");
        }
    }
}

/// Past the budget a compound shape's members take part as their own shapes, as without an effect,
/// and an evaluation that requires whole effects fails.
#[test]
fn a_nested_compound_shape_past_its_budget_takes_part_as_its_members() {
    for id in ["pathfinder.divide", "pathfinder.outline"] {
        let mut shape = crossing_bars(130, id);
        shape.extras_mut().compound_shape = true;
        assert_eq!(member_leaves(None, &shape, None).len(), 260, "{id}");
        assert_eq!(crate::try_whole_effects(|| member_leaves(None, &shape, None).len()), Err(crate::IncompleteEffect), "{id}");
        // They keep their own paint.
        let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let own = member_leaves(None, &shape, None);
        assert_eq!(own.len(), 260, "{id}");
        assert!(own.iter().all(|n| n.appearance.fill_paint() == red), "{id}: the members' own fill");
    }
}

#[test]
fn a_compound_shape_fallback_can_skip_subtraction_after_the_paint() {
    for id in ["pathfinder.subtract", "pathfinder.minusBack"] {
        let mut shape = group_with(id);
        shape.extras_mut().compound_shape = true;
        shape.appearance.effects[0].params = serde_json::json!({"afterPaint": true});
        assert_eq!(crate::try_whole_effects(|| note_left_out_operations(&shape)), Ok(()), "{id}");
        shape.appearance.effects[0].params = serde_json::json!({"afterPaint": false});
        assert_eq!(crate::try_whole_effects(|| note_left_out_operations(&shape)), Err(crate::IncompleteEffect), "{id}");
    }
}

/// The one path of a compound shape without fills and strokes has none, also with Outline. An unplaced
/// gradient stays unplaced on it, across both of its squares.
#[test]
fn a_nested_compound_shape_with_an_effect_has_the_paint_of_its_own() {
    let gradient = AppearanceItem::Fill(FillLayer::new(Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())))));
    for id in ["pathfinder.divide", "pathfinder.outline"] {
        for items in [vec![], vec![gradient.clone()]] {
            let mut shape =
                with_effect(Node::group(NodeId(10), vec![sq(1, 0.0, Color::BLACK), sq(2, 20.0, Color::BLACK)]), effect(id, serde_json::json!({})));
            shape.extras_mut().compound_shape = true;
            shape.appearance.items = items.clone();
            let out = member_leaves(None, &shape, None);
            let [one] = &out[..] else { panic!("{id}: one path: {out:?}") };
            assert_eq!(one.appearance.items, items, "{id}");
            assert!((area(one) - 200.0).abs() < 0.01, "{id}: {}", area(one));
        }
    }
}

/// A Trap effect or a hidden Pathfinder effect on a nested compound shape leaves its area, with the
/// hole.
#[test]
fn a_nested_compound_shape_without_an_operation_takes_part_as_its_area() {
    let mut hidden = framed_shape("pathfinder.outline", serde_json::json!({}));
    hidden.appearance.effects.iter_mut().for_each(|e| e.visible = false);
    for shape in [framed_shape(crate::trap::TRAP, serde_json::json!({})), hidden] {
        let (got, _) = combined(vec![Arc::new(shape)], "pathfinder.add");
        assert!((got - 800.0).abs() < 0.01, "{got}");
    }
}

/// `n` with one fill of its own, in green.
fn with_green_fill(mut n: Node) -> Node {
    n.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(0.0, 1.0, 0.0))))];
    n
}

/// The fill of a nested group paints the open outlines that the group's Outline effect leaves, so a
/// Divide around the group takes the area it fills in them: that of two squares that share a quarter,
/// also in a plain group and in one with a Transform effect. A clip group around it leaves the part of
/// that area that its clipping path shows. The outlines still cut that area. A fill
/// for closed contours leaves the outlines unpainted. An open path that the fill paints counts by the area it
/// encloses, 50 here.
#[test]
fn divide_takes_the_fill_of_a_nested_group_in_its_open_outlines() {
    let square = |id: u64, at: f64| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(at, at, at + 10.0, at + 10.0)), black()));
    let outlined = with_effect(Node::group(NodeId(11), vec![square(1, 0.0), square(2, 5.0)]), effect("pathfinder.outline", serde_json::json!({})));
    let bent = PathData::from_bezpath(&BezPath::from_svg("M20 0 L30 0 L30 10").unwrap());
    let open = Arc::new(Node::path(NodeId(3), bent, Appearance::default()));
    let plain = Arc::new(Node::group(NodeId(13), vec![Arc::new(outlined.clone()), open.clone()]));
    let nested = Arc::new(with_green_fill(Node::group(NodeId(14), vec![plain])));
    let red = Color::rgb(1.0, 0.0, 0.0);
    let mut closed = FillLayer::new(Paint::solid(red));
    closed.effects.push(effect(open_fills::CLOSED_PARTS, serde_json::Value::Null));
    let outlined = || {
        let mut n = with_green_fill(outlined.clone());
        n.appearance.items.push(AppearanceItem::Fill(closed.clone()));
        Arc::new(n)
    };
    let green = Some(Color::rgb(0.0, 1.0, 0.0));
    // The Transform effect of the fill moves the area that the fill paints, and not the outlines.
    let mut shifted = (*outlined()).clone();
    shifted.appearance.items[0].effects_mut().push(moved_by_1());
    let shifted = Arc::new(shifted);
    // The clipping path shows the 80 of one square and the 30 of the other left of 8, which share 15.
    let clip = Node::path(NodeId(15), shapes::rectangle(Rect::new(-1.0, -1.0, 8.0, 20.0)), Appearance::default());
    let clipped = Node::new(NodeId(16), NodeKind::Group { children: vec![Arc::new(clip), outlined()], clip: true });
    for (what, member, want) in [
        ("alone", outlined(), 175.0),
        ("in a group", Arc::new(Node::group(NodeId(12), vec![outlined()])), 175.0),
        ("in a moved group", Arc::new(moved_group(vec![outlined()], 3.0, 0.0)), 175.0),
        ("through a plain group in a moved group", Arc::new(moved_group(vec![nested], 3.0, 0.0)), 225.0),
        ("with a moved fill", shifted.clone(), 175.0),
        ("with a moved fill in a moved group", Arc::new(moved_group(vec![shifted], 3.0, 0.0)), 175.0),
        ("in a clip group", Arc::new(clipped), 95.0),
    ] {
        let g = with_effect(Node::group(NodeId(10), vec![member]), effect("pathfinder.divide", serde_json::json!({})));
        let made = pathfinder_children(None, &g, None).unwrap();
        assert!(!made.is_empty(), "{what}");
        assert!(made.iter().flat_map(|n| &n.appearance.items).all(|i| !i.is_fill() || i.paint().color() != Some(red)), "{what}");
        let filled: Vec<f64> = made.iter().filter(|n| n.appearance.fill_paint().color() == green).map(|n| area(n)).collect();
        let total: f64 = filled.iter().sum();
        assert!((total - want).abs() < 0.01, "{what}: {total}, not {want}");
        assert!(filled.len() > 1, "{what}: cut along the outlines");
    }
    let group = Arc::new(with_green_fill(Node::group(NodeId(11), vec![square(1, 0.0), open])));
    let (got, _) = combined(vec![group], "pathfinder.divide");
    assert!((got - 150.0).abs() < 0.01, "the square and the open path: {got}");
}

/// An open outline takes part in Divide as the area its fill paints also when its lobes run in opposite
/// directions, so that its signed area is zero, and as a line when it encloses nothing.
#[test]
fn an_open_outline_with_a_fill_is_closed_where_it_encloses_an_area() {
    for (what, svg, closed) in
        [("a triangle", "M0 0 L10 0 L10 10", true), ("a bow tie", "M0 0 L10 10 L10 0 L0 10", true), ("a line", "M0 0 L5 0 L10 0", false)]
    {
        let path = PathData::from_bezpath(&BezPath::from_svg(svg).unwrap());
        let mut leaf = with_green_fill(Node::path(NodeId(1), path, Appearance::default()));
        let is_closed = |l: &Node, op: PathfinderOp| operand_geometry(op, l).unwrap().0.subpaths[0].closed;
        assert_eq!(is_closed(&leaf, PathfinderOp::Divide), closed, "{what}: an open path of its own");
        leaf.extras_mut().open_outline = true;
        assert_eq!(is_closed(&leaf, PathfinderOp::Divide), closed, "{what}");
        assert!(!is_closed(&leaf, PathfinderOp::Trim), "{what}: for an operation that does not cut along lines");
    }
}

/// A square from `x` to `x + 10` without a fill or stroke.
fn bare_sq(id: u64, x: f64) -> Arc<Node> {
    let mut n = (*sq(id, x, Color::BLACK)).clone();
    n.appearance.items.clear();
    Arc::new(n)
}

/// The paths that `n` takes part in a Pathfinder effect as, back to front.
fn operands(n: &Node, hook: Option<OutlineHook>) -> Vec<Node> {
    let mut out = vec![];
    operand_leaves(None, n, hook, &SymbolNodes::default(), Some(&OwnPaint::default()), &mut out);
    out
}

/// With Remove Unpainted Artwork, Divide keeps the pieces that a nested group's own fill paints, at
/// any depth of plain groups and after a Pathfinder effect of the nested group, and paints them with
/// that fill. Without the fill it leaves them out.
#[test]
fn divide_keeps_the_pieces_a_nested_groups_own_fill_paints() {
    let green = Some(Color::rgb(0.0, 1.0, 0.0));
    let plain = Node::group(NodeId(11), vec![bare_sq(2, 5.0)]);
    let deeper = |n: Node| Node::group(NodeId(12), vec![Arc::new(n)]);
    let cut = with_effect(Node::group(NodeId(11), vec![bare_sq(2, 5.0), bare_sq(3, 12.0)]), effect("pathfinder.subtract", serde_json::json!({})));
    // The red square, 0 to 10, keeps 0 to 5; the nested group draws from 5 to 15, or to 12 when cut.
    for (inner, filled, painted) in [
        (plain.clone(), with_green_fill(plain.clone()), 100.0),
        (deeper(plain.clone()), deeper(with_green_fill(plain.clone())), 100.0),
        (deeper(plain.clone()), with_green_fill(deeper(plain)), 100.0),
        (cut.clone(), with_green_fill(cut), 70.0),
    ] {
        for (member, want) in [(inner, 0.0), (filled, painted)] {
            let g = Node::group(NodeId(10), vec![sq(1, 0.0, Color::rgb(1.0, 0.0, 0.0)), Arc::new(member)]);
            let g = with_effect(g, effect("pathfinder.divide", serde_json::json!({"removeUnpainted": true})));
            let out = pathfinder_children(None, &g, None).unwrap();
            let of = |color: Option<Color>| -> f64 { out.iter().filter(|n| n.appearance.fill_paint().color() == color).map(|n| area(n)).sum() };
            assert!((of(Some(Color::rgb(1.0, 0.0, 0.0))) - 50.0).abs() < 0.01, "{out:?}");
            assert!((of(green) - want).abs() < 0.01, "{}, not {want}: {out:?}", of(green));
            let total: f64 = out.iter().map(|n| area(n)).sum();
            assert!((total - 50.0 - want).abs() < 0.01, "{total}: {out:?}");
        }
    }
}

/// The result of Add takes the fill of a nested group in front with the fill of its member, in the
/// order that the group's contents slot gives.
#[test]
fn add_takes_a_nested_groups_own_fill_in_its_order() {
    let (blue, green) = (Color::rgb(0.0, 0.0, 1.0), Color::rgb(0.0, 1.0, 0.0));
    for (slot, want) in [(0, [blue, green]), (1, [green, blue])] {
        let mut front = with_green_fill(Node::group(NodeId(11), vec![sq(2, 5.0, blue)]));
        front.appearance.set_contents_at(slot);
        let g = Node::group(NodeId(10), vec![sq(1, 0.0, Color::BLACK), Arc::new(front)]);
        let out = pathfinder_children(None, &with_effect(g, effect("pathfinder.add", serde_json::json!({}))), None).unwrap();
        assert_eq!(out.len(), 1, "slot {slot}");
        assert!((area(&out[0]) - 150.0).abs() < 0.01, "slot {slot}");
        let fills: Vec<Color> = out[0].appearance.items.iter().filter(|i| paints(i)).filter_map(|i| i.paint().color()).collect();
        assert_eq!(fills, want, "slot {slot}: bottom to top");
    }
}

/// A member's opacity and blend mode stay on its own fill, and those of a group inside a reshaped
/// one are on the path with that group's fill.
#[test]
fn a_nested_groups_own_fill_has_the_transparency_it_is_drawn_with() {
    let seen = |i: &AppearanceItem| (i.opacity(), i.blend());
    let mut member = (*sq(1, 0.0, Color::BLACK)).clone();
    (member.opacity, member.blend) = (0.5, BlendMode::Multiply);
    let filled = with_green_fill(Node::group(NodeId(11), vec![Arc::new(member)]));
    let out = operands(&filled, None);
    assert_eq!(out.len(), 1);
    assert_eq!((out[0].opacity, out[0].blend), (1.0, BlendMode::Normal));
    let got: Vec<_> = out[0].appearance.items.iter().map(seen).collect();
    assert_eq!(got, [(0.5, BlendMode::Multiply), (1.0, BlendMode::Normal)], "the member's fill, then the group's");
    // The area of a compound shape takes the paths alone.
    let out = member_leaves(None, &filled, None);
    assert_eq!(out.iter().map(|l| l.appearance.items.iter().filter(|i| paints(i)).count()).collect::<Vec<_>>(), [1]);

    let mut inner = with_green_fill(Node::group(NodeId(11), vec![bare_sq(1, 0.0)]));
    (inner.opacity, inner.blend) = (0.5, BlendMode::Multiply);
    let moved = with_effect(Node::group(NodeId(12), vec![Arc::new(inner)]), effect("distort.transform", serde_json::json!({"moveH": 10})));
    let out = operands(&moved, None);
    assert_eq!(out.len(), 1);
    assert!((out[0].geometric_bounds().unwrap().x0 - 10.0).abs() < 0.01);
    assert_eq!((out[0].opacity, out[0].blend), (0.5, BlendMode::Multiply));
    let got: Vec<_> = out[0].appearance.items.iter().map(seen).collect();
    assert_eq!(got, [(1.0, BlendMode::Normal)], "the group's fill");
}

/// Where a group further out paints the same path, the opacity and blend mode of a nested group are on
/// each fill inside it. A fill that an opaque one hides does not show through that one.
#[test]
fn a_fill_hidden_inside_a_nested_group_does_not_show_through_its_transparency() {
    let (black, green) = (Color::BLACK, Color::rgb(0.0, 1.0, 0.0));
    let (multiply, outer) = (BlendMode::Multiply, (Some(green), 1.0, BlendMode::Normal));
    for (fill_opacity, want) in
        [(1.0, vec![(Some(green), 0.5, multiply), outer]), (0.5, vec![(Some(black), 0.5, multiply), (Some(green), 0.25, multiply), outer])]
    {
        let mut inner = with_green_fill(Node::group(NodeId(11), vec![sq(1, 0.0, Color::BLACK)]));
        inner.appearance.items.iter_mut().for_each(|i| item_drawn_in(i, fill_opacity, BlendMode::Normal));
        let around = with_green_fill(Node::group(NodeId(12), vec![Arc::new(half(inner))]));
        let out = operands(&around, None);
        assert_eq!(out.len(), 1);
        let got: Vec<_> = out[0].appearance.items.iter().map(|i| (i.paint().color(), i.opacity(), i.blend())).collect();
        assert_eq!(got, want, "the fills inside, then the fill of the group around");
    }
}

/// A hidden effect on a fill does not change what the fill covers: with one on the hiding fill, on the
/// fill below it or on both, the lower fill still does not show through the opacity of the group, and
/// an isolated fill above an opaque one keeps its blend mode.
#[test]
fn a_hidden_effect_does_not_change_which_fills_a_fill_hides() {
    let shadow = |visible: bool| Effect { visible, ..effect("stylize.dropShadow", serde_json::json!({})) };
    // The color, opacity and blend mode of each fill: the lower one is black and the upper one green.
    let looks = |member: Node| -> Vec<(Option<Color>, f32, BlendMode)> {
        let out = operands(&with_green_fill(Node::group(NodeId(12), vec![Arc::new(member)])), None);
        assert_eq!(out.len(), 1);
        out[0].appearance.items.iter().map(|i| (i.paint().color(), i.opacity(), i.blend())).collect()
    };
    let (lower, upper) = (Some(Color::BLACK), Some(Color::rgb(0.0, 1.0, 0.0)));
    let once = |fill| (fill, 0.5, BlendMode::Multiply);
    let (whole, outer) = ((lower, 1.0, BlendMode::Normal), (upper, 1.0, BlendMode::Normal));
    let two = |on: &[usize], visible: bool| {
        let mut n = (*sq(1, 0.0, Color::BLACK)).clone();
        // `sq` has a stroke without paint above its fill, which would be the second item.
        n.appearance.items.retain(AppearanceItem::is_fill);
        n.appearance.items.extend(with_green_fill(Node::group(NodeId(11), vec![])).appearance.items.clone());
        assert!(n.appearance.items.len() == 2 && n.appearance.items.iter().all(paints), "two painted fills");
        on.iter().for_each(|&i| n.appearance.items[i].effects_mut().push(shadow(visible)));
        n
    };
    for on in [&[0][..], &[1], &[0, 1]] {
        assert_eq!(looks(half(two(on, false))), [once(upper), outer], "a hidden effect on the fills {on:?}");
        assert_eq!(looks(half(two(on, true))), [once(lower), once(upper), outer], "a visible effect on the fills {on:?}");

        let isolated = |visible: bool| {
            let mut n = two(on, visible);
            item_drawn_in(&mut n.appearance.items[1], 0.5, BlendMode::Multiply);
            n.isolate = true;
            n
        };
        assert_eq!(looks(isolated(false)), [whole, once(upper), outer], "isolated, with a hidden effect on the fills {on:?}");
        let normal = (upper, 0.5, BlendMode::Normal);
        assert_eq!(looks(isolated(true)), [whole, normal, outer], "isolated, with a visible effect on the fills {on:?}");
    }
}

/// `n` at 50% opacity in Multiply.
fn half(mut n: Node) -> Node {
    (n.opacity, n.blend) = (0.5, BlendMode::Multiply);
    n
}

/// Every path that a member of an operation takes part as has the opacity and blend mode of that
/// member once, whether it is a group, a layer or an object with art of its own. A plain group, and a
/// group with a geometry effect, each at 50% around it, halve the opacity once more.
#[test]
fn each_path_of_a_nested_group_has_the_transparency_of_the_group_once() {
    let moved = |by: f64| effect("distort.transform", serde_json::json!({"moveH": by}));
    let group = |members: Vec<Arc<Node>>| Node::group(NodeId(11), members);
    let square = || sq(1, 0.0, Color::BLACK);
    let moved_square = || Arc::new(with_effect((*square()).clone(), moved(20.0)));
    let instance = || Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "square".into(), xf: craft_geom::Affine::IDENTITY });
    let mut layer = Node::layer(NodeId(11), "Layer", vectorcraft_doc::LayerColor::Preset(0));
    layer.children_mut().unwrap().push(square());
    let mut plain_shape = framed_shape("pathfinder.outline", serde_json::json!({}));
    plain_shape.appearance.effects.clear();
    let blend = NodeKind::Blend { children: vec![square()], spec: Default::default() };
    for (name, n) in [
        ("a group", group(vec![square(), sq(2, 5.0, Color::BLACK)])),
        ("a layer", layer),
        ("a plain group deeper", group(vec![Arc::new(Node::group(NodeId(12), vec![square()]))])),
        ("a clipping group", Node::new(NodeId(11), NodeKind::Group { children: vec![square(), sq(2, 5.0, Color::BLACK)], clip: true })),
        ("a group with an opacity mask", masked_by(group(vec![square()]), white_square(5), true)),
        ("a group with a fill and an opacity mask", masked_by(with_green_fill(group(vec![square()])), white_square(5), true)),
        ("a group with a fill", with_green_fill(group(vec![bare_sq(1, 0.0)]))),
        ("a group with a fill and a moved member", with_green_fill(group(vec![moved_square()]))),
        (
            "a group with an operation",
            with_effect(group(vec![square(), sq(2, 5.0, Color::BLACK)]), effect("pathfinder.divide", serde_json::json!({}))),
        ),
        ("a group with a Transform effect", with_effect(group(vec![square()]), moved(5.0))),
        ("a compound shape", plain_shape),
        ("a compound shape with an operation", framed_shape("pathfinder.outline", serde_json::json!({}))),
        ("a blend", Node::new(NodeId(4), blend)),
        ("an envelope", in_an_envelope(square())),
        ("a symbol instance", instance()),
        ("a symbol instance with a Transform effect", with_effect(instance(), moved(5.0))),
    ] {
        let n = half(n);
        let around = half(Node::group(NodeId(20), vec![Arc::new(n.clone())]));
        let reshaped = with_effect(around.clone(), moved(1.0));
        for (n, opacity) in [(n, 0.5), (around, 0.25), (reshaped, 0.25)] {
            let out = operands(&n, Some(&holder_hook));
            assert_ne!(out.len(), 0, "{name}");
            for l in &out {
                assert_eq!((l.opacity, l.blend), (opacity, BlendMode::Multiply), "{name}: {l:?}");
            }
        }
    }
}

/// The blend modes inside a member that isolates its blending do not reach the art below the results
/// of an operation around it: those in a nested group or a symbol instance, and those of the fills of
/// a path or compound shape. The own blend mode of the member does.
#[test]
fn a_member_that_isolates_its_blending_keeps_the_blend_modes_inside_it() {
    let isolated = |member: Node| {
        let mut n = Node::group(NodeId(12), vec![Arc::new(member)]);
        n.isolate = true;
        n
    };
    let multiplied = || half(Node::group(NodeId(11), vec![sq(1, 0.0, Color::BLACK)]));
    let mut multiplied_fill = (*sq(1, 0.0, Color::BLACK)).clone();
    multiplied_fill.appearance.items.iter_mut().for_each(|i| item_drawn_in(i, 0.5, BlendMode::Multiply));
    let screen = |mut n: Node| {
        n.blend = BlendMode::Screen;
        n
    };
    let mut shape = framed_shape("pathfinder.outline", serde_json::json!({}));
    shape.appearance.effects.clear();
    shape.appearance.items.iter_mut().for_each(|i| item_drawn_in(i, 1.0, BlendMode::Multiply));
    shape.isolate = true;
    let moved_shape = with_effect(shape.clone(), effect("distort.transform", serde_json::json!({"moveH": 5})));
    let mut isolated_path = multiplied_fill.clone();
    isolated_path.isolate = true;
    let mut instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "s".into(), xf: craft_geom::Affine::IDENTITY });
    instance.isolate = true;
    let hook = |n: &Node| matches!(n.kind, NodeKind::SymbolInstance { .. }).then(|| Node::group(n.id, vec![Arc::new(multiplied_fill.clone())]));
    // A shadow has a blend mode of its own.
    let with_shadow = |mode: &str| {
        let mut n = (*sq(1, 0.0, Color::BLACK)).clone();
        n.appearance.items[0].effects_mut().push(effect("stylize.dropShadow", serde_json::json!({"mode": mode})));
        n
    };
    let mut two_fills = multiplied_fill.clone();
    two_fills.appearance.items.extend(multiplied_fill.appearance.items.clone());
    let mut overprinting = multiplied_fill.clone();
    overprinting.appearance.items.iter_mut().for_each(|i| {
        if let AppearanceItem::Fill(f) = i {
            f.overprint = true;
        }
    });
    // The transparency of the result, whether it is isolated and the blend mode of its fills. A lone
    // plain fill of an isolated result is in Normal mode in place of the isolation.
    let (normal_mode, multiply) = (BlendMode::Normal, BlendMode::Multiply);
    for (n, opacity, blend, isolate, fills) in [
        (isolated(multiplied()), 0.5, normal_mode, false, normal_mode),
        (screen(isolated(multiplied())), 0.5, BlendMode::Screen, false, normal_mode),
        (isolated(multiplied_fill.clone()), 1.0, normal_mode, false, normal_mode),
        (isolated(two_fills.clone()), 1.0, normal_mode, true, multiply),
        (isolated(overprinting), 1.0, normal_mode, true, multiply),
        (multiplied_fill.clone(), 1.0, normal_mode, false, multiply),
        (isolated_path.clone(), 1.0, normal_mode, false, normal_mode),
        (screen(isolated_path.clone()), 1.0, BlendMode::Screen, false, normal_mode),
        (instance, 1.0, normal_mode, false, normal_mode),
        (with_shadow("multiply"), 1.0, normal_mode, false, normal_mode),
        (isolated(with_shadow("multiply")), 1.0, normal_mode, true, normal_mode),
        (isolated(with_shadow("normal")), 1.0, normal_mode, false, normal_mode),
        (shape, 1.0, normal_mode, false, normal_mode),
        (moved_shape, 1.0, normal_mode, false, normal_mode),
    ] {
        let g = with_effect(Node::group(NodeId(10), vec![Arc::new(n)]), effect("pathfinder.divide", serde_json::json!({})));
        let out = pathfinder_children(None, &g, Some(&hook)).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!((out[0].opacity, out[0].blend, out[0].isolate), (opacity, blend, isolate));
        let got: Vec<_> = out[0].appearance.items.iter().filter(|i| paints(i)).map(AppearanceItem::blend).collect();
        assert_ne!(got.len(), 0);
        assert!(got.iter().all(|b| *b == fills), "{got:?}, not {fills:?}");
    }
    // Outline draws the edges in the paint of the fill, without its shadow.
    for (n, stroke) in
        [(multiplied_fill.clone(), multiply), (isolated(multiplied_fill.clone()), normal_mode), (isolated(with_shadow("multiply")), normal_mode)]
    {
        let g = with_effect(Node::group(NodeId(10), vec![Arc::new(n)]), effect("pathfinder.outline", serde_json::json!({})));
        let out = pathfinder_children(None, &g, None).unwrap();
        assert_ne!(out.len(), 0);
        for edge in &out {
            assert_eq!((edge.isolate, edge.appearance.items[0].blend()), (false, stroke));
        }
    }
    // With the fill of a group further out, on the same path, above the contents.
    let mut on_opaque = (*sq(1, 0.0, Color::BLACK)).clone();
    on_opaque.appearance.items.extend(multiplied_fill.appearance.items.clone());
    // An isolated path of two opaque fills, red below black in Multiply, at 50% and in Screen.
    let mut covering = (*sq(1, 0.0, Color::rgb(1.0, 0.0, 0.0))).clone();
    let mut top = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)));
    item_drawn_in(&mut top, 1.0, multiply);
    covering.appearance.items.push(top);
    covering.isolate = true;
    let mut faded = covering.clone();
    faded.opacity = 0.5;
    let normal = |opacity: f32| (opacity, BlendMode::Normal);
    for (member, want) in [
        // The top fill is in Normal mode here, so the fill it hides does not show through it.
        (faded, vec![normal(0.5), normal(1.0)]),
        (screen(covering.clone()), vec![(1.0, BlendMode::Screen), normal(1.0)]),
        (covering, vec![normal(1.0), (1.0, multiply), normal(1.0)]),
        (isolated(multiplied()), vec![normal(0.5), normal(1.0)]),
        (isolated_path, vec![normal(0.5), normal(1.0)]),
        (isolated(two_fills), vec![normal(0.5), normal(0.5), normal(1.0)]),
        // Nothing below the member shows through its opaque fill.
        (isolated(on_opaque), vec![normal(1.0), (0.5, BlendMode::Multiply), normal(1.0)]),
    ] {
        let mut filled = with_green_fill(Node::group(NodeId(13), vec![Arc::new(member)]));
        filled.appearance.set_contents_at(0);
        let out = operands(&filled, None);
        assert_eq!(out.len(), 1);
        assert!(!out[0].isolate);
        let got: Vec<_> = out[0].appearance.items.iter().map(|i| (i.opacity(), i.blend())).collect();
        assert_eq!(got, want, "the member's fills, then the group's");
        if got.len() == 2 {
            assert_eq!(out[0].appearance.items[0].paint().color(), Some(Color::BLACK), "the member's top fill");
        }
    }
}

/// The opacity and blend mode of a group inside a symbol's art are on its paths, with those of the
/// instance.
#[test]
fn a_group_in_a_symbol_has_its_transparency_and_that_of_the_instance() {
    let hook = |n: &Node| {
        matches!(n.kind, NodeKind::SymbolInstance { .. })
            .then(|| Node::group(n.id, vec![Arc::new(half(Node::group(NodeId(12), vec![sq(4, 0.0, Color::BLACK)])))]))
    };
    let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "s".into(), xf: craft_geom::Affine::IDENTITY });
    let moved = with_effect(instance.clone(), effect("distort.transform", serde_json::json!({"moveH": 5})));
    for n in [instance, moved] {
        for (n, want) in [(n.clone(), 0.5), (half(n), 0.25)] {
            let got: Vec<_> = operands(&n, Some(&hook)).iter().map(|l| (l.id, l.opacity, l.blend)).collect();
            assert_eq!(got, [(NodeId(4), want, BlendMode::Multiply)]);
        }
    }
}

/// The pieces of Divide and the result of Add have the opacity and blend mode of the nested group
/// that they take their paint from, multiplied by the opacity of the member.
#[test]
fn the_results_of_an_operation_have_the_transparency_of_a_nested_group() {
    let results = |id: &str, front: Node| {
        let g = with_effect(Node::group(NodeId(10), vec![sq(1, 0.0, Color::BLACK), Arc::new(front)]), effect(id, serde_json::json!({})));
        let mut got: Vec<_> = pathfinder_children(None, &g, None).unwrap().iter().map(|n| (n.id, n.opacity, n.blend)).collect();
        got.sort_by_key(|(id, ..)| *id);
        got
    };
    let (back, multiply) = ((NodeId(1), 1.0, BlendMode::Normal), BlendMode::Multiply);
    let member = sq(2, 5.0, Color::rgb(1.0, 0.0, 0.0));
    let mut faded = (*member).clone();
    faded.opacity = 0.5;
    for (member, opacity) in [(member, 0.5), (Arc::new(faded), 0.25)] {
        let nested = half(Node::group(NodeId(11), vec![member]));
        let front = (NodeId(2), opacity, multiply);
        assert_eq!(results("pathfinder.divide", nested.clone()), [back, front, front]);
        assert_eq!(results("pathfinder.add", nested), [front]);
    }
}

/// Where a nested group is in front, the faces of Hard Mix and Soft Mix have the opacity and blend mode
/// of the group and of its front member. Where its own fill is in front on a path of its own, they have
/// those of the group alone.
#[test]
fn mixes_have_the_transparency_of_a_nested_group() {
    let cyan = (NodeId(1), 1.0, BlendMode::Normal);
    let plain = Node::group(NodeId(11), vec![sq(2, 5.0, Color::BLACK)]);
    let mut faded = plain.clone();
    faded.children_mut().unwrap()[0] = Arc::new(half((*sq(2, 5.0, Color::BLACK)).clone()));
    // The effect of the member moves its shape off the one that the fill paints.
    let offset = with_effect((*bare_sq(2, 5.0)).clone(), effect("path.offsetPath", serde_json::json!({"offset": 1})));
    let mut filled = with_green_fill(Node::group(NodeId(11), vec![Arc::new(half(offset))]));
    filled.appearance.items.iter_mut().for_each(|i| item_drawn_in(i, 0.25, BlendMode::Screen));
    filled.appearance.set_contents_at(0);
    let filled = half(filled);
    let up = || effect("distort.transform", serde_json::json!({"moveV": 1}));
    let nudged = with_effect(Node::group(NodeId(12), vec![Arc::new(with_effect(filled.clone(), up()))]), up());
    for id in ["pathfinder.hardMix", "pathfinder.softMix"] {
        for (n, opacity) in [(plain.clone(), 0.5), (faded.clone(), 0.25)] {
            let front = (NodeId(2), opacity, BlendMode::Multiply);
            assert_eq!(mixed_faces(id, half(n)), [cyan, front, front], "{id}");
        }
        for n in [filled.clone(), nudged.clone()] {
            let got = mixed_faces(id, n);
            let of_fill: Vec<_> = got.iter().filter(|(object, ..)| *object == NodeId(11)).collect();
            assert!(of_fill.len() >= 2, "{id}: {got:?}");
            for (_, opacity, blend) in of_fill {
                assert_eq!((*opacity, *blend), (0.5, BlendMode::Multiply), "{id}: {got:?}");
            }
        }
    }
}

/// A nested operation past the budget takes part as its members, each with the opacity and blend mode
/// of the nested group once.
#[test]
fn the_members_of_a_nested_group_past_its_budget_have_its_transparency() {
    let out = operands(&half(crossing_bars(130, "pathfinder.divide")), None);
    assert_eq!(out.len(), 260);
    for l in &out {
        assert_eq!((l.opacity, l.blend), (0.5, BlendMode::Multiply));
    }
}

/// The opacity and blend mode of a nested group or layer with a fill of its own apply once to the
/// paths that it takes part as, over all the fills of a path together: a member's shape and a path
/// of the group's fill. So they do with a Transform effect on the group or around it, in a group
/// like it, whose fill does not take them, when the group is the art of an instance, and in a mix.
#[test]
fn a_nested_groups_own_transparency_is_once_on_each_of_its_paths() {
    type Look = (f32, BlendMode);
    // The transparency of each path and of each of its fills.
    let look = |n: &Node, hook: Option<OutlineHook>| -> Vec<(NodeId, Look, Vec<Look>)> {
        let fills = |l: &Node| l.appearance.items.iter().filter(|i| paints(i)).map(|i| (i.opacity(), i.blend())).collect();
        operands(n, hook).iter().map(|l| (l.id, (l.opacity, l.blend), fills(l))).collect()
    };
    let moved = || effect("distort.transform", serde_json::json!({"moveH": 20}));
    let (plain, once) = ((1.0, BlendMode::Normal), (0.5, BlendMode::Multiply));
    let filled = |member: Arc<Node>| half(with_green_fill(Node::group(NodeId(11), vec![member])));
    let mut layer = half(with_green_fill(Node::layer(NodeId(11), "Layer", vectorcraft_doc::LayerColor::Preset(0))));
    layer.children_mut().unwrap().push(bare_sq(1, 0.0));
    let away = Arc::new(with_effect((*sq(1, 0.0, Color::BLACK)).clone(), moved()));
    let around = |member: Arc<Node>| half(with_green_fill(Node::group(NodeId(12), vec![Arc::new(filled(member))])));
    let in_moved = with_effect(Node::group(NodeId(12), vec![Arc::new(filled(sq(1, 0.0, Color::BLACK)))]), moved());
    for (name, n, want) in [
        ("an unfilled member", filled(bare_sq(1, 0.0)), vec![(NodeId(1), once, vec![plain])]),
        ("a filled member", filled(sq(1, 0.0, Color::BLACK)), vec![(NodeId(1), once, vec![plain, plain])]),
        ("a layer", layer, vec![(NodeId(1), once, vec![plain])]),
        ("a member that an effect moves", filled(away), vec![(NodeId(1), once, vec![plain]), (NodeId(11), once, vec![plain])]),
        ("a group that an effect moves", with_effect(filled(bare_sq(1, 0.0)), moved()), vec![(NodeId(1), once, vec![plain])]),
        ("a group in one that an effect moves", in_moved, vec![(NodeId(1), once, vec![plain, plain])]),
        ("a group like it around", around(bare_sq(1, 0.0)), vec![(NodeId(1), once, vec![once, plain])]),
        // The fill of the inner group hides that of the member, which must not show through it.
        ("a filled member with a group like it around", around(sq(1, 0.0, Color::BLACK)), vec![(NodeId(1), once, vec![once, plain])]),
    ] {
        assert_eq!(look(&n, None), want, "{name}");
    }

    let hook = |n: &Node| matches!(n.kind, NodeKind::SymbolInstance { .. }).then(|| filled(bare_sq(1, 0.0)));
    let instance = half(Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "s".into(), xf: craft_geom::Affine::IDENTITY }));
    for n in [instance.clone(), with_effect(instance, moved())] {
        assert_eq!(look(&n, Some(&hook)), [(NodeId(1), once, vec![plain])], "the art of an instance");
    }

    // A face of a mix has it too where the group's fill is in front on a path of its own.
    let member = Arc::new(with_effect((*bare_sq(2, 0.0)).clone(), moved()));
    for id in ["pathfinder.hardMix", "pathfinder.softMix"] {
        assert_eq!(mixed_faces(id, filled(member.clone())), [(NodeId(2), 0.5, BlendMode::Multiply), (NodeId(11), 0.5, BlendMode::Multiply)], "{id}");
    }
}

/// A group's own fill does not paint the art of a symbol instance in it, at any depth of plain
/// groups, with a Transform effect on the instance or without one: the canvas leaves it out
/// ([`member_shapes`]). The fill is above the contents, so the squares it paints come last.
#[test]
fn a_nested_groups_own_fill_leaves_symbol_instances_as_they_are() {
    let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "s".into(), xf: craft_geom::Affine::IDENTITY });
    let moved = with_effect(instance.clone(), effect("distort.transform", serde_json::json!({"moveH": 5})));
    let hook = |n: &Node| {
        matches!(n.kind, NodeKind::SymbolInstance { .. })
            .then(|| Node::group(n.id, vec![sq(4, 20.0, Color::rgb(1.0, 0.0, 0.0)), sq(5, 40.0, Color::BLACK)]))
    };
    for n in [instance, moved] {
        let n = Arc::new(n);
        for inner in [n.clone(), Arc::new(Node::group(NodeId(12), vec![n]))] {
            let g = with_green_fill(Node::group(NodeId(11), vec![sq(1, 0.0, Color::BLACK), inner, sq(2, 60.0, Color::BLACK)]));
            assert_eq!(member_shapes(None, &g).len(), 2, "the canvas paints the two squares");
            let out = operands(&g, Some(&hook));
            let got: Vec<(NodeId, usize)> = out.iter().map(|l| (l.id, l.appearance.items.iter().filter(|i| paints(i)).count())).collect();
            assert_eq!(got, [(NodeId(4), 1), (NodeId(5), 1), (NodeId(1), 2), (NodeId(2), 2)]);
        }
    }
}

/// Gives an instance of the symbol "holder" as [`filled_group_with_instance`] and one of any
/// other symbol as the red square 7.
fn holder_hook(n: &Node) -> Option<Node> {
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return None };
    let art = if symbol == "holder" { filled_group_with_instance() } else { sq(7, 20.0, Color::rgb(1.0, 0.0, 0.0)) };
    Some(Node::group(n.id, vec![art]))
}

/// A group with a green fill of its own over the black square 6 and an instance of "square".
fn filled_group_with_instance() -> Arc<Node> {
    let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "square".into(), xf: craft_geom::Affine::IDENTITY });
    Arc::new(with_green_fill(Node::group(NodeId(11), vec![sq(6, 0.0, Color::BLACK), Arc::new(instance)])))
}

/// The id of each path that `n` takes part as and the number of fills and strokes that paint it.
fn painted_leaves(n: &Node) -> Vec<(NodeId, usize)> {
    operands(n, Some(&holder_hook)).iter().map(|l| (l.id, l.appearance.items.iter().filter(|i| paints(i)).count())).collect()
}

/// The own fill of a group inside a symbol's art, a blend or a group with a geometry effect does not
/// paint the instance of another symbol in that group: the canvas leaves it out ([`member_shapes`]).
#[test]
fn a_filled_group_in_a_symbol_or_a_live_object_leaves_the_instances_in_it_as_they_are() {
    let moved = || effect("distort.transform", serde_json::json!({"moveH": 5}));
    let filled = filled_group_with_instance();
    assert_eq!(member_shapes(None, &filled).len(), 1, "the canvas paints the square");
    let holder = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "holder".into(), xf: craft_geom::Affine::IDENTITY });
    let blend = Node::new(NodeId(4), NodeKind::Blend { children: vec![filled.clone()], spec: Default::default() });
    for (name, n) in [
        ("an instance", holder.clone()),
        ("an instance with an effect", with_effect(holder, moved())),
        ("a blend", blend),
        ("a group with an effect", with_effect((*filled).clone(), moved())),
    ] {
        let n = Node::group(NodeId(12), vec![Arc::new(n)]);
        assert_eq!(painted_leaves(&n), [(NodeId(7), 1), (NodeId(6), 2)], "{name}");
    }
    // Inside another group with an effect, the fill is art of its own, over the square alone.
    let inner = with_effect((*filled).clone(), moved());
    let outer = with_effect(Node::group(NodeId(12), vec![Arc::new(inner)]), moved());
    assert_eq!(painted_leaves(&outer), [(NodeId(6), 1), (NodeId(7), 1), (NodeId(11), 1)]);
}

/// `content` in an envelope with an Arc warp.
fn in_an_envelope(content: Arc<Node>) -> Node {
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
    let kind = EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
    let envelope = NodeKind::Envelope {
        content: vec![content],
        kind: Box::new(kind),
        frame: Box::new(craft_geom::Affine::IDENTITY),
        options: EnvelopeOptions::default(),
        fidelity: 50.0,
        editing: false,
    };
    Node::new(NodeId(4), envelope)
}

/// An envelope distorts the art of the instances in it, so the own fill of a group in the envelope
/// paints that art too, as on the canvas.
#[test]
fn a_filled_group_in_an_envelope_paints_the_instances_in_it() {
    assert_eq!(painted_leaves(&in_an_envelope(filled_group_with_instance())), [(NodeId(6), 2), (NodeId(7), 2)]);
}

/// The same for an instance in the art of another symbol, also when the hook gives the art of the
/// inner instance as a path and not as a group.
#[test]
fn a_filled_group_in_an_envelope_paints_the_nested_instances_in_it() {
    let instance =
        |id: u64, symbol: &str| Arc::new(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: craft_geom::Affine::IDENTITY }));
    let filled = Arc::new(with_green_fill(Node::group(NodeId(11), vec![sq(6, 0.0, Color::BLACK), instance(3, "outer")])));
    for grouped in [true, false] {
        let hook = |n: &Node| {
            let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return None };
            let square = sq(7, 20.0, Color::rgb(1.0, 0.0, 0.0));
            Some(match (symbol.as_str(), grouped) {
                ("outer", _) => Node::group(n.id, vec![instance(5, "inner")]),
                (_, true) => Node::group(n.id, vec![square]),
                (_, false) => (*square).clone(),
            })
        };
        let got: Vec<(NodeId, usize)> = operands(&in_an_envelope(filled.clone()), Some(&hook))
            .iter()
            .map(|l| (l.id, l.appearance.items.iter().filter(|i| paints(i)).count()))
            .collect();
        assert_eq!(got, [(NodeId(6), 2), (NodeId(7), 2)], "the inner art as a group: {grouped}");
    }
}

/// The own fill of a group around an envelope, or around a group with a Pathfinder effect, does not
/// paint the instances in there: the canvas leaves them out ([`member_shapes`]).
#[test]
fn a_groups_own_fill_leaves_the_instances_deeper_inside_as_they_are() {
    let instance = || Arc::new(Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "square".into(), xf: craft_geom::Affine::IDENTITY }));
    let in_envelope = in_an_envelope(Arc::new(Node::group(NodeId(12), vec![sq(6, 0.0, Color::BLACK), instance()])));
    let divided =
        with_effect(Node::group(NodeId(12), vec![sq(6, 0.0, Color::BLACK), instance()]), effect("pathfinder.divide", serde_json::json!({})));
    for (name, n) in [("an envelope", in_envelope), ("an operation", divided)] {
        let filled = with_green_fill(Node::group(NodeId(11), vec![Arc::new(n)]));
        assert_eq!(member_shapes(None, &filled).len(), 1, "{name}: the canvas paints the square");
        let got = painted_leaves(&filled);
        let of = |id: u64| got.iter().filter(|(i, _)| *i == NodeId(id)).map(|(_, n)| *n).collect::<Vec<_>>();
        assert_eq!(of(7), [1], "{name}: {got:?}");
        assert_eq!(got.iter().map(|(_, n)| n).sum::<usize>(), 3, "{name}, the black square, the green fill over it and the instance: {got:?}");
    }
}

/// `n`, a group with one fill or stroke of its own, with that below or above its contents.
fn with_item_slots(n: &Node) -> [Node; 2] {
    [1, 0].map(|slot| {
        let mut n = n.clone();
        n.appearance.set_contents_at(slot);
        n
    })
}

/// A nested group's own fill takes part where the canvas paints it: on the members' own paths, not
/// where the geometry and Pathfinder effects of the members put them. The members take part as their
/// effects draw them. Subtract with such a group in front cuts away both.
#[test]
fn a_nested_groups_own_fill_takes_part_on_the_members_own_paths() {
    let moved = || effect("distort.transform", serde_json::json!({"moveH": 20}));
    let object = Arc::new(with_effect((*sq(2, 0.0, Color::BLACK)).clone(), moved()));
    let plain = |id: u64, members: Vec<Arc<Node>>| Node::group(NodeId(id), members);
    let cut = with_effect(plain(12, vec![sq(2, 0.0, Color::BLACK), sq(3, 5.0, Color::BLACK)]), effect("pathfinder.subtract", serde_json::json!({})));
    let mut fill_moved = with_green_fill(plain(11, vec![sq(2, 0.0, Color::BLACK)]));
    fill_moved.appearance.items[0].effects_mut().push(moved());
    // The black shape draws from 20 to 30, and the fill paints 0 to 10.
    for (name, n, gone) in [
        ("a fill's effect", with_green_fill(plain(11, vec![sq_with_fill_effect(2, 0.0, moved())])), 200.0),
        ("an object's effect", with_green_fill(plain(11, vec![object.clone()])), 200.0),
        ("a group deeper", with_green_fill(plain(11, vec![Arc::new(plain(12, vec![object]))])), 200.0),
        // The operation leaves 0 to 5, and the fill paints 0 to 15.
        ("an operation", with_green_fill(plain(11, vec![Arc::new(cut)])), 150.0),
        // The fill draws from 20 to 30, and the black square stays.
        ("the group's fill's effect", fill_moved, 200.0),
    ] {
        for n in with_item_slots(&n) {
            let back = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 10.0)), black());
            let (got, _) = combined(vec![Arc::new(back), Arc::new(n)], "pathfinder.subtract");
            assert!((got - (400.0 - gone)).abs() < 0.01, "{name}: {got}, not {}", 400.0 - gone);
        }
    }
}

/// The color and area of each piece that Divide with Remove Unpainted Artwork leaves of `n`.
fn painted_pieces(n: Node) -> Vec<(Color, f64)> {
    let g = with_effect(Node::group(NodeId(10), vec![Arc::new(n)]), effect("pathfinder.divide", serde_json::json!({"removeUnpainted": true})));
    let out = pathfinder_children(None, &g, None).unwrap();
    out.iter().map(|n| (top_painting_fill(&n.appearance).unwrap().paint().color().unwrap(), area(n))).collect()
}

/// Divide with Remove Unpainted Artwork keeps the piece that a nested group's own fill paints, where
/// it paints it, and none where an effect moves an unpainted member to.
#[test]
fn divide_keeps_the_fill_of_a_group_whose_member_an_effect_moves() {
    let green = Color::rgb(0.0, 1.0, 0.0);
    for by in [5.0, 30.0] {
        let member = with_effect((*bare_sq(2, 0.0)).clone(), effect("distort.transform", serde_json::json!({"moveH": by})));
        for n in with_item_slots(&with_green_fill(Node::group(NodeId(11), vec![Arc::new(member)]))) {
            let got = painted_pieces(n);
            assert_ne!(got.len(), 0, "moved by {by}");
            for (color, _) in &got {
                assert_eq!(*color, green, "moved by {by}: {got:?}");
            }
            let total: f64 = got.iter().map(|(_, a)| a).sum();
            assert!((total - 100.0).abs() < 0.01, "moved by {by}: {got:?}");
        }
    }
}

/// The own fill of a nested clipping group takes part in its clipping path, not on the whole members.
#[test]
fn a_nested_clipping_groups_own_fill_takes_part_in_its_clipping_path() {
    let green = Color::rgb(0.0, 1.0, 0.0);
    let clipped = Node::new(NodeId(11), NodeKind::Group { children: vec![bare_sq(1, 0.0), bare_sq(2, 5.0)], clip: true });
    for n in with_item_slots(&with_green_fill(clipped)) {
        let got = painted_pieces(n);
        assert_ne!(got.len(), 0);
        for (color, _) in &got {
            assert_eq!(*color, green, "{got:?}");
        }
        let total: f64 = got.iter().map(|(_, a)| a).sum();
        assert!((total - 100.0).abs() < 0.01, "{got:?}");
    }
}

/// `n` with one 2 pt stroke of its own, in black.
fn with_black_stroke(mut n: Node) -> Node {
    n.appearance.items = vec![AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 2.0))];
    n
}

/// A nested group's own stroke does not cover or replace the fill of a member, or of an object behind
/// the group, when the stroke and the member have different shapes because an effect moves the member
/// or reshapes the stroke. The stroke then takes no part.
#[test]
fn a_nested_groups_own_stroke_keeps_the_fills_of_its_members() {
    let red = Color::rgb(1.0, 0.0, 0.0);
    let moved = || effect("distort.transform", serde_json::json!({"moveH": 5}));
    let group = |member: Arc<Node>| with_black_stroke(Node::group(NodeId(11), vec![member]));
    let stroke_with = |e: Effect| {
        let mut n = group(sq(2, 0.0, red));
        n.appearance.items[0].effects_mut().push(e);
        n
    };
    for (name, n) in [
        ("a moved member", group(Arc::new(with_effect((*sq(2, 0.0, red)).clone(), moved())))),
        ("a moved fill", {
            let mut member = (*sq(2, 0.0, red)).clone();
            member.appearance.items[0].effects_mut().push(moved());
            group(Arc::new(member))
        }),
        ("a moved stroke", stroke_with(moved())),
        ("an offset stroke", stroke_with(effect("path.offsetPath", serde_json::json!({"offset": 5})))),
    ] {
        for n in with_item_slots(&n) {
            let got = painted_pieces(n.clone());
            assert_ne!(got.len(), 0, "{name}");
            for (color, _) in &got {
                assert_eq!(*color, red, "{name}: {got:?}");
            }
            let total: f64 = got.iter().map(|(_, a)| a).sum();
            assert!((total - 100.0).abs() < 0.01, "{name}: {got:?}");

            let g = with_effect(Node::group(NodeId(10), vec![Arc::new(n)]), effect("pathfinder.add", serde_json::json!({})));
            let out = pathfinder_children(None, &g, None).unwrap();
            assert_eq!(out.len(), 1, "{name}");
            assert_eq!(top_painting_fill(&out[0].appearance).and_then(|i| i.paint().color()), Some(red), "{name}");
            assert!((area(&out[0]) - 100.0).abs() < 0.01, "{name}: {}", area(&out[0]));
        }
    }
    // The member draws from 20 to 30, in front of a square from 0 to 10.
    let away = with_effect((*sq(2, 0.0, red)).clone(), effect("distort.transform", serde_json::json!({"moveH": 20})));
    for n in with_item_slots(&group(Arc::new(away))) {
        let got = painted_pieces(Node::group(NodeId(12), vec![sq(1, 0.0, red), Arc::new(n)]));
        let total: f64 = got.iter().map(|(_, a)| a).sum();
        assert!((total - 200.0).abs() < 0.01, "{got:?}");
    }
}

/// On a path of its own, a nested group's fill has the group's strokes on the other side of the
/// contents with it.
#[test]
fn a_nested_groups_own_strokes_go_with_its_fill() {
    let moved = with_effect((*sq(1, 0.0, Color::BLACK)).clone(), effect("distort.transform", serde_json::json!({"moveH": 20})));
    let group = Node::group(NodeId(11), vec![Arc::new(moved)]);
    let (fill, stroke) = (with_green_fill(group.clone()).appearance.items[0].clone(), with_black_stroke(group.clone()).appearance.items[0].clone());
    // Back to front: the member is above a fill below the contents, and below one above them.
    for (items, want) in [([fill.clone(), stroke.clone()], [(NodeId(11), 2), (NodeId(1), 1)]), ([stroke, fill], [(NodeId(1), 1), (NodeId(11), 2)])] {
        let mut n = group.clone();
        n.appearance.items = items.to_vec();
        n.appearance.set_contents_at(1);
        assert_eq!(painted_leaves(&n), want);
    }
}

/// Hard Mix and Soft Mix keep the opacity and blend mode of a member whose group has a stroke of its
/// own, also with another operation or a group with a geometry effect between.
#[test]
fn mixes_keep_the_transparency_of_a_member_in_a_painted_group() {
    let mut member = (*sq(2, 5.0, Color::cmyk(0.0, 1.0, 0.0, 0.0))).clone();
    (member.opacity, member.blend) = (0.5, BlendMode::Multiply);
    let plain = Node::group(NodeId(11), vec![Arc::new(member)]);
    let added =
        with_effect(Node::group(NodeId(12), vec![Arc::new(with_black_stroke(plain.clone()))]), effect("pathfinder.add", serde_json::json!({})));
    let nudged = with_effect(Node::group(NodeId(13), vec![Arc::new(added.clone())]), effect("distort.transform", serde_json::json!({"moveV": 1})));
    for id in ["pathfinder.hardMix", "pathfinder.softMix"] {
        // The operation that is drawn on its own after a mix has them on the member's fill.
        drop(mixed_faces(id, added.clone()));
        let alone = pathfinder_children(None, &added, None).unwrap();
        assert_eq!(alone.len(), 1);
        assert_eq!((alone[0].opacity, alone[0].blend), (1.0, BlendMode::Normal));
        assert_eq!(top_painting_fill(&alone[0].appearance).map(|i| (i.opacity(), i.blend())), Some((0.5, BlendMode::Multiply)));
        for n in [plain.clone(), with_black_stroke(plain.clone()), added.clone(), nudged.clone()] {
            let got = mixed_faces(id, n);
            assert_eq!(got.len(), 3, "{id}: {got:?}");
            for (object, opacity, blend) in got {
                let want = if object == NodeId(1) { (1.0, BlendMode::Normal) } else { (0.5, BlendMode::Multiply) };
                assert_eq!((opacity, blend), want, "{id}: {object:?}");
            }
        }
    }
}

/// The opacity and blend mode of each face that the mix `id` leaves of a cyan square from 0 to 10
/// and `front`, with the id of the object that it takes them from, by id.
fn mixed_faces(id: &str, front: Node) -> Vec<(NodeId, f32, BlendMode)> {
    let g = Node::group(NodeId(10), vec![sq(1, 0.0, Color::cmyk(1.0, 0.0, 0.0, 0.0)), Arc::new(front)]);
    let out = pathfinder_children(None, &with_effect(g, effect(id, serde_json::json!({}))), None).unwrap();
    let mut got: Vec<_> = out.iter().map(|n| (n.id, n.opacity, n.blend)).collect();
    got.sort_by_key(|(id, ..)| *id);
    got
}

/// The opacity and blend mode of a fill or stroke of the front object are not on the faces of Hard
/// Mix and Soft Mix, for an object with only a stroke too, and with a stroke of the group around it.
#[test]
fn mixes_leave_out_the_transparency_of_a_members_own_fill_or_stroke() {
    let member = |stroke: bool| {
        let mut m = if stroke { with_black_stroke((*bare_sq(2, 5.0)).clone()) } else { (*sq(2, 5.0, Color::BLACK)).clone() };
        m.appearance.items.iter_mut().for_each(|i| item_drawn_in(i, 0.5, BlendMode::Multiply));
        m
    };
    for id in ["pathfinder.hardMix", "pathfinder.softMix"] {
        for stroke in [true, false] {
            let grouped = Node::group(NodeId(11), vec![Arc::new(member(stroke))]);
            for n in [member(stroke), grouped.clone(), with_black_stroke(grouped)] {
                let plain = |id: u64| (NodeId(id), 1.0, BlendMode::Normal);
                assert_eq!(mixed_faces(id, n), [plain(1), plain(2), plain(2)], "{id}, only a stroke: {stroke}");
            }
        }
    }
}

/// The own fill of a nested group gives the faces of Hard Mix and Soft Mix its color. They keep the
/// opacity and blend mode of the front member, and do not take those of that fill.
#[test]
fn mixes_keep_the_transparency_of_a_member_under_a_nested_groups_own_fill() {
    let group = |mut member: Node| {
        (member.opacity, member.blend) = (0.5, BlendMode::Multiply);
        let mut n = with_green_fill(Node::group(NodeId(11), vec![Arc::new(member)]));
        n.appearance.items.iter_mut().for_each(|i| item_drawn_in(i, 0.25, BlendMode::Screen));
        with_item_slots(&n)
    };
    let front = (NodeId(2), 0.5, BlendMode::Multiply);
    for id in ["pathfinder.hardMix", "pathfinder.softMix"] {
        for member in [bare_sq(2, 5.0), sq(2, 5.0, Color::BLACK)] {
            for n in group((*member).clone()) {
                assert_eq!(mixed_faces(id, n), [(NodeId(1), 1.0, BlendMode::Normal), front, front], "{id}");
            }
        }
    }
    // An unfilled member alone gives a face with the color of the group's fill.
    let [n, _] = group((*bare_sq(2, 20.0)).clone());
    let g = with_effect(Node::group(NodeId(10), vec![Arc::new(n)]), effect("pathfinder.hardMix", serde_json::json!({})));
    let out = pathfinder_children(None, &g, None).unwrap();
    assert_eq!(out.len(), 1);
    assert!(!out[0].appearance.fill_paint().is_none(), "{:?}", out[0]);
}

/// Where the own fill of a nested group is a path of its own in front of a member that an effect
/// reshapes, the faces of a mix are opaque and Normal, with or without a transparency on that fill.
/// The art of a painted group with one or more shapes gives the same.
#[test]
fn mixes_leave_out_the_transparency_of_a_nested_groups_fill_on_a_path_of_its_own() {
    let to_right = || effect("distort.transform", serde_json::json!({"moveH": 1}));
    let filled = |members: Vec<Arc<Node>>| {
        let mut n = with_green_fill(Node::group(NodeId(11), members));
        n.appearance.items.iter_mut().for_each(|i| item_drawn_in(i, 0.25, BlendMode::Screen));
        n.appearance.set_contents_at(0);
        n
    };
    let mut member = with_effect((*bare_sq(2, 5.0)).clone(), effect("path.offsetPath", serde_json::json!({"offset": 1})));
    (member.opacity, member.blend) = (0.5, BlendMode::Multiply);
    let around = |n: Node| with_effect(Node::group(NodeId(12), vec![Arc::new(with_effect(n, to_right()))]), to_right());
    for id in ["pathfinder.hardMix", "pathfinder.softMix"] {
        let one = around(filled(vec![bare_sq(2, 5.0)]));
        let two = around(filled(vec![bare_sq(2, 5.0), bare_sq(3, 30.0)]));
        for n in [filled(vec![Arc::new(member.clone())]), one, two] {
            let got = mixed_faces(id, n);
            let of_fill: Vec<_> = got.iter().filter(|(object, ..)| *object == NodeId(11)).collect();
            assert!(of_fill.len() >= 2, "{id}: {got:?}");
            for (_, opacity, blend) in of_fill {
                assert_eq!((*opacity, *blend), (1.0, BlendMode::Normal), "{id}: {got:?}");
            }
        }
    }
}

/// A nested mix past the budget takes part as its members, each with its opacity and blend mode on
/// its own fill and not on the stroke of the group around it. Inside a mix they stay on the member.
#[test]
fn a_nested_mix_past_its_budget_takes_part_as_its_members_as_drawn() {
    let mut member = (*sq(2, 0.0, Color::BLACK)).clone();
    (member.opacity, member.blend) = (0.5, BlendMode::Multiply);
    let mut mix = crossing_bars(130, "pathfinder.hardMix");
    mix.children_mut().unwrap().push(Arc::new(with_black_stroke(Node::group(NodeId(11), vec![Arc::new(member)]))));
    let look = |lv: Vec<Node>| {
        assert_eq!(lv.len(), 261);
        let n = lv.into_iter().find(|n| n.id == NodeId(2)).unwrap();
        assert_eq!(n.appearance.items.len(), 2);
        let fill = top_painting_fill(&n.appearance).unwrap();
        ((n.opacity, n.blend), (fill.opacity(), fill.blend()))
    };
    let (plain, own) = ((1.0, BlendMode::Normal), (0.5, BlendMode::Multiply));
    assert_eq!(look(operands(&mix, None)), (plain, own));
    let _mixing = Mixing::enter(true);
    assert_eq!(look(operands(&mix, None)), (own, plain));
}

/// A nested operation past its budget takes part by the rules of the operation around it, whichever its
/// own is, and as a group without an effect does: Add takes the art of a clip group in it whole, over the
/// clipping path, and Trim takes what the clipping path shows of it.
#[test]
fn the_operation_around_a_refused_one_takes_its_clip_groups_by_its_own_rules() {
    let rect = |id, x1| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(700.0, 100.0, x1, 150.0)), black()));
    let mut mask = (*rect(1001, 720.0)).clone();
    mask.appearance.items.clear();
    let clipped = Node::new(NodeId(1000), NodeKind::Group { children: vec![Arc::new(mask), rect(1002, 750.0)], clip: true });
    let taken = |inner: Option<&str>, outer: PathfinderOp| -> Vec<(u64, f64)> {
        let mut group = crossing_bars(130, inner.unwrap_or("pathfinder.add"));
        if inner.is_none() {
            group.appearance.effects.clear();
        }
        group.children_mut().unwrap().push(Arc::new(clipped.clone()));
        let mut out = vec![];
        operand_leaves(None, &group, None, &SymbolNodes::default(), Some(&OwnPaint::for_op(outer)), &mut out);
        assert_eq!(out.iter().filter(|l| l.id.0 < 1000).count(), 260, "{inner:?} in {outer:?}");
        out.retain(|l| l.id.0 > 1000);
        out.iter().map(|l| (l.id.0, l.geometric_bounds().unwrap().width().round())).collect()
    };
    for inner in [None, Some("pathfinder.add"), Some("pathfinder.trim"), Some("pathfinder.hardMix")] {
        assert_eq!(taken(inner, PathfinderOp::Unite), [(1001, 20.0), (1002, 50.0)], "{inner:?} in Add");
        assert_eq!(taken(inner, PathfinderOp::Trim), [(1002, 20.0)], "{inner:?} in Trim");
    }
}

/// The symbol art in a nested operation past its budget counts once, as in a group without an effect, at
/// any depth of such operations.
#[test]
fn symbols_in_refused_nested_operations_count_once() {
    let doc = doc_with_symbols(vec![("s", Node::group(NodeId(20), vec![sq(7, 0.0, Color::BLACK)]))]);
    let hook = |c: &Node| crate::outline_object(Some(&doc), c);
    let gather = |n: &Node| {
        let (nodes, mut out) = (SymbolNodes::default(), vec![]);
        let room = nodes.left();
        operand_leaves(Some(&doc), n, Some(&hook), &nodes, Some(&OwnPaint::for_op(PathfinderOp::Trim)), &mut out);
        (out.iter().filter(|l| l.id == NodeId(7)).count(), out.len(), room - nodes.left())
    };
    let (_, _, once) = gather(&instance_of(6, "s"));
    assert!(once > 0);
    let levels = 6;
    let nest = |add: bool| {
        nested_past_the_limits(levels, |id, mut members| {
            members.push(Arc::new(instance_of(6, "s")));
            let group = Node::group(NodeId(id), members);
            if add { with_effect(group, effect("pathfinder.add", serde_json::json!({}))) } else { group }
        })
    };
    let expected = (levels as usize, 199 + 2 * levels as usize, levels * once);
    assert_eq!([gather(&nest(false)), gather(&nest(true))], [expected, expected]);
}

/// The symbols in a nested operation that there is room for take part each time that the evaluation
/// comes to it with the same room.
#[test]
fn symbols_with_room_in_a_refused_nested_operation_take_part_each_time() {
    let doc = doc_with_symbols(vec![("s", Node::group(NodeId(20), vec![sq(7, 0.0, Color::BLACK)]))]);
    let hook = |c: &Node| crate::outline_object(Some(&doc), c);
    let gather = |n: &Node, room: u64| {
        let (nodes, mut out) = (SymbolNodes::default(), vec![]);
        nodes.restart_with(room);
        operand_leaves(Some(&doc), n, Some(&hook), &nodes, Some(&OwnPaint::for_op(PathfinderOp::Trim)), &mut out);
        (out.iter().filter(|l| l.id == NodeId(7)).count(), room - nodes.left())
    };
    let (shapes, once) = gather(&instance_of(6, "s"), 1000);
    assert_eq!(shapes, 1);
    let instances = (30..34).map(|id| Arc::new(instance_of(id, "s"))).collect();
    let inner = with_effect(Node::group(NodeId(11), instances), effect("pathfinder.add", serde_json::json!({})));
    let _scope = RefusedScope::enter(Some(&doc));
    let first = gather(&inner, 2 * once).0;
    assert!(first > 0);
    assert_eq!(gather(&inner, 2 * once).0, first);
}

/// The live objects in a nested operation past its budget are generated once by the budget for them, also
/// when its group has a Transform effect: as many of two blends take part as in a group without the
/// operation, with room for one of them and with room for both.
#[test]
fn a_blend_in_a_refused_nested_operation_is_charged_once() {
    use vectorcraft_doc::live::{MAX_GENERATED, with_generation_budget};

    for moved in [false, true] {
        let group = |id: &str, blends: &[u64]| {
            let mut n = crossing_bars(130, id);
            if id.is_empty() {
                n.appearance.effects.clear();
            }
            n.children_mut().unwrap().extend(blends.iter().map(|id| Arc::new(squares_blend(*id))));
            if moved { with_effect(n, moved_by_1()) } else { n }
        };
        let gather = |n: &Node, limit: usize| {
            with_generation_budget(limit, || {
                let shapes = operands(n, None).len();
                (shapes, limit - generation_left().unwrap())
            })
        };
        let (shapes, one) = gather(&group("", &[1000]), MAX_GENERATED);
        assert!(shapes > 261 && one > 0, "moved {moved}: {shapes} shapes, {one} generated");
        let pair = group("", &[1000, 2000]);
        let (both_shapes, both) = gather(&pair, MAX_GENERATED);
        assert!(both_shapes > shapes, "moved {moved}: {both_shapes} shapes");
        let refused = group("pathfinder.divide", &[1000, 2000]);
        assert_eq!(gather(&refused, one), gather(&pair, one), "moved {moved}, room for one");
        assert_eq!(gather(&refused, both), (both_shapes, both), "moved {moved}, room for both");
    }
}

/// A compound shape in a nested operation past the budget is one path with its own paint, without the
/// stroke of its Outline effect, for a mix as for the other operations and as outside such an operation.
#[test]
fn a_nested_operation_past_its_budget_takes_a_compound_shape_as_one_path() {
    let mut shape = framed_shape("pathfinder.outline", serde_json::json!({}));
    shape.id = NodeId(1000);
    // The fills and strokes on each path of the compound shape.
    let rows = |lv: Vec<Node>| -> Vec<(usize, usize)> {
        let count = |l: &Node, fill: bool| l.appearance.items.iter().filter(|i| i.is_fill() == fill && paints(i)).count();
        lv.iter().filter(|l| l.id == NodeId(1000)).map(|l| (count(l, true), count(l, false))).collect()
    };
    assert_eq!(rows(member_leaves(None, &shape, None)), [(1, 0)], "outside an operation");
    for id in ["pathfinder.divide", "pathfinder.hardMix", "pathfinder.softMix"] {
        let mut group = crossing_bars(130, id);
        group.children_mut().unwrap().push(Arc::new(shape.clone()));
        assert_eq!(rows(member_leaves(None, &group, None)), [(1, 0)], "{id}");
    }
}

/// A plain stroke of a nested group beside an offset fill on its side of the contents goes with a
/// plain fill on the other side when an effect gives the member another shape.
#[test]
fn a_nested_groups_own_stroke_goes_with_the_fill_that_it_does_not_hold_back() {
    let moved = with_effect((*bare_sq(1, 0.0)).clone(), effect("distort.transform", serde_json::json!({"moveH": 20})));
    let group = Node::group(NodeId(11), vec![Arc::new(moved)]);
    let fill = with_green_fill(group.clone()).appearance.items[0].clone();
    let stroke = with_black_stroke(group.clone()).appearance.items[0].clone();
    let mut offset = fill.clone();
    offset.effects_mut().push(effect("path.offsetPath", serde_json::json!({"offset": 5})));
    let mut n = group;
    n.appearance.items = vec![offset, stroke, fill];
    n.appearance.set_contents_at(2);
    assert_eq!(painted_leaves(&n), [(NodeId(1), 0), (NodeId(11), 1), (NodeId(11), 2)]);
}

/// A nested group's own fill with a geometry effect takes part where that effect draws it, also when
/// the group has a stroke without the effect, on either side of the contents.
#[test]
fn a_nested_groups_own_stroke_does_not_hold_back_the_effect_of_its_fill() {
    let group = Node::group(NodeId(11), vec![bare_sq(2, 0.0)]);
    let mut fill = with_green_fill(group.clone()).appearance.items[0].clone();
    fill.effects_mut().push(effect("distort.transform", serde_json::json!({"moveH": 20})));
    let stroke = with_black_stroke(group.clone()).appearance.items[0].clone();
    for (items, slot) in [([&fill, &stroke], 1), ([&stroke, &fill], 1), ([&fill, &stroke], 0), ([&fill, &stroke], 2)] {
        let mut n = group.clone();
        n.appearance.items = items.into_iter().cloned().collect();
        n.appearance.set_contents_at(slot);
        // The stroke is on the member.
        assert_eq!(painted_leaves(&n), [(NodeId(2), 1), (NodeId(11), 1)], "contents at {slot}");
        // The member cuts away 0 to 10, and the fill 20 to 30.
        let back = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 10.0)), black());
        let (got, _) = combined(vec![Arc::new(back), Arc::new(n)], "pathfinder.subtract");
        assert!((got - 200.0).abs() < 0.01, "contents at {slot}: {got}");
    }
}

/// A nested group's own stroke on the other side of the contents than its fill takes part when the
/// stroke or the fill has a geometry effect: on the member, or with the group's fill when both have
/// the same effect. A stroke with an effect that the fill does not have is on a member that has a
/// fill, so the result of Add has both.
#[test]
fn a_nested_groups_own_stroke_takes_part_beside_a_fill_when_either_has_an_effect() {
    let offset = || effect("path.offsetPath", serde_json::json!({"offset": 5}));
    let group = |member: Node, fill_offset: bool, stroke_offset: bool, stroke_above: bool| {
        let mut n = Node::group(NodeId(11), vec![Arc::new(member)]);
        let mut fill = with_green_fill(n.clone()).appearance.items[0].clone();
        let mut stroke = with_black_stroke(n.clone()).appearance.items[0].clone();
        if fill_offset {
            fill.effects_mut().push(offset());
        }
        if stroke_offset {
            stroke.effects_mut().push(offset());
        }
        n.appearance.items = if stroke_above { vec![fill, stroke] } else { vec![stroke, fill] };
        n.appearance.set_contents_at(1);
        n
    };
    let bare = (*bare_sq(1, 0.0)).clone();
    let filled = (*sq(1, 0.0, Color::BLACK)).clone();
    let moved = with_effect(bare.clone(), effect("distort.transform", serde_json::json!({"moveH": 20})));
    for stroke_above in [true, false] {
        for (name, n, want) in [
            ("an offset stroke", group(bare.clone(), false, true, stroke_above), vec![(NodeId(1), 2)]),
            ("an offset stroke on a filled member", group(filled.clone(), false, true, stroke_above), vec![(NodeId(1), 3)]),
            ("an offset stroke and a moved member", group(moved.clone(), false, true, stroke_above), vec![(NodeId(1), 0), (NodeId(11), 2)]),
            ("both offset", group(bare.clone(), true, true, stroke_above), vec![(NodeId(1), 0), (NodeId(11), 2)]),
        ] {
            assert_eq!(painted_leaves(&n), want, "{name}, above the contents: {stroke_above}");
            let g = with_effect(Node::group(NodeId(10), vec![Arc::new(n)]), effect("pathfinder.add", serde_json::json!({})));
            let out = pathfinder_children(None, &g, None).unwrap();
            assert_eq!(out.len(), 1, "{name}");
            let items = &out[0].appearance.items;
            assert!(items.iter().any(|i| !i.is_fill() && paints(i)), "{name}: a stroke in {items:?}");
            assert!(items.iter().any(|i| i.is_fill() && paints(i)), "{name}: a fill in {items:?}");
        }
        // A plain stroke is on the member and not with the group's offset fill, which it would hold back.
        assert_eq!(painted_leaves(&group(bare.clone(), true, false, stroke_above)), [(NodeId(1), 1), (NodeId(11), 1)]);
        assert_eq!(painted_leaves(&group(moved.clone(), true, false, stroke_above)), [(NodeId(1), 0), (NodeId(11), 1)]);
        // With the same effect, the stroke is with the fill and not on the filled member.
        for (stroke_offset, of_group, of_member) in [(false, 1, 2), (true, 2, 1)] {
            let mut want = vec![(NodeId(11), of_group), (NodeId(1), of_member)];
            if !stroke_above {
                want.reverse();
            }
            assert_eq!(painted_leaves(&group(filled.clone(), true, stroke_offset, stroke_above)), want);
        }
    }
}

/// The members of a nested group with a stroke of its own that have no fill, with a stroke of their
/// own or without one, do not hide the fill of a member under them, as on the canvas.
#[test]
fn a_nested_groups_own_stroke_keeps_the_fill_under_a_member_without_one() {
    let red = Color::rgb(1.0, 0.0, 0.0);
    let stroked = Arc::new(with_black_stroke((*bare_sq(2, 5.0)).clone()));
    let g = with_black_stroke(Node::group(NodeId(11), vec![sq(1, 0.0, red), stroked, bare_sq(3, 5.0)]));
    let [below, above] = with_item_slots(&g);
    // The strokes are in the order of the canvas: the group's below or above the member's own.
    assert_eq!(painted_leaves(&below), [(NodeId(3), 1), (NodeId(2), 2), (NodeId(1), 2)]);
    assert_eq!(painted_leaves(&above), [(NodeId(2), 2), (NodeId(3), 1), (NodeId(1), 2)]);
    for n in [below, above] {
        let got = painted_pieces(n);
        assert_ne!(got.len(), 0);
        for (color, _) in &got {
            assert_eq!(*color, red, "{got:?}");
        }
        let total: f64 = got.iter().map(|(_, a)| a).sum();
        assert!((total - 100.0).abs() < 0.01, "{got:?}");
    }
}

/// Crop cuts to the frontmost object, also when that object is in a nested group with a fill of its
/// own and has none itself.
#[test]
fn crop_cuts_to_the_front_member_of_a_filled_group() {
    let back = || Arc::new(Node::path(NodeId(9), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 10.0)), black()));
    let stroked = Arc::new(with_black_stroke((*bare_sq(2, 5.0)).clone()));
    let moved = Arc::new(with_effect((*bare_sq(2, 0.0)).clone(), effect("distort.transform", serde_json::json!({"moveH": 5}))));
    for (name, front) in [("a member without paint", bare_sq(2, 5.0)), ("a stroked member", stroked), ("a moved member", moved)] {
        for n in with_item_slots(&with_green_fill(Node::group(NodeId(11), vec![sq(1, 0.0, Color::BLACK), front]))) {
            let deeper = Node::group(NodeId(12), vec![Arc::new(n.clone())]);
            let filled = with_green_fill(deeper.clone());
            for n in [n, deeper, filled] {
                let (got, bounds) = combined(vec![back(), Arc::new(n.clone())], "pathfinder.crop");
                let b = bounds.unwrap();
                assert!((got - 100.0).abs() < 0.01 && (b.x0 - 5.0).abs() < 0.01 && (b.x1 - 15.0).abs() < 0.01, "{name}: {got} {b:?}");
                // With an object in front of the group, that object is the one.
                let (got, bounds) = combined(vec![back(), Arc::new(n), sq(3, 2.0, Color::BLACK)], "pathfinder.crop");
                let b = bounds.unwrap();
                assert!((got - 100.0).abs() < 0.01 && (b.x0 - 2.0).abs() < 0.01 && (b.x1 - 12.0).abs() < 0.01, "{name}: {got} {b:?}");
            }
        }
    }
}

/// Crop leaves nothing when the effects of the frontmost object leave nothing of it, in a nested group
/// with a fill of its own or in front of that group. Behind another object, it does not count.
#[test]
fn crop_leaves_nothing_when_effects_empty_the_front_member() {
    let back = Arc::new(Node::path(NodeId(9), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 10.0)), black()));
    let inset = || effect("path.offsetPath", serde_json::json!({"offset": -10}));
    let object = Arc::new(with_effect((*sq(3, 20.0, Color::BLACK)).clone(), inset()));
    let group = |front: Option<Arc<Node>>| {
        let members = [sq(1, 0.0, Color::BLACK), bare_sq(2, 5.0)].into_iter().chain(front).collect();
        with_green_fill(Node::group(NodeId(11), members))
    };
    for empty in [object, sq_with_fill_effect(3, 20.0, inset())] {
        // The fill of a group of that object alone is no object to cut to.
        let alone = Arc::new(with_green_fill(Node::group(NodeId(12), vec![empty.clone()])));
        for (name, filled, front) in [
            ("in the group", group(Some(empty.clone())), None),
            ("in front of it", group(None), Some(empty)),
            ("in a filled group in front of it", group(None), Some(alone)),
        ] {
            for n in with_item_slots(&filled) {
                let mut members: Vec<Arc<Node>> = [back.clone(), Arc::new(n)].into_iter().chain(front.clone()).collect();
                assert_eq!(combined(members.clone(), "pathfinder.crop"), (0.0, None), "{name}");
                members.push(sq(4, 5.0, Color::BLACK));
                let (got, bounds) = combined(members, "pathfinder.crop");
                let b = bounds.unwrap();
                assert!((got - 100.0).abs() < 0.01 && (b.x0 - 5.0).abs() < 0.01 && (b.x1 - 15.0).abs() < 0.01, "{name}: {got} {b:?}");
            }
        }
    }
}

/// When members have the same path, a nested group's own fill takes part once for each: on the
/// leaves that have that path, and on paths of its own for the members that an effect moves. A leaf
/// more than that, from a symbol instance, is left without the fill: the front one when the fill is
/// below the contents, and the back one when it is above them.
#[test]
fn a_nested_groups_own_fill_counts_the_members_with_the_same_path() {
    let moved = with_effect((*sq(2, 0.0, Color::BLACK)).clone(), effect("distort.transform", serde_json::json!({"moveH": 20})));
    let two = with_green_fill(Node::group(NodeId(11), vec![sq(1, 0.0, Color::BLACK), Arc::new(moved)]));
    let [below, above] = with_item_slots(&two);
    assert_eq!(painted_leaves(&below), [(NodeId(11), 1), (NodeId(1), 2), (NodeId(2), 1)]);
    assert_eq!(painted_leaves(&above), [(NodeId(2), 1), (NodeId(1), 2), (NodeId(11), 1)]);

    let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "square".into(), xf: craft_geom::Affine::IDENTITY });
    let same = with_green_fill(Node::group(NodeId(11), vec![sq(1, 20.0, Color::BLACK), Arc::new(instance)]));
    let [below, above] = with_item_slots(&same);
    assert_eq!(painted_leaves(&below), [(NodeId(1), 2), (NodeId(7), 1)]);
    assert_eq!(painted_leaves(&above), [(NodeId(1), 1), (NodeId(7), 2)]);
}

/// A nested group's own fill takes part on the characters of type in it: on each run, or on all of
/// them as one path when the type has a fill of its own above its characters.
#[test]
fn a_nested_groups_own_fill_takes_part_on_the_runs_of_type() {
    if skip_without_craft_fonts() {
        return;
    }
    let (blue, green, red) = (Color::rgb(0.0, 0.0, 1.0), Color::rgb(0.0, 1.0, 0.0), Color::rgb(1.0, 0.0, 0.0));
    let style = |color: Color| CharStyle { size: 40.0, fill: Paint::solid(color), ..Default::default() };
    let mut text = TextObject::point(Point::new(5.0, 60.0), "H", style(Color::BLACK));
    text.runs.push(vectorcraft_doc::TextRun::new("O", style(blue)));
    let plain = Node::new(NodeId(3), NodeKind::Text(Box::new(text)));
    let mut filled = plain.clone();
    filled.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(red)))];
    for (n, want) in [(plain, vec![vec![green, Color::BLACK], vec![green, blue]]), (filled, vec![vec![Color::BLACK], vec![blue], vec![green, red]])] {
        let [below, _] = with_item_slots(&with_green_fill(Node::group(NodeId(11), vec![Arc::new(n)])));
        assert_eq!(member_shapes(None, &below).len(), 1, "the canvas paints the characters as one shape");
        let got: Vec<Vec<Color>> = operands(&below, crate::text_outliner())
            .iter()
            .map(|l| l.appearance.items.iter().filter(|i| paints(i)).filter_map(|i| i.paint().color()).collect())
            .collect();
        assert_eq!(got, want, "back to front, and bottom to top on each");
    }
}

/// A nested group's own fill below its contents does not cover a filled member under one without a
/// fill, with a stroke of the group above them or not, and a fill above the contents covers a member
/// that an effect moves over it.
#[test]
fn a_nested_groups_own_fill_is_below_or_above_all_its_members() {
    let (blue, green) = (Color::rgb(0.0, 0.0, 1.0), Color::rgb(0.0, 1.0, 0.0));
    let moved = with_effect((*sq(2, 20.0, blue)).clone(), effect("distort.transform", serde_json::json!({"moveH": -15})));
    let [below, _] = with_item_slots(&with_green_fill(Node::group(NodeId(11), vec![sq(1, 0.0, blue), bare_sq(2, 5.0)])));
    let [_, above] = with_item_slots(&with_green_fill(Node::group(NodeId(11), vec![sq(1, 0.0, Color::BLACK), Arc::new(moved)])));
    let mut both = below.clone();
    both.appearance.items.extend(with_black_stroke(Node::group(NodeId(0), vec![])).appearance.items.iter().cloned());
    let stroked = Arc::new(with_black_stroke((*bare_sq(2, 5.0)).clone()));
    let [over_stroke, _] = with_item_slots(&with_green_fill(Node::group(NodeId(11), vec![sq(1, 0.0, blue), stroked])));
    // The blue square from 0 to 10, and the green fill from 10 to 15.
    // The green fill from 0 to 10 and from 20 to 30, and the moved blue square from 10 to 15.
    for (n, want_blue, want_green) in [(below, 100.0, 50.0), (both, 100.0, 50.0), (over_stroke, 100.0, 50.0), (above, 50.0, 200.0)] {
        let got = painted_pieces(n);
        for (color, want) in [(blue, want_blue), (green, want_green)] {
            let sum: f64 = got.iter().filter(|(c, _)| *c == color).map(|(_, a)| a).sum();
            assert!((sum - want).abs() < 0.01, "{color:?}: {sum}, not {want}: {got:?}");
        }
    }
}

/// [`add_own_paint`] compares a path only with those of the same key, so paths that share their number
/// of anchors and their ends have different keys, also when only a handle differs. Equal ones have the
/// same key, a negative zero included.
#[test]
fn different_paths_with_the_same_ends_have_different_shape_keys() {
    use craft_geom::{Anchor, SubPath};
    let path = |y: f64, handle: f64| {
        let mut anchors = [(0.0, 0.0), (5.0, y), (10.0, 0.0)].map(|(x, y)| Anchor::corner(Point::new(x, y)));
        anchors[1].h_out = Point::new(5.0, handle);
        PathData::new(vec![SubPath::new(anchors.to_vec(), true)])
    };
    let keys: std::collections::HashSet<u64> = (0..200).map(|i| shape_key(&path(5.0, f64::from(i)))).collect();
    assert_eq!(keys.len(), 200, "one key for each handle");
    assert_ne!(shape_key(&path(5.0, 5.0)), shape_key(&path(6.0, 5.0)), "the middle anchor");
    assert_eq!(path(5.0, 0.0), path(5.0, -0.0));
    assert_eq!(shape_key(&path(5.0, 0.0)), shape_key(&path(5.0, -0.0)));
}

/// A group's own fill works out the compound shapes in the group once more, so nested ones count
/// toward the budget of the evaluation, which refuses the operation around them.
#[test]
fn nested_compound_shapes_in_filled_groups_count_toward_the_budget() {
    let nested = |levels: usize| {
        (0..levels).fold(sq(1, 0.0, Color::BLACK), |inner, _| {
            let filled = with_green_fill(Node::group(NodeId(11), vec![inner]));
            let operation = with_effect(Node::group(NodeId(12), vec![Arc::new(filled)]), effect("pathfinder.add", serde_json::json!({})));
            let mut shape = Node::group(NodeId(13), vec![Arc::new(operation)]);
            shape.extras_mut().compound_shape = true;
            Arc::new(shape)
        })
    };
    for (levels, refused) in [(2, false), (6, true)] {
        let nodes = SymbolNodes::default();
        nodes.restart_with(100);
        let gather = || operand_leaves(None, &nested(levels), None, &nodes, Some(&OwnPaint::default()), &mut vec![]);
        let ((), incomplete) = crate::noting_incomplete_effects(gather);
        assert_eq!(incomplete, refused, "{levels} levels");
    }
}

/// An unplaced gradient in a nested group's own fill spans the whole group.
#[test]
fn a_nested_groups_own_gradient_spans_its_members() {
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let place = |a: &Appearance| -> GradientGeom {
        let Paint::Gradient(g) = a.fill_paint() else { panic!("a gradient fill: {a:?}") };
        g.geom.expect("placed")
    };
    let mut g = Node::group(NodeId(11), vec![bare_sq(1, 0.0), bare_sq(2, 20.0)]);
    g.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(gradient))];
    let mut whole = (*g.appearance).clone();
    whole.pin_gradients(Rect::new(0.0, 0.0, 30.0, 10.0));
    let want = place(&whole);
    let out = operands(&g, None);
    assert_eq!(out.len(), 2, "{out:?}");
    for l in &out {
        let got = place(&l.appearance);
        assert!(got.start.distance(want.start) < 0.01 && got.end.distance(want.end) < 0.01, "{got:?}, not {want:?}");
    }
}

/// A Trap effect has a limit of its own, on the pairs of shapes near each other, which shapes that
/// don't overlap can pass: it then adds no traps and is incomplete.
#[test]
fn a_trap_effect_with_too_many_near_shapes_is_incomplete() {
    let squares = |n: usize| {
        let children = (0..n)
            .map(|i| {
                let (x, y) = (20.0 * (i % 40) as f64, 20.0 * (i / 40) as f64);
                let paint = Paint::solid(Color::gray(if i % 2 == 0 { 0.2 } else { 0.8 }));
                let square = shapes::rectangle(Rect::new(x, y, x + 10.0, y + 10.0));
                Arc::new(Node::path(NodeId(100 + i as u64), square, Appearance::basic(paint, Paint::None, 0.0)))
            })
            .collect();
        let mut g = Node::group(NodeId(10), children);
        // Wide enough that every two of the squares are near each other.
        let params = serde_json::json!({"thickness": 5000});
        g.appearance.effects.push(Effect { id: crate::trap::TRAP.into(), params, visible: true });
        g
    };
    let evaluate = |n: usize| crate::try_whole_effects(|| pathfinder_children(None, &squares(n), None).map(|c| c.len()));
    // 1,480 squares make 1,094,460 pairs, more than `MAX_NEAR_PAIRS`.
    assert_eq!(evaluate(1_480), Err(crate::IncompleteEffect));
    assert_eq!(pathfinder_children(None, &squares(1_480), None).map(|c| c.len()), Some(1_480));
    assert!(evaluate(3).is_ok());
}

/// A Trap effect adds no traps and is incomplete when the outlines of a shape cross too often to make a strip as wide
/// as the trap along an edge.
#[test]
fn a_trap_effect_that_cannot_make_a_strip_is_incomplete() {
    let filled =
        |id: u64, path: PathData, color: Color| Arc::new(Node::path(NodeId(id), path, Appearance::basic(Paint::solid(color), Paint::None, 0.0)));
    // 2,000 thin bars side by side, and a rectangle that touches the first of them.
    let bar = |i: u32| shapes::rectangle(Rect::new(f64::from(i) * 0.5, 0.0, f64::from(i) * 0.5 + 0.25, 550.0)).subpaths;
    let bars = filled(1, PathData::new((0..2000).flat_map(bar).collect()), Color::cmyk(0.0, 0.0, 1.0, 0.0));
    let beside = filled(2, shapes::rectangle(Rect::new(-10.0, 0.0, 0.0, 550.0)), Color::cmyk(1.0, 0.6, 0.0, 0.0));
    let evaluate = |thickness: f64| {
        let trap = effect(crate::trap::TRAP, serde_json::json!({"thickness": thickness}));
        let g = with_effect(Node::group(NodeId(10), vec![bars.clone(), beside.clone()]), trap);
        crate::noting_incomplete_effects(|| pathfinder_children(None, &g, None).map(|c| c.len()))
    };
    assert_eq!([evaluate(0.1), evaluate(1000.0)], [(Some(3), false), (Some(2), true)]);
}

#[test]
fn pathfinder_within_its_budget_still_divides() {
    // Each bar is cut into one piece per crossing plus the n pieces between and past them, so
    // n x n bars divide into 3·n² pieces, and 128 x 128 bars, which overlap in exactly
    // `PATHFINDER_MAX_OVERLAPS` pairs, must still divide.
    for n in [8, 128] {
        let out = pathfinder_children(None, &crossing_bars(n, "pathfinder.divide"), None).unwrap();
        assert_eq!(out.len(), 3 * n * n, "{n} x {n} bars");
    }
}

#[test]
fn pathfinder_on_many_stacked_bars_still_runs() {
    // 3000 bars stacked in y all overlap in x, but each overlaps only the next one in y: 2999
    // overlapping pairs are within the budget, so Add still merges them into one path.
    let paint = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let children = (0..3000)
        .map(|i| {
            let at = 1.5 * i as f64;
            Arc::new(Node::path(NodeId(100 + i as u64), shapes::rectangle(Rect::new(0.0, at, 100.0, at + 2.0)), paint.clone()))
        })
        .collect();
    let mut g = Node::group(NodeId(10), children);
    g.appearance.effects.push(Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
    let out = pathfinder_children(None, &g, None).unwrap();
    assert_eq!(out.len(), 1);
}

/// Two overlapping squares (0–10 and 5–15 by 10 high) as a compound shape, the front one in `mode`.
fn compound_shape(mode: ShapeMode) -> Node {
    let mut front = (*sq(2, 5.0, Color::rgb(0.0, 0.0, 1.0))).clone();
    front.extras_mut().shape_mode = mode;
    let mut g = Node::group(NodeId(10), vec![sq(1, 0.0, Color::rgb(1.0, 0.0, 0.0)), Arc::new(front)]);
    g.extras_mut().compound_shape = true;
    g.appearance = Appearance::basic(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), Paint::None, 0.0).into();
    g
}

/// Members that cross too often to combine give no area, and the compound shape draws them and takes
/// part as them, in each mode.
#[test]
fn a_compound_shape_of_members_too_complex_to_combine_draws_them() {
    // 1,100 bars across and 1,100 down: 4,840,000 pairs of their edges cross.
    let bars = |across: bool| {
        let bar = |i: u32| {
            let at = f64::from(i) * 0.5;
            shapes::rectangle(if across { Rect::new(0.0, at, 550.0, at + 0.25) } else { Rect::new(at, 0.0, at + 0.25, 550.0) }).subpaths
        };
        PathData::new((0..1100).flat_map(bar).collect())
    };
    for mode in [ShapeMode::Add, ShapeMode::Subtract, ShapeMode::Intersect, ShapeMode::Exclude] {
        let mut shape = compound_shape(mode);
        for (member, across) in shape.children_mut().unwrap().iter_mut().zip([true, false]) {
            *Arc::make_mut(member).path_data_mut().unwrap() = bars(across);
        }
        assert!(within_budget(shape.children().unwrap().iter().map(|c| &**c)), "{mode:?}: the budget of the operation takes them");
        assert!(compound_shape_area(None, &shape, None).is_none(), "{mode:?}");
        assert!(compound_shape_too_complex(None, &shape, None), "{mode:?}");
        assert_eq!(member_leaves(None, &shape, None).len(), 2, "{mode:?}");
        assert_eq!(crate::try_whole_effects(|| member_leaves(None, &shape, None).len()), Err(crate::IncompleteEffect), "{mode:?}");
        let drawn = evaluate_container(None, &shape).unwrap().geometric_bounds();
        assert_eq!(drawn, Some(Rect::new(0.0, 0.0, 550.0, 550.0)), "{mode:?}");
    }
}

/// A black path of 1,100 bars across, or down, the 550 pt square from the origin. The edges of the two
/// cross 4,840,000 times, more than the path operations take.
fn dense_bars(id: u64, across: bool) -> Arc<Node> {
    let bar = |i: u32| {
        let at = f64::from(i) * 0.5;
        shapes::rectangle(if across { Rect::new(0.0, at, 550.0, at + 0.25) } else { Rect::new(at, 0.0, at + 0.25, 550.0) }).subpaths
    };
    Arc::new(Node::path(NodeId(id), PathData::new((0..1100).flat_map(bar).collect()), black()))
}

/// A Pathfinder effect on members that cross too often to combine leaves them as they are, and says so to an
/// edit that requires whole effects. Around it, an operation takes the members with their own shapes.
#[test]
fn pathfinder_effects_on_members_too_complex_to_combine_draw_them() {
    for (op, ..) in PATHFINDER_EFFECTS {
        let group = with_effect(Node::group(NodeId(10), vec![dense_bars(1, true), dense_bars(2, false)]), effect(op, serde_json::json!({})));
        let members = group.children().unwrap();
        assert!(within_budget(members.iter().map(|c| &**c)), "{op}: the budget of the operation takes them");
        assert_eq!(pathfinder_children(None, &group, None).as_ref(), Some(members), "{op}");
        assert!(leaves_members_apart(None, &group, None), "{op}");
        assert_eq!(crate::try_whole_effects(|| pathfinder_children(None, &group, None)), Err(crate::IncompleteEffect), "{op}");
        let drawn = evaluate_container(None, &group).unwrap().geometric_bounds();
        assert_eq!(drawn, Some(Rect::new(0.0, 0.0, 550.0, 550.0)), "{op}");
        let taken: Vec<u64> = operands(&group, None).iter().map(|l| l.id.0).collect();
        assert_eq!(taken, [1, 2], "{op}: the shapes that take part in an operation around it");
        assert_eq!(combined_paths(&group), None, "{op}: letters that cross as often stay apart");
    }
}

/// Hard Mix and Soft Mix on two members that cross too often to combine leave them as they are, also where one is
/// raised over the other, whose order then counts.
#[test]
fn mixes_of_raised_members_too_complex_to_combine_draw_them() {
    let mut across = dense_bars(1, true);
    let n = Arc::make_mut(&mut across);
    n.opacity = 0.5;
    n.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0))));
    let members = vec![Arc::new(Node::new(NodeId(32), NodeKind::Intertwine { children: vec![across, dense_bars(2, false)] }))];
    for id in ["pathfinder.hardMix", "pathfinder.softMix"] {
        let group = with_effect(Node::group(NodeId(10), members.clone()), effect(id, serde_json::json!({})));
        let evaluated = crate::noting_incomplete_effects(|| pathfinder_result(None, &group, None));
        assert_eq!(evaluated, (Some((members.clone(), false)), true), "{id}");
    }
}

/// An effect leaves its members as they are when the coordinates of one of them are past the limit of the path
/// operations. Add alone leaves that member out and combines the others.
#[test]
fn a_member_past_the_limit_of_the_path_operations_leaves_the_members_apart() {
    let far = shapes::rectangle(Rect::new(1e14, 1e14, 1e14 + 1000.0, 1e14 + 1000.0));
    let members = vec![sq(1, 0.0, RED), sq(2, 5.0, BLUE), Arc::new(Node::path(NodeId(3), far, black()))];
    for (id, _, op) in PATHFINDER_EFFECTS {
        let group = with_effect(Node::group(NodeId(10), members.clone()), effect(id, serde_json::json!({})));
        let (drawn, incomplete) = crate::noting_incomplete_effects(|| pathfinder_result(None, &group, None));
        let (pieces, combined) = drawn.unwrap();
        if op == PathfinderOp::Unite {
            assert_eq!((pieces.len(), combined), (1, true), "{id}");
        } else {
            assert_eq!((pieces, combined, incomplete), (members.clone(), false, true), "{id}");
        }
    }
}

/// When the sweep cannot outline some of the pieces, the others stand and the effect is incomplete. Without
/// others, and when the shapes are refused for another reason, there are none.
#[test]
fn pieces_without_an_outline_leave_the_effect_incomplete() {
    use po::PathOpsError::{Degenerate, TooComplex};
    for (made, outlined, want) in [
        (Ok(vec![1, 2]), vec![3], (Ok(vec![1, 2]), false)),
        (Err(Degenerate), vec![3], (Ok(vec![3]), true)),
        (Err(Degenerate), vec![], (Err(Degenerate), false)),
        (Err(TooComplex), vec![3], (Err(TooComplex), false)),
    ] {
        let what = format!("{made:?}, {outlined:?}");
        assert_eq!(crate::noting_incomplete_effects(|| pieces_found(made, || outlined)), want, "{what}");
    }
}

/// A path whose coordinates no operation takes is left out, and the other shapes are combined: in a
/// member that takes part as one shape, in the object that Crop crops to, and in Add.
#[test]
fn a_path_with_unusable_coordinates_leaves_the_others_combined() {
    let square = |x: f64| (*sq(1, x, Color::BLACK)).clone();
    let spoiled = |spoil: fn(&mut craft_geom::Anchor)| {
        let mut path = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        spoil(&mut path.subpaths[0].anchors[1]);
        path
    };
    let far = shapes::rectangle(Rect::new(1e14, 1e14, 1e14 + 1000.0, 1e14 + 1000.0));
    for (what, path) in [
        ("an anchor that is not finite", spoiled(|a| a.p.x = f64::NAN)),
        ("a handle that is not finite", spoiled(|a| a.h_out.y = f64::INFINITY)),
        ("coordinates past the limit of the path operations", far),
    ] {
        let member = || vec![square(0.0), Node::path(NodeId(2), path.clone(), black()), square(5.0)];
        let bounds = |op: PathfinderOp, all: Vec<Vec<Node>>, front: Option<usize>, at: usize| {
            let taken = operand_shapes(op, all, front, 0.01).unwrap().unwrap();
            combine_shapes(PathfinderOp::Unite, &taken.shapes[at..=at], &[], 0.01).unwrap()[0].path.bounds().unwrap().round()
        };
        let both = Rect::new(0.0, 0.0, 15.0, 10.0);
        assert_eq!(bounds(PathfinderOp::MinusFront, vec![member(), vec![square(20.0)]], None, 0), both, "{what}: a member");
        let mut front = member();
        for l in &mut front {
            l.extras_mut().shape_source = Some(vectorcraft_doc::ShapeSource { object: Some(1), stroke: true });
        }
        assert_eq!(bounds(PathfinderOp::Crop, vec![vec![square(20.0)], front], Some(1), 1), both, "{what}: the object Crop crops to");
        let taken: Vec<po::Shape> = member().iter().filter_map(geometry).zip(0..).map(|((p, r), key)| po::Shape::new(p, r, key)).collect();
        let united = combine_shapes(PathfinderOp::Unite, &taken, &[], 0.01).unwrap();
        assert_eq!(united.iter().map(|s| s.path.bounds().unwrap().round()).collect::<Vec<_>>(), [both], "{what}: Add");
    }
}

/// A united shape takes its paint from the front path in it. A path in front of that, whose coordinates no
/// operation takes, gives it none: in Add, and in a member that takes part as one shape.
#[test]
fn a_left_out_path_in_front_gives_no_paint() {
    let (green, red) = (Color::rgb(0.0, 1.0, 0.0), Color::rgb(1.0, 0.0, 0.0));
    let far = shapes::rectangle(Rect::new(1e14, 1e14, 1e14 + 1000.0, 1e14 + 1000.0));
    let far = Arc::new(Node::path(NodeId(9), far, Appearance::basic(Paint::solid(red), Paint::None, 0.0)));
    let shapes = vec![sq(1, 0.0, green), sq(2, 5.0, Color::BLACK), far];
    let made = |op: &str, members: Vec<Arc<Node>>| -> Vec<(Rect, Paint)> {
        let group = with_effect(Node::group(NodeId(10), members), effect(op, serde_json::json!({})));
        let pieces = pathfinder_children(None, &group, None).unwrap();
        pieces.iter().map(|n| (n.geometric_bounds().unwrap().round(), n.appearance.fill().unwrap().paint.clone())).collect()
    };
    let black = Paint::solid(Color::BLACK);
    assert_eq!(made("pathfinder.add", shapes.clone()), [(Rect::new(0.0, 0.0, 15.0, 10.0), black.clone())]);
    let member = Arc::new(Node::group(NodeId(11), shapes));
    assert_eq!(made("pathfinder.subtract", vec![member, sq(3, 12.0, green)]), [(Rect::new(0.0, 0.0, 12.0, 10.0), black)]);
}

/// An operation leaves the members as they are when the shapes of one member that takes part as one
/// shape, or of the object that Crop crops to, cannot be united.
#[test]
fn a_member_too_complex_to_unite_leaves_the_members_apart() {
    let dense = |id: u64| Arc::new(Node::group(NodeId(id), vec![dense_bars(3, true), dense_bars(4, false)]));
    let square = || sq(1, 0.0, Color::BLACK);
    for id in ["pathfinder.subtract", "pathfinder.intersect", "pathfinder.exclude", "pathfinder.minusBack"] {
        let group = with_effect(Node::group(NodeId(10), vec![square(), dense(2)]), effect(id, serde_json::json!({})));
        assert_eq!(pathfinder_children(None, &group, None).as_ref(), group.children(), "{id}");
        assert!(leaves_members_apart(None, &group, None), "{id}");
    }
    // The shapes of the object in front, two outlines of one object, are united before Crop crops to them.
    let mut front = vec![(*dense_bars(3, true)).clone(), (*dense_bars(4, false)).clone()];
    for l in &mut front {
        l.extras_mut().shape_source = Some(vectorcraft_doc::ShapeSource { object: Some(1), stroke: true });
    }
    let cropped = operand_shapes(PathfinderOp::Crop, vec![vec![(*square()).clone()], front], Some(1), 0.01);
    assert!(matches!(cropped, Err(po::PathOpsError::TooComplex)), "the object Crop crops to");
}

/// Members that can be combined are not reported as left apart, nor are those of Trap, which adds to
/// them, or of a hidden effect.
#[test]
fn combined_members_are_not_left_apart() {
    let members = || vec![sq(1, 0.0, Color::BLACK), sq(2, 5.0, Color::BLACK)];
    let group =
        |id: &str, visible: bool| with_effect(Node::group(NodeId(10), members()), Effect { id: id.into(), params: serde_json::json!({}), visible });
    let add = group("pathfinder.add", true);
    let area = pathfinder_children(None, &add, None).unwrap();
    let [area] = area.as_slice() else { panic!("one shape: {area:?}") };
    assert!((area.geometric_bounds().unwrap().width() - 15.0).abs() < 1e-6, "{area:?}");
    let mixes = ["pathfinder.hardMix", "pathfinder.softMix"].map(|id| group(id, true));
    for n in [add, group("pathfinder.trap", true), group("pathfinder.add", false)].into_iter().chain(mixes) {
        assert!(!leaves_members_apart(None, &n, None), "{:?}", n.appearance.effects);
    }
}

/// A compound shape's Transform effect turns its fill's drop shadow with the area it turns.
#[test]
fn a_compound_shapes_transform_turns_its_fills_shadow() {
    let mut shape = compound_shape(ShapeMode::Add);
    if let Some(item) = shape.appearance.items.first_mut() {
        *item.effects_mut() =
            vec![Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({"x": 10, "y": 0, "blur": 0}), visible: true }];
    }
    shape.appearance.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"rotate": 90}), visible: true });
    let art = shape_art(None, &shape, None).unwrap();
    let item = art.appearance.items.first().unwrap();
    match crate::raster_effects(item.effects()).first() {
        Some(crate::RasterFx::DropShadow { dx, dy, .. }) => assert!(dx.abs() < 1e-9 && (dy + 10.0).abs() < 1e-9, "{dx} {dy}"),
        other => panic!("expected a drop shadow, got {other:?}"),
    }
}

/// A caller's room for symbol art covers all the instances in a compound shape. An instance past it
/// refuses the whole area, instead of being left out of it, and the art made is counted.
#[test]
fn a_compound_shapes_symbol_art_is_held_to_the_callers_room() {
    let squares = (0..8).map(|i| sq(0, f64::from(i) * 20.0, Color::BLACK)).collect();
    let doc = doc_with_symbols(vec![("Squares", Node::group(NodeId(0), squares))]);
    let instance = |y: f64| {
        let xf = craft_geom::Affine::translate((0.0, y));
        Arc::new(Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Squares".into(), xf }))
    };
    let mut shape = Node::group(NodeId(0), vec![instance(0.0), instance(50.0)]);
    shape.extras_mut().compound_shape = true;
    let (area, made) = compound_shape_area_within(Some(&doc), &shape, 1000).unwrap();
    assert!((po::area(&area, FillRule::NonZero).abs() - 1600.0).abs() < 0.01);
    assert!(made >= 16, "the squares of both instances count: {made}");
    assert!(compound_shape_area_within(Some(&doc), &shape, 13).is_none(), "the second instance has no room");
    assert!(compound_shape_area_within(Some(&doc), &shape, 0).is_none(), "neither has room");
}

/// A compound shape draws the area its members' modes make, one unpainted path that its own
/// appearance paints; evaluated, it is plain art painted with that appearance.
#[test]
fn compound_shapes_draw_the_area_their_shape_modes_make() {
    for (mode, want) in [(ShapeMode::Add, 150.0), (ShapeMode::Subtract, 50.0), (ShapeMode::Intersect, 50.0), (ShapeMode::Exclude, 100.0)] {
        let g = compound_shape(mode);
        assert!(has_pathfinder(&g), "{mode:?}");
        let area_path = compound_shape_area(None, &g, None).unwrap();
        assert!((po::area(&area_path, FillRule::NonZero).abs() - want).abs() < 0.01, "{mode:?}");
        let out = pathfinder_children(None, &g, None).unwrap();
        assert_eq!(out.len(), 1, "{mode:?}");
        assert!(out[0].appearance.items.is_empty(), "the group's own appearance paints it");
        let art = evaluate_container(None, &g).unwrap();
        assert!(!art.is_compound_shape(), "evaluated, it is art");
        let painted: Vec<&Arc<Node>> = art.children().unwrap().iter().filter(|c| !c.appearance.items.is_empty()).collect();
        assert_eq!(painted.len(), 1);
        assert_eq!(painted[0].appearance.fill_paint().color(), Some(Color::rgb(0.0, 1.0, 0.0)), "{mode:?}");
        assert!((area(painted[0]) - want).abs() < 0.01, "{mode:?}");
    }
    // The backmost member's mode doesn't change the area.
    let mut g = compound_shape(ShapeMode::Add);
    if let Some(ch) = g.children_mut() {
        let mut back = (*ch[0]).clone();
        back.extras_mut().shape_mode = ShapeMode::Subtract;
        ch[0] = Arc::new(back);
    }
    assert!((po::area(&compound_shape_area(None, &g, None).unwrap(), FillRule::NonZero).abs() - 150.0).abs() < 0.01);
    // Hidden members take no part; the mark on a clip group is ignored.
    let mut g = compound_shape(ShapeMode::Subtract);
    if let Some(ch) = g.children_mut() {
        let mut front = (*ch[1]).clone();
        front.visible = false;
        ch[1] = Arc::new(front);
    }
    assert!((po::area(&compound_shape_area(None, &g, None).unwrap(), FillRule::NonZero).abs() - 100.0).abs() < 0.01);
    let mut clip = compound_shape(ShapeMode::Add);
    clip.kind = NodeKind::Group { children: clip.children().unwrap().clone(), clip: true };
    assert!(!clip.is_compound_shape() && compound_shape_area(None, &clip, None).is_none());
}

/// A compound shape inside another (and inside an Effect › Pathfinder group) takes part as its area,
/// styled like it.
#[test]
fn nested_compound_shapes_take_part_as_their_area() {
    let inner = compound_shape(ShapeMode::Subtract);
    let mut cutter = (*sq(3, 2.0, Color::BLACK)).clone();
    cutter.extras_mut().shape_mode = ShapeMode::Intersect;
    let mut outer = Node::group(NodeId(20), vec![Arc::new(inner.clone()), Arc::new(cutter)]);
    outer.extras_mut().compound_shape = true;
    // (0–5 of the inner area) ∩ (2–12) = 2–5 by 10 high.
    assert!((po::area(&compound_shape_area(None, &outer, None).unwrap(), FillRule::NonZero).abs() - 30.0).abs() < 0.01);
    let mut effect = Node::group(NodeId(30), vec![Arc::new(inner)]);
    effect.appearance.effects.push(Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
    let out = pathfinder_children(None, &effect, None).unwrap();
    assert_eq!(out.len(), 1);
    assert!((area(&out[0]) - 50.0).abs() < 0.01);
    assert_eq!(out[0].appearance.fill_paint().color(), Some(Color::rgb(0.0, 1.0, 0.0)), "styled like the compound shape");
}

/// [`compound_shape`] with a black stroke above its green fill.
fn stroked_compound_shape(mode: ShapeMode) -> Node {
    let mut shape = compound_shape(mode);
    shape.appearance = Appearance::basic(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), Paint::solid(Color::BLACK), 1.0).into();
    shape
}

/// A group of `members` with a Transform effect that moves them by (`h`, `v`).
fn moved_group(members: Vec<Arc<Node>>, h: f64, v: f64) -> Node {
    with_effect(Node::group(NodeId(40), members), effect("distort.transform", serde_json::json!({"moveH": h, "moveV": v})))
}

/// The area of `n`, a path or a compound path.
fn shape_area(n: &Node) -> f64 {
    let (path, rule) = geometry(n).unwrap();
    po::area(&path, rule).abs()
}

/// A compound shape with a fill and a stroke of its own takes part in a Pathfinder effect as one shape
/// with both when the group around it has a Transform effect, as it does placed where that effect
/// moves it: the results are the same, with the shape in front and at the back. The group itself still
/// draws the fill and the stroke.
#[test]
fn a_compound_shape_takes_part_as_one_shape_under_the_effect_of_a_group() {
    let shape = stroked_compound_shape(ShapeMode::Add);
    let moved = moved_group(vec![Arc::new(shape.clone())], 0.0, 4.0);
    let mut there = shape.clone();
    there.transform(craft_geom::Affine::translate((0.0, 4.0)), false);
    let there = Node::group(NodeId(40), vec![Arc::new(there)]);

    let leaves = member_leaves(None, &moved, None);
    assert_eq!(leaves.len(), 1);
    assert_eq!(leaves[0].appearance.items, shape.appearance.items);
    assert!(near(leaves[0].geometric_bounds().unwrap(), Rect::new(0.0, 4.0, 15.0, 14.0)));

    let square = sq(3, 8.0, Color::rgb(1.0, 0.0, 0.0));
    for op in ["pathfinder.add", "pathfinder.subtract", "pathfinder.divide", "pathfinder.outline"] {
        for front in [true, false] {
            let made = |member: &Node| {
                let mut members = vec![square.clone(), Arc::new(member.clone())];
                if !front {
                    members.reverse();
                }
                let group = with_effect(Node::group(NodeId(41), members), effect(op, serde_json::json!({})));
                pathfinder_children(None, &group, None).unwrap()
            };
            let (got, want) = (made(&moved), made(&there));
            assert!(!want.is_empty(), "{op}, in front: {front}");
            assert_eq!(got.len(), want.len(), "{op}, in front: {front}");
            for (got, want) in got.iter().zip(&want) {
                assert_eq!((got.id, &got.appearance.items), (want.id, &want.appearance.items), "{op}, in front: {front}");
                assert!((shape_area(got) - shape_area(want)).abs() < 0.01, "{op}, in front: {front}");
                assert!(near(got.geometric_bounds().unwrap(), want.geometric_bounds().unwrap()), "{op}, in front: {front}");
            }
        }
    }

    let drawn = evaluate_container(None, &moved).unwrap();
    let art = drawn.children().unwrap()[0].children().unwrap();
    assert_eq!(art.iter().filter(|c| c.appearance.items.iter().any(paints)).count(), 2, "the fill and the stroke");
}

/// A distorted image in a group with a Transform effect adds no shape to a Pathfinder operation or a
/// compound shape: the group gives the shapes, and each result has the area, that it has without the
/// image. The image covers the squares, so its outline would change every result.
#[test]
fn a_distorted_image_in_a_group_with_an_effect_adds_no_shape() {
    let square = |id| sq(id, 5.0, Color::rgb(0.0, 0.0, 1.0));
    let with = moved_group(vec![square(2), crate::tests::distorted_warp_test_image(3)], 0.0, 4.0);
    let without = moved_group(vec![square(2)], 0.0, 4.0);
    let boxes = |n: &Node| member_leaves(None, n, None).iter().map(|l| l.geometric_bounds().unwrap()).collect::<Vec<_>>();
    assert_eq!(boxes(&with), boxes(&without));
    assert_eq!(boxes(&with).len(), 1);

    let back = sq(1, 0.0, Color::rgb(1.0, 0.0, 0.0));
    let areas = |front: &Node, op: &str| {
        let group = with_effect(Node::group(NodeId(41), vec![back.clone(), Arc::new(front.clone())]), effect(op, serde_json::json!({})));
        pathfinder_children(None, &group, None).unwrap().iter().map(|c| shape_area(c)).collect::<Vec<_>>()
    };
    let same = |got: &[f64], want: &[f64]| got.len() == want.len() && got.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.01);
    for op in ["pathfinder.add", "pathfinder.subtract"] {
        let (got, want) = (areas(&with, op), areas(&without, op));
        assert!(!want.is_empty() && same(&got, &want), "{op}: {got:?}, without the image {want:?}");
    }

    let compound = |front: &Node| {
        let mut front = front.clone();
        front.extras_mut().shape_mode = ShapeMode::Subtract;
        let mut shape = Node::group(NodeId(10), vec![back.clone(), Arc::new(front)]);
        shape.extras_mut().compound_shape = true;
        let leaves = member_leaves(None, &Node::group(NodeId(11), vec![Arc::new(shape)]), None);
        leaves.iter().map(shape_area).collect::<Vec<_>>()
    };
    let (got, want) = (compound(&with), compound(&without));
    assert!(!want.is_empty() && same(&got, &want), "compound shape: {got:?}, without the image {want:?}");
}

/// An image that a Warp effect of its group bends adds no shape either, distorted or not, also with the
/// hook that the app gives: the pieces it is cut into are not shapes. The square covers the image, so
/// the effect bends it alike with and without the image.
#[test]
fn a_warped_image_in_a_group_adds_no_shape() {
    let doc = Document::new(100.0, 100.0);
    let app_hook = |c: &Node| crate::outline_object(Some(&doc), c);
    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let square = Arc::new(Node::path(NodeId(2), shapes::rectangle(Rect::new(-10.0, -10.0, 60.0, 50.0)), look));
    let arc = |members| with_effect(Node::group(NodeId(40), members), effect("warp.arc", serde_json::json!({"bend": 50})));
    let plain = crate::tests::warp_test_image(3);
    let without = arc(vec![square.clone()]);
    for image in [plain.clone(), crate::tests::distorted_warp_test_image(3)] {
        let with = arc(vec![square.clone(), image.clone()]);
        for hook in [None, Some(&app_hook as OutlineHook)] {
            let boxes = |n: &Node| member_leaves(Some(&doc), n, hook).iter().map(|l| l.geometric_bounds().unwrap()).collect::<Vec<_>>();
            let what = format!("distorted: {}, hook: {}", image.is_distorted_image(), hook.is_some());
            assert_eq!(boxes(&with), boxes(&without), "{what}");
            assert_eq!(boxes(&with).len(), 1, "{what}");
        }
    }

    // The pieces that the group draws show no shape, and are still part of the region in a clipping path.
    let drawn = evaluate_container(Some(&doc), &arc(vec![plain])).unwrap();
    let mut pieces = 0;
    drawn.walk(&mut |c| pieces += usize::from(c.warp_piece_image().is_some()));
    assert!(pieces > 0);
    let shows = |region| in_region(region, || has_visible_geometry(Some(&doc), &drawn, None, &SymbolNodes::default(), false));
    assert_eq!([false, true].map(shows), [false, true]);

    // A square put into one of the pieces takes part, and so does a piece with a fill.
    let mut edited = None;
    drawn.walk(&mut |c| edited = edited.take().or_else(|| c.warp_piece_image().map(|_| c.clone())));
    let mut edited = edited.unwrap();
    assert!(member_leaves(Some(&doc), &edited, None).is_empty());

    let mut hidden = edited.clone();
    let mut extra = sq(4, 0.0, Color::BLACK);
    Arc::make_mut(&mut extra).visible = false;
    hidden.children_mut().unwrap().insert(1, extra);
    assert!(member_leaves(Some(&doc), &hidden, None).is_empty());

    let mut unpainted = edited.clone();
    let none_fill = AppearanceItem::Fill(FillLayer::new(Paint::None));
    unpainted.appearance.items.push(none_fill.clone());
    let clip = unpainted.clipping_path_index().unwrap();
    Arc::make_mut(&mut unpainted.children_mut().unwrap()[clip]).appearance.items.push(none_fill);
    assert!(member_leaves(Some(&doc), &unpainted, None).is_empty());

    let mut filled = edited.clone();
    filled.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    assert_eq!(member_leaves(Some(&doc), &filled, None).len(), 1);
    edited.children_mut().unwrap().push(sq(4, 0.0, Color::BLACK));
    assert!(member_leaves(Some(&doc), &edited, None).iter().any(|l| l.id == NodeId(4)));
}

/// A distorted image in a live object adds no shape to what the own fill of a group around it paints, as an
/// image beside it adds none. In a clipping path its outline is part of the region.
#[test]
fn a_distorted_image_in_a_live_object_adds_no_shape_to_a_groups_fill() {
    let doc = Document::new(100.0, 100.0);
    let square = sq(2, 5.0, Color::BLACK);
    let shapes = |members: Vec<Arc<Node>>| member_shapes(Some(&doc), &Node::group(NodeId(40), members)).len();
    let live = || Arc::new(one_cell((*crate::tests::distorted_warp_test_image(3)).clone()));
    assert_eq!(shapes(vec![square.clone(), live()]), 1);
    assert_eq!(shapes(vec![square.clone(), Arc::new(one_cell((*square).clone()))]), 2, "the shapes in a live object count");
    assert_eq!(in_region(true, || shapes(vec![square.clone(), live()])), 2, "a clipping path");

    let distorted = |id| crate::tests::distorted_warp_test_image(id);
    let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(1), ..Default::default() };
    let blend = NodeKind::Blend { children: vec![distorted(3), distorted(4)], spec: Box::new(spec) };
    assert_eq!(shapes(vec![square.clone(), Arc::new(Node::new(NodeId(20), blend))]), 1, "a blend");
    let bend = vectorcraft_doc::live::EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
    let envelope = NodeKind::Envelope {
        content: vec![distorted(3)],
        kind: Box::new(bend),
        frame: Box::new(craft_geom::Affine::IDENTITY),
        options: Default::default(),
        fidelity: 0.0,
        editing: false,
    };
    assert_eq!(shapes(vec![square, Arc::new(Node::new(NodeId(21), envelope))]), 1, "an envelope");
}

/// The art of a distorted image adds no shape to the own fill of a group around it when the limit on
/// generated objects leaves no room for the pieces of the image: the outline of its corners is no shape.
#[test]
fn a_distorted_image_without_its_pieces_adds_no_shape_to_a_groups_fill() {
    let doc = Document::new(100.0, 100.0);
    let mut art = vectorcraft_doc::image_quad::distorted_art(&crate::tests::distorted_warp_test_image(3)).unwrap();
    let mesh = Arc::make_mut(&mut art.children_mut().unwrap()[1]);
    assert_ne!(mesh.children().map(Vec::len), Some(0), "the pieces with room for them");
    mesh.children_mut().unwrap().clear();
    let group = Node::group(NodeId(40), vec![sq(2, 5.0, Color::BLACK), Arc::new(art)]);
    let shapes = member_shapes(Some(&doc), &group);
    let bounds: Vec<Rect> = shapes.iter().filter_map(|(path, _)| path.bounds()).collect();
    let square = member_shapes(Some(&doc), &Node::group(NodeId(40), vec![sq(2, 5.0, Color::BLACK)]));
    assert_eq!(bounds, [square[0].0.bounds().unwrap()]);
}

/// A Transform effect of a group that scales strokes or moves patterns takes the user space of an SVG Filter
/// listed after the Transform effect that places the image of type with it, alone or after an Offset Path
/// effect: two origins 10 pt apart are 20 pt apart in a doubled group.
#[test]
fn a_groups_transform_moves_the_svg_filter_around_the_image_of_type() {
    if skip_without_craft_fonts() {
        return;
    }
    // The scale and the origin of the filter of a member that has it at (`x`, 100), in a group with `effects`.
    let filter = |x: f64, effects: &[Effect]| {
        let run = |letters: &str, color| {
            let style = CharStyle { size: 40.0, fill: Paint::solid(color), ..Default::default() };
            vectorcraft_doc::TextRun::new(letters, style)
        };
        let mut text = TextObject::point(Point::new(10.0, 60.0), "", CharStyle::default());
        text.runs = vec![run("H", Color::rgb(1.0, 0.0, 0.0)), run("I", Color::BLACK)];
        let mut member = Node::new(NodeId(1), NodeKind::Text(Box::new(text)));
        member.appearance.effects = vec![
            effect(crate::RASTERIZE, serde_json::json!({})),
            effect("distort.transform", serde_json::json!({"rotate": 90})),
            effect(crate::SVG_FILTER, serde_json::json!({"scale": 1.0, "origin": [x, 100.0]})),
        ];
        let mut group = Node::group(NodeId(10), vec![Arc::new(member)]);
        group.appearance.effects = effects.to_vec();
        let art = crate::drawn_container(None, &group).unwrap();
        let mut found = vec![];
        art.walk(&mut |c| found.extend(c.appearance.effects.iter().filter(|e| e.id == crate::SVG_FILTER).map(|e| e.params.clone())));
        let [filter] = found.as_slice() else { panic!("{} filters", found.len()) };
        [&filter["scale"], &filter["origin"][0], &filter["origin"][1]].map(|v| v.as_f64().unwrap())
    };
    for (option, scale) in [("strokes", 2.0), ("patterns", 1.0)] {
        let mut params = serde_json::json!({"scaleH": 200, "scaleV": 200, "moveH": 300});
        params[option] = true.into();
        let double = effect("distort.transform", params);
        for effects in [vec![double.clone()], vec![offset_10(), double]] {
            let what = format!("{option}, {} effects", effects.len());
            let [left, right] = [100.0, 110.0].map(|x| filter(x, &effects));
            assert_eq!([left[0], right[0]], [scale; 2], "{what}: the scale of the filter");
            assert!((right[1] - left[1] - 20.0).abs() < 1e-6, "{what}: {left:?}, {right:?}");
            assert!((right[2] - left[2]).abs() < 1e-6, "{what}: {left:?}, {right:?}");
            assert!(left[1] > 200.0, "{what}: the origins move by 300 pt, {left:?}");
        }
    }
}

/// The own fill of a group with a geometry effect paints the same shapes with and without an image in the
/// group, distorted or not. The square covers the image, so the effects reshape it alike in both.
#[test]
fn an_image_in_a_group_with_an_effect_adds_no_shape_to_the_groups_fill() {
    let doc = Document::new(100.0, 100.0);
    let black = || Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let square = Arc::new(Node::path(NodeId(2), shapes::rectangle(Rect::new(-10.0, -10.0, 60.0, 50.0)), black()));
    // The boxes of the paths that the fill of the group paints, which have the group's id.
    let painted = |members: Vec<Arc<Node>>, e: &Effect| {
        let mut group = Node::group(NodeId(40), members);
        group.appearance = black().into();
        let art = evaluate_container(Some(&doc), &with_effect(group, e.clone())).unwrap();
        let mut boxes = vec![];
        art.walk(&mut |c| {
            if c.id == NodeId(40) && matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
                boxes.push(c.geometric_bounds().unwrap());
            }
        });
        boxes
    };
    for e in [
        effect("distort.transform", serde_json::json!({"moveV": 4})),
        effect("distort.transform", serde_json::json!({"moveV": 4, "copies": 1})),
        effect("warp.arc", serde_json::json!({"bend": 50})),
    ] {
        let want = painted(vec![square.clone()], &e);
        assert!(!want.is_empty());
        for image in [crate::tests::warp_test_image(3), crate::tests::distorted_warp_test_image(3)] {
            let what = format!("{} {}, distorted: {}", e.id, e.params, image.is_distorted_image());
            assert_eq!(painted(vec![square.clone(), image], &e), want, "{what}");
        }
    }
}

/// Expanded pieces of a warped image that a clipping path unites with a Pathfinder effect are still the
/// region it clips to.
#[test]
fn a_clipping_path_that_unites_the_pieces_of_a_warped_image_keeps_its_region() {
    let doc = Document::new(100.0, 100.0);
    let warped = with_effect(Node::group(NodeId(40), vec![crate::tests::warp_test_image(3)]), effect("warp.arc", serde_json::json!({"bend": 50})));
    let drawn = evaluate_container(Some(&doc), &warped).unwrap();
    let clip = with_effect(Node::group(NodeId(41), vec![Arc::new(drawn)]), effect("pathfinder.add", serde_json::json!({})));
    let (region, _) = crate::clip::clip_outline(&clip).unwrap();
    // The image is 40 pt wide and high.
    let shown = craft_geom::Shape::area(&region).abs();
    assert!(shown > 800.0, "{shown}");
}

/// The one shape has the area that the shape modes of the members make. The compound shape's own Offset
/// Path runs before the scale of the group: a shape `width` by 10 pt, offset by 10 pt and then halved,
/// is `width / 2 + 10` by 15 pt (`width / 2 + 20` by 25 pt the other way round).
#[test]
fn a_compound_shape_under_the_effect_of_a_group_keeps_its_shape_modes_and_its_own_effect() {
    let cases =
        [(ShapeMode::Add, 150.0, 15.0), (ShapeMode::Subtract, 50.0, 5.0), (ShapeMode::Intersect, 50.0, 5.0), (ShapeMode::Exclude, 100.0, 15.0)];
    for (mode, area, width) in cases {
        let shape = stroked_compound_shape(mode);
        let leaves = member_leaves(None, &moved_group(vec![Arc::new(shape.clone())], 3.0, 0.0), None);
        assert_eq!(leaves.len(), 1, "{mode:?}");
        assert!((shape_area(&leaves[0]) - area).abs() < 0.01, "{mode:?}: {}", shape_area(&leaves[0]));

        let halved = with_effect(Node::group(NodeId(40), vec![Arc::new(with_effect(shape, offset_10()))]), scaled(50.0));
        let leaves = member_leaves(None, &halved, None);
        assert_eq!(leaves.len(), 1, "{mode:?}, offset");
        let b = leaves[0].geometric_bounds().unwrap();
        assert!((b.width() - (width / 2.0 + 10.0)).abs() < 1e-3 && (b.height() - 15.0).abs() < 1e-3, "{mode:?}, offset: {b:?}");
    }
}

/// [`shape_art`], which gives Make Compound Shape its paint, has the compound shape in the group as one
/// path with its fill and its stroke.
#[test]
fn the_shape_art_of_a_group_with_an_effect_holds_a_compound_shape_as_one_path() {
    let shape = stroked_compound_shape(ShapeMode::Add);
    let art = shape_art(None, &moved_group(vec![Arc::new(shape.clone())], 3.0, 0.0), None).unwrap();
    let [made] = &art.children().unwrap()[..] else { panic!("one path: {art:?}") };
    assert!(matches!(made.kind, NodeKind::Path { .. }));
    assert_eq!(made.appearance.items, shape.appearance.items);
}

/// The linked opacity mask of a member of that group is painted art: a compound shape in it, under an
/// effect in the mask, is masked by its fill and its stroke, each a path, as on the canvas.
#[test]
fn a_compound_shape_in_the_mask_of_an_operand_draws_its_fill_and_stroke() {
    let mask_art = moved_group(vec![Arc::new(stroked_compound_shape(ShapeMode::Add))], 3.0, 0.0);
    let member = masked_by((*sq(3, 0.0, Color::BLACK)).clone(), mask_art, true);
    let group = with_effect(Node::group(NodeId(41), vec![Arc::new(member)]), offset_10());
    let mask_of = |art: Node| {
        let mut masks = vec![];
        art.walk(&mut |c| masks.extend(c.extras().mask.clone()));
        assert_eq!(masks.len(), 1);
        masks.remove(0)
    };
    let mask = mask_of(shape_art(None, &group, None).unwrap());
    let mut painted = 0;
    mask.art.walk(&mut |c| painted += usize::from(c.appearance.items.iter().any(paints)));
    assert_eq!(painted, 2, "the fill and the stroke");
    assert_eq!(mask, mask_of(evaluate_container(None, &group).unwrap()));
}

/// A compound shape inside another, in a group with an effect, takes part in the area of the outer one,
/// which is the one shape, in its own paint.
#[test]
fn nested_compound_shapes_take_part_as_one_shape_under_the_effect_of_a_group() {
    let mut outer = Node::group(NodeId(20), vec![Arc::new(stroked_compound_shape(ShapeMode::Subtract)), sq(3, 30.0, Color::BLACK)]);
    outer.extras_mut().compound_shape = true;
    outer.appearance = black().into();
    let leaves = member_leaves(None, &moved_group(vec![Arc::new(outer)], 3.0, 0.0), None);
    assert_eq!(leaves.len(), 1);
    assert_eq!(leaves[0].id, NodeId(20));
    assert_eq!(leaves[0].appearance.items, black().items);
    // The inner area, 50, and the square beside it.
    assert!((shape_area(&leaves[0]) - 150.0).abs() < 0.01, "{}", shape_area(&leaves[0]));
}

/// The same goes for a compound shape in a symbol, when an instance with an effect places it and when
/// the group around it in the symbol has the effect.
#[test]
fn a_compound_shape_in_a_symbol_takes_part_as_one_shape_under_an_effect() {
    let shape = Arc::new(stroked_compound_shape(ShapeMode::Add));
    let doc = doc_with_symbols(vec![
        ("shape", Node::group(NodeId(20), vec![shape.clone()])),
        ("moved", Node::group(NodeId(21), vec![Arc::new(moved_group(vec![shape.clone()], 3.0, 0.0))])),
    ]);
    let instance = with_effect(instance_of(6, "shape"), effect("distort.transform", serde_json::json!({"moveH": 3})));
    let hook = |c: &Node| crate::outline_object(Some(&doc), c);
    for (what, n) in [("effect on the instance", instance), ("effect in the symbol", instance_of(7, "moved"))] {
        let leaves = member_leaves(Some(&doc), &n, Some(&hook));
        assert_eq!(leaves.len(), 1, "{what}");
        assert_eq!(leaves[0].appearance.items, shape.appearance.items, "{what}");
        assert!(near(leaves[0].geometric_bounds().unwrap(), Rect::new(3.0, 0.0, 18.0, 10.0)), "{what}");
    }
}

/// An instance without effects places a symbol that holds a compound shape in a repeat with an effect,
/// or in the inline graphic of type: the compound shape is one shape there too, with its fill and its
/// stroke. The repeat's effect halves it, and the graphic keeps its proportions, 15 by 10.
#[test]
fn a_compound_shape_in_a_repeat_or_type_in_a_symbol_takes_part_as_one_shape() {
    let shape = stroked_compound_shape(ShapeMode::Add);
    let mut text = TextObject::point(Point::new(100.0, 100.0), "", CharStyle::default());
    text.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("shape"), CharStyle::default()));
    let doc = doc_with_symbols(vec![
        ("shape", Node::group(NodeId(20), vec![Arc::new(shape.clone())])),
        ("repeat", Node::group(NodeId(21), vec![Arc::new(with_effect(one_cell(shape), scaled(50.0)))])),
        ("type", Node::group(NodeId(22), vec![Arc::new(Node::new(NodeId(23), NodeKind::Text(Box::new(text))))])),
    ]);
    let hook = |c: &Node| crate::outline_object(Some(&doc), c);
    for (symbol, width) in [("repeat", Some(7.5)), ("type", None)] {
        let leaves = member_leaves(Some(&doc), &instance_of(6, symbol), Some(&hook));
        assert_eq!(leaves.len(), 1, "{symbol}");
        assert_eq!(leaves[0].appearance.items.len(), 2, "{symbol}");
        assert_eq!(leaves[0].appearance.fill_paint().color(), Some(Color::rgb(0.0, 1.0, 0.0)), "{symbol}");
        let b = leaves[0].geometric_bounds().unwrap();
        assert!((b.width() / b.height() - 1.5).abs() < 1e-3, "{symbol}: {b:?}");
        assert!(width.is_none_or(|w: f64| (b.width() - w).abs() < 1e-3), "{symbol}: {b:?}");
    }
}

/// Type takes part with the shapes of its inline graphics, which count toward the limit on symbol art. Past
/// that limit, and in a clipping path, it is its letters alone, and the type here has none. The same goes for
/// type with a Transform effect.
#[test]
fn the_inline_graphics_of_type_take_part_up_to_the_limit_on_symbol_art() {
    let two = Node::group(NodeId(20), vec![sq(21, 0.0, Color::BLACK), sq(22, 30.0, Color::BLACK)]);
    let doc = doc_with_symbols(vec![("two", two)]);
    let mut text = TextObject::point(Point::new(100.0, 100.0), "", CharStyle::default());
    text.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("two"), CharStyle::default()));
    let text = Node::new(NodeId(1), NodeKind::Text(Box::new(text)));
    let hook = |c: &Node| crate::outline_object(Some(&doc), c);
    for (what, room, region, want) in [("on the page", 100, false, (2, false)), ("no room", 2, false, (0, true)), ("clipping", 100, true, (0, false))]
    {
        for n in [text.clone(), with_effect(text.clone(), scaled(50.0))] {
            let nodes = SymbolNodes::default();
            nodes.restart_with(room);
            let mut found = vec![];
            in_region(region, || leaves(Some(&doc), &n, Some(&hook), &nodes, &mut found));
            let effects = n.appearance.effects.len();
            assert_eq!((found.len(), nodes.spent()), want, "{what} with {effects} effects");
            if want.0 > 0 {
                assert!(nodes.left() < room, "{what} with {effects} effects: {} left", nodes.left());
            }
        }
    }
}

/// Combining a compound shape for a 3D effect counts the anchors in the art of the inline graphics of its
/// type, except for hidden type and type in a clipping path, whose graphics are not placed.
#[test]
fn a_compound_shape_counts_the_anchors_of_the_inline_graphics_it_places() {
    // The hidden circle of many points takes no part in the area, but placing the art moves its anchors.
    let art = |points: i32| {
        let mut dense = kurbo::BezPath::new();
        dense.move_to((1.0, 0.0));
        (1..points).for_each(|i| dense.line_to((f64::from(i).cos(), f64::from(i).sin())));
        let mut dense = Node::path(NodeId(22), PathData::from_bezpath(&dense), Appearance::default());
        dense.visible = false;
        Node::group(NodeId(20), vec![sq(21, 0.0, Color::BLACK), Arc::new(dense)])
    };
    let text = |symbol: &str, visible: bool| {
        let mut t = TextObject::point(Point::new(100.0, 100.0), "", CharStyle::default());
        t.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new(symbol), CharStyle::default()));
        let mut n = Node::new(NodeId(1), NodeKind::Text(Box::new(t)));
        n.visible = visible;
        Arc::new(n)
    };
    let doc = doc_with_symbols(vec![("few", art(10)), ("many", art(1_000))]);
    let steps = |member: Arc<Node>| {
        let shape = compound_of(10, vec![sq(2, 0.0, Color::BLACK), member]);
        let before = vectorcraft_three_d::geometry_work();
        assert!(compound_shape_area_within(Some(&doc), &shape, 1000).is_some());
        vectorcraft_three_d::geometry_work() - before
    };
    let clipping =
        |symbol| Arc::new(Node::new(NodeId(3), NodeKind::Group { children: vec![text(symbol, true), sq(4, 0.0, Color::BLACK)], clip: true }));
    let shown = steps(text("many", true)) - steps(text("few", true));
    assert!(shown >= 990, "{shown} steps more for 990 more anchors");
    assert_eq!(steps(text("many", false)) - steps(text("few", false)), 0, "hidden type");
    assert_eq!(steps(clipping("many")) - steps(clipping("few")), 0, "type in a clipping path");
}

/// A path without paint beside the compound shape takes part as a shape of its own and still cuts, and
/// a compound shape without paint takes part as its area.
#[test]
fn unpainted_paths_still_cut_beside_a_compound_shape_under_the_effect_of_a_group() {
    let bar = Arc::new(Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 10.0)), black()));
    let mut unpainted = (*sq(3, 20.0, Color::BLACK)).clone();
    unpainted.appearance = Appearance::default().into();
    let mut bare = stroked_compound_shape(ShapeMode::Add);
    bare.appearance = Appearance::default().into();
    for shape in [stroked_compound_shape(ShapeMode::Add), bare] {
        let moved = moved_group(vec![Arc::new(unpainted.clone()), Arc::new(shape.clone())], 2.0, 0.0);
        let leaves = member_leaves(None, &moved, None);
        assert_eq!(leaves.iter().map(|l| l.id).collect::<Vec<_>>(), [NodeId(3), shape.id]);
        assert!(leaves[0].appearance.items.is_empty());
        let cut = with_effect(Node::group(NodeId(41), vec![bar.clone(), Arc::new(moved)]), effect("pathfinder.subtract", serde_json::json!({})));
        let cut = pathfinder_children(None, &cut, None).unwrap();
        assert_eq!(cut.len(), 1);
        // The bar, 400, without the square, 100, and the compound shape, 150.
        assert!((shape_area(&cut[0]) - 150.0).abs() < 0.01, "{}", shape_area(&cut[0]));
    }
}

/// While an export bakes a clipping path, a symbol instance in a compound shape adds nothing to the
/// shape's area, also when the group around the shape has an effect. Anywhere else it adds its art.
#[test]
fn an_instance_in_a_compound_shape_adds_nothing_to_an_exported_clipping_path_under_the_effect_of_a_group() {
    let doc = doc_with_symbols(vec![("s", square_at_100())]);
    let mut shape = Node::group(NodeId(10), vec![sq(1, 0.0, Color::BLACK), Arc::new(instance_of(7, "s"))]);
    shape.extras_mut().compound_shape = true;
    shape.appearance = black().into();
    let moved = moved_group(vec![Arc::new(shape)], 3.0, 0.0);
    let hook = |c: &Node| member_art(Some(&doc), c);
    for (clipping, want) in [(true, Rect::new(3.0, 0.0, 13.0, 10.0)), (false, Rect::new(3.0, 0.0, 203.0, 200.0))] {
        let leaves = crate::bake::with_clipping_path(clipping, || member_leaves(Some(&doc), &moved, Some(&hook)));
        assert_eq!(leaves.len(), 1, "clipping path: {clipping}");
        let b = leaves[0].geometric_bounds().unwrap();
        assert!(near(b, want), "clipping path: {clipping}, {b:?}");
    }
}

/// A compound shape past the budget in a group with an effect is drawn as its members, and the image
/// that the refused area drew gives its room back: with room for the art of one image, the image takes
/// its effect.
#[test]
fn the_image_of_a_refused_compound_area_gives_its_room_back_under_the_effect_of_a_group() {
    let doc = doc_with_symbols(vec![]);
    let inner = with_effect(Node::group(NodeId(5), vec![Arc::new(with_effect(image_node(6), offset_10()))]), scaled(50.0));
    // 200 squares in one place overlap in 19,900 pairs.
    let squares = (100..300).map(|id| sq(id, 0.0, Color::BLACK));
    let mut shape = Node::group(NodeId(10), std::iter::once(Arc::new(inner)).chain(squares).collect());
    shape.extras_mut().compound_shape = true;
    let hook = |c: &Node| crate::outline_object(Some(&doc), c);
    assert!(compound_shape_area(Some(&doc), &shape, Some(&hook)).is_none());
    let moved = moved_group(vec![Arc::new(shape)], 3.0, 0.0);
    let art = starting_with_placed_room(room_for_one_image(), || shape_art(Some(&doc), &moved, Some(&hook))).unwrap();
    assert_eq!(images_and_effects(&art), (1, 0));
}

/// A compound shape whose members leave no area adds no shape, also when the group's effect gives each
/// shape a box. One past the budget takes part as its members, each with its own effect applied before
/// the one of the group, and its own fill adds nothing, also with a Pathfinder effect of its own.
#[test]
fn a_compound_shape_without_an_area_under_the_effect_of_a_group() {
    let mut apart = (*sq(2, 30.0, Color::BLACK)).clone();
    apart.extras_mut().shape_mode = ShapeMode::Intersect;
    let mut empty = Node::group(NodeId(10), vec![sq(1, 0.0, Color::BLACK), Arc::new(apart)]);
    empty.extras_mut().compound_shape = true;
    empty.appearance = black().into();
    let boxed = effect("convertToShape.rectangle", serde_json::json!({"relative": true, "extraW": 0, "extraH": 0}));
    for e in [boxed, scaled(200.0)] {
        let group = with_effect(Node::group(NodeId(40), vec![sq(3, 0.0, Color::WHITE), Arc::new(empty.clone())]), e);
        let ids: Vec<NodeId> = member_leaves(None, &group, None).iter().map(|l| l.id).collect();
        assert_eq!(ids, [NodeId(3)], "{:?}", group.appearance.effects);
    }

    // 200 squares in one place overlap in 19,900 pairs.
    let member = |id| Arc::new(with_effect((*sq(id, 0.0, Color::BLACK)).clone(), offset_10()));
    let mut many = Node::group(NodeId(10), (100..300).map(member).collect());
    many.extras_mut().compound_shape = true;
    many.appearance = black().into();
    assert!(compound_shape_area(None, &many, None).is_none());
    assert!(!compound_shape_too_complex(None, &many, None), "the path operations are not asked");
    let divided = with_effect(many.clone(), effect("pathfinder.divide", serde_json::json!({})));
    for many in [many, divided] {
        let own = many.appearance.effects.clone();
        let leaves = member_leaves(None, &with_effect(Node::group(NodeId(40), vec![Arc::new(many)]), scaled(50.0)), None);
        assert_eq!(leaves.len(), 200, "{own:?}");
        for leaf in &leaves {
            // 10 pt, offset by 10 pt on each side and then halved.
            let b = leaf.geometric_bounds().unwrap();
            assert!((b.width() - 15.0).abs() < 1e-3, "{own:?}, {:?}: {b:?}", leaf.id);
        }
    }
}

/// A Transform effect that moves art by 1 pt to the right.
fn moved_by_1() -> Effect {
    effect("distort.transform", serde_json::json!({"moveH": 1}))
}

/// `levels` containers in one another, each made by `container` of its id and members: the one inside
/// holds 200 squares in one place (19,900 overlapping pairs, past the limits) with ids from 100, and
/// each of the others the one before it and a square of its own, with ids from 2001.
fn nested_past_the_limits(levels: u64, container: impl Fn(u64, Vec<Arc<Node>>) -> Node) -> Node {
    let mut n = container(1000, (100..300).map(|id| sq(id, 0.0, Color::BLACK)).collect());
    for level in 1..levels {
        n = container(1000 + level, vec![Arc::new(n), sq(2000 + level, 0.0, Color::BLACK)]);
    }
    n
}

/// Compound shape `id` of `members`, without paint.
fn compound_of(id: u64, members: Vec<Arc<Node>>) -> Node {
    let mut shape = Node::group(NodeId(id), members);
    shape.extras_mut().compound_shape = true;
    shape
}

/// What `run` gives, and how many objects it looked at.
fn counting_walked<T>(run: impl FnOnce() -> T) -> (T, usize) {
    OBJECTS_WALKED.set(0);
    let out = run();
    (out, OBJECTS_WALKED.get())
}

/// Compound shapes nested in one another, each past the limits, take part as all their members, each
/// once and moved by every effect around it. The objects looked at grow with the members and the
/// levels, and are not doubled at each level: without effects each object is looked at once, and with a
/// Transform effect on each shape or on a group around each, a few times for each level.
#[test]
fn nested_compound_shapes_past_the_limits_are_walked_a_few_times_for_each_level() {
    let in_group = |id: u64, members| with_effect(Node::group(NodeId(id + 2000), vec![Arc::new(compound_of(id, members))]), moved_by_1());
    for levels in [2, 4, 8] {
        for (what, moves, n) in [
            ("without effects", false, nested_past_the_limits(levels, compound_of)),
            ("with effects", true, nested_past_the_limits(levels, |id, members| with_effect(compound_of(id, members), moved_by_1()))),
            ("in groups with effects", true, nested_past_the_limits(levels, in_group)),
        ] {
            let what = format!("{levels} levels {what}");
            let objects = n.count();
            let most = 6 * objects * levels as usize;

            let (leaves, walked) = counting_walked(|| member_leaves(None, &n, None));
            let ids: Vec<u64> = leaves.iter().map(|l| l.id.0).collect();
            assert_eq!(ids, (100..300).chain(2001..2000 + levels).collect::<Vec<_>>(), "{what}");
            for l in &leaves {
                let around = if l.id.0 < 2000 { levels } else { 2000 + levels - l.id.0 };
                let x = if moves { around as f64 } else { 0.0 };
                assert!(near(l.geometric_bounds().unwrap(), Rect::new(x, 0.0, x + 10.0, 10.0)), "{what}: {:?}", l.id);
            }
            if moves {
                assert!(walked <= most, "{what}: {walked} of {objects} objects, leaves");
                let whole = crate::try_whole_effects(|| member_leaves(None, &n, None).len());
                assert_eq!(whole, Err(crate::IncompleteEffect), "{what}");
            } else {
                assert_eq!(walked, objects, "{what}, leaves");
            }

            let (art, walked) = counting_walked(|| evaluate_container(None, &n));
            assert!(art.is_some(), "{what}");
            assert!(walked <= most, "{what}: {walked} of {objects} objects, evaluated");

            let (shapes, walked) = counting_walked(|| member_shapes(None, &Node::group(NodeId(1), vec![Arc::new(n)])));
            assert_eq!(shapes.len(), 199 + levels as usize, "{what}");
            assert!(walked <= most, "{what}: {walked} of {objects} objects, outlined");
        }
    }
}

/// The same goes for groups with a Pathfinder effect and a Transform effect: past the limits each gives
/// its members, and what is nested in them is looked at a few times for each level.
#[test]
fn nested_pathfinder_groups_past_the_limits_are_walked_a_few_times_for_each_level() {
    for levels in [2, 4, 12] {
        for trap in [false, true] {
            let n = nested_past_the_limits(levels, |id, members| moved_add(id, members, trap));
            let (art, walked) = counting_walked(|| evaluate_container(None, &n).unwrap());
            let mut squares = 0;
            art.walk(&mut |c| squares += usize::from(c.path_data().is_some()));
            assert_eq!(squares, 199 + levels as usize, "{levels} levels, trap {trap}");
            assert!(walked <= 6 * n.count() * levels as usize, "{levels} levels, trap {trap}: {walked} of {} objects", n.count());
        }
    }
}

/// Group `id` of `members` with an Add effect and a Transform effect, below a Trap effect with `trap`.
fn moved_add(id: u64, members: Vec<Arc<Node>>, trap: bool) -> Node {
    let mut group = Node::group(NodeId(id), members);
    if trap {
        group = with_effect(group, effect(crate::trap::TRAP, serde_json::json!({})));
    }
    with_effect(with_effect(group, effect("pathfinder.add", serde_json::json!({}))), moved_by_1())
}

/// Compound shapes with a Transform effect and groups with an Add effect and a Transform effect, one
/// around the other past the limits, are looked at a few times for each level too, also where the groups
/// have a Trap effect, which takes no part in the operation around them.
#[test]
fn compound_shapes_and_pathfinder_groups_in_turn_past_the_limits_are_walked_a_few_times_for_each_level() {
    let levels = 12;
    for trap in [false, true] {
        let n = nested_past_the_limits(levels, |id, members| {
            if id % 2 == 0 { moved_add(id, members, trap) } else { with_effect(compound_of(id, members), moved_by_1()) }
        });
        let objects = n.count();
        let most = 6 * objects * levels as usize;
        let (leaves, walked) = counting_walked(|| member_leaves(None, &n, None));
        let ids: Vec<u64> = leaves.iter().map(|l| l.id.0).collect();
        assert_eq!(ids, (100..300).chain(2001..2000 + levels).collect::<Vec<_>>(), "trap {trap}");
        assert!(walked <= most, "trap {trap}: {walked} of {objects} objects, leaves");
        let (art, walked) = counting_walked(|| evaluate_container(None, &n));
        assert!(art.is_some(), "trap {trap}");
        assert!(walked <= most, "trap {trap}: {walked} of {objects} objects, evaluated");
    }
}

/// A member whose operation leaves nothing takes part without area once at each level of a nest past the
/// limits, and the look for what it was made of does not repeat at each level.
#[test]
fn members_without_an_area_in_nested_compound_shapes_past_the_limits_are_walked_a_few_times_for_each_level() {
    let levels = 8;
    let with_emptied = |id: u64, mut members: Vec<Arc<Node>>| {
        let apart = Node::group(NodeId(2000 + id), vec![sq(3000 + id, 0.0, Color::BLACK), sq(4000 + id, 50.0, Color::BLACK)]);
        members.push(Arc::new(with_effect(apart, effect("pathfinder.intersect", serde_json::json!({})))));
        compound_of(id, members)
    };
    let gather = |n: &Node| {
        let mut out = vec![];
        let ((), walked) = counting_walked(|| leaves(None, n, None, &SymbolNodes::default(), &mut out));
        assert!(walked <= 6 * n.count() * levels as usize, "{walked} of {} objects", n.count());
        out
    };
    let out = gather(&nested_past_the_limits(levels, with_emptied));
    let emptied: Vec<u64> = out.iter().filter(|l| is_empty_operand(l)).map(|l| l.id.0).collect();
    assert_eq!(emptied, (3000..3000 + levels).collect::<Vec<_>>());
    assert_eq!(out.len(), 199 + 2 * levels as usize);

    let mut moved = gather(&nested_past_the_limits(levels, |id, members| with_effect(with_emptied(id, members), moved_by_1())));
    moved.retain(|l| !is_empty_operand(l));
    assert_eq!(moved.len(), 199 + levels as usize);
}

/// The art of symbols in compound shapes past the limits counts once toward the limit on symbol art,
/// at any depth of nesting. With room for the first instance only, none takes part, and the objects
/// looked at do not double at each level.
#[test]
fn symbols_in_nested_compound_shapes_past_the_limits_count_once() {
    let doc = doc_with_symbols(vec![("s", Node::group(NodeId(20), vec![sq(7, 0.0, Color::BLACK)]))]);
    let hook = |c: &Node| crate::outline_object(Some(&doc), c);
    let gather = |n: &Node, room: u64| {
        let nodes = SymbolNodes::default();
        nodes.restart_with(room);
        let mut out = vec![];
        let ((), walked) = counting_walked(|| leaves(Some(&doc), n, Some(&hook), &nodes, &mut out));
        (out.iter().map(|l| l.id.0).collect::<Vec<_>>(), room - nodes.left(), walked)
    };
    let (ids, once, _) = gather(&instance_of(6, "s"), 1000);
    assert_eq!(ids, [7]);
    assert!(once > 0);

    let levels = 8;
    let n = nested_past_the_limits(levels, |id, mut members| {
        members.push(Arc::new(instance_of(6, "s")));
        compound_of(id, members)
    });
    let (ids, used, _) = gather(&n, 1000);
    assert_eq!(ids.iter().filter(|id| **id == 7).count(), 8);
    assert_eq!(ids.len(), 200 + 7 + 8);
    assert_eq!(used, 8 * once);

    let (ids, _, walked) = gather(&n, once);
    assert_eq!(ids, (100..300).chain(2001..2008).collect::<Vec<_>>());
    assert!(walked <= 6 * n.count() * levels as usize, "{walked} of {} objects", n.count());
}

/// Two compound shapes with one id and as many members in one evaluation: the one past the limits gives
/// its members each time, and the other its area.
#[test]
fn compound_shapes_with_one_id_past_and_within_the_limits_keep_their_own_answers() {
    let past = Arc::new(compound_of(10, (100..300).map(|id| sq(id, 0.0, Color::BLACK)).collect()));
    let within = Arc::new(compound_of(10, (0..200).map(|i| sq(100 + i, 20.0 * i as f64, Color::BLACK)).collect()));
    let n = Node::group(NodeId(1), vec![past.clone(), within, past]);
    let leaves = member_leaves(None, &n, None);
    assert_eq!(leaves.len(), 401);
    let areas: Vec<usize> = leaves.iter().enumerate().filter(|(_, l)| l.id == NodeId(10)).map(|(i, _)| i).collect();
    assert_eq!(areas, [200]);
    assert!((shape_area(&leaves[200]) - 20_000.0).abs() < 0.1);
}

/// A shape found past the limits for its symbol art counts that art as past the limit each time it is
/// asked for. Its answer ends with the evaluation, and is not the one for its effects, without type and
/// symbols, or with more room for symbol art.
#[test]
fn a_shape_past_the_limit_on_symbol_art_is_past_it_again() {
    let shape = compound_of(10, vec![sq(1, 0.0, Color::BLACK)]);
    let spent = SymbolNodes::default();
    spent.charge_count(u64::MAX);
    let nodes = SymbolNodes::default();
    let with_room = |left: u64| {
        let nodes = SymbolNodes::default();
        nodes.restart_with(left);
        nodes
    };
    {
        let _scope = RefusedScope::enter(None);
        assert!(matches!(RefusedScope::enter(None), RefusedScope::Part { drawing: false }), "the same evaluation goes on");
        // Found with room for 10 objects, in the operation or in the drawing around it.
        note_refused(&shape, PastBudget::Area, true, &spent, CountedArt::now(&with_room(10)));
        assert!(!refused_before(&shape, None, true, &with_room(11)), "more room in the operation");
        assert!(refused_before(&shape, None, true, &with_room(9)), "less room in the operation");
        let drawn = compound_of(11, vec![sq(2, 0.0, Color::BLACK)]);
        with_placed_room(10, || note_refused(&drawn, PastBudget::Area, true, &spent, CountedArt::now(&nodes)));
        assert!(!refused_before(&drawn, None, true, &nodes), "outside the drawing");
        assert!(!with_placed_room(11, || refused_before(&drawn, None, true, &with_room(100))), "more room in the drawing");
        assert!(with_placed_room(9, || refused_before(&drawn, None, true, &with_room(100))), "less room in the drawing");

        note_refused(&shape, PastBudget::Area, true, &spent, CountedArt::now(&nodes));
        assert!(!refused_before(&shape, None, false, &nodes));
        assert!(!refused_before(&shape, Some(&[]), true, &nodes));
        {
            let doc = Document::new(100.0, 100.0);
            let _other = RefusedScope::enter(Some(&doc));
            assert!(!refused_before(&shape, None, true, &nodes), "another document");
        }
        assert!(!nodes.spent());
        assert!(refused_before(&shape, None, true, &nodes));
        assert!(nodes.spent());
    }
    assert!(!refused_before(&shape, None, true, &nodes), "after the evaluation");
}

/// What a hook of the caller's makes of the members does not stand for how they are drawn, and what is
/// found while drawing does not stand for that hook, also when both are in one evaluation.
#[test]
fn a_shape_past_the_limits_with_one_outline_hook_is_gathered_with_another() {
    let shape = compound_of(10, vec![sq(1, 0.0, Color::BLACK)]);
    let nodes = SymbolNodes::default();
    let refused = || refused_before(&shape, None, true, &nodes);
    let _scope = RefusedScope::enter(None);
    {
        let _drawing = RefusedScope::enter_drawing(None);
        note_refused(&shape, PastBudget::Area, true, &nodes, CountedArt::now(&nodes));
        assert!(refused(), "drawn again");
    }
    assert!(!refused(), "with the caller's hook");
    note_refused(&shape, PastBudget::Area, true, &nodes, CountedArt::now(&nodes));
    assert!(refused(), "with the caller's hook again");
    {
        let _clip = RefusedScope::with_own_hook();
        assert!(!refused(), "with the hook of a clipping path");
    }
    assert!(refused(), "after the clipping path");
}

/// An answer for a later effect of a group stands only for the same effects and visible fill of its own,
/// and one for its members stands for any effects. Both stand only for the same art around the group:
/// an envelope, a clipping path or the art of a symbol.
#[test]
fn a_shape_past_the_limits_is_gathered_again_with_another_fill_or_in_other_art() {
    let nodes = SymbolNodes::default();
    let _scope = RefusedScope::enter(None);
    let note = |n: &Node, past: PastBudget| note_refused(n, past, true, &nodes, CountedArt::now(&nodes));
    let refused = |n: &Node, effects: Option<&[Effect]>| refused_before(n, effects, true, &nodes);

    let add = [effect("pathfinder.add", serde_json::json!({}))];
    let divide = [effect("pathfinder.divide", serde_json::json!({}))];
    let plain = Node::group(NodeId(10), vec![sq(1, 0.0, Color::BLACK)]);
    let mut filled = plain.clone();
    filled.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)))];
    note(&plain, PastBudget::Later(add.to_vec(), false));
    assert!(refused(&plain, Some(&add)));
    assert!(!refused(&plain, Some(&divide)), "with another effect");
    assert!(!refused(&plain, None), "as an area");
    assert!(!refused(&filled, Some(&add)), "with a fill of its own");
    note(&filled, PastBudget::Later(add.to_vec(), true));
    assert!(refused(&filled, Some(&add)));

    let taken_in = Node::group(NodeId(13), vec![sq(4, 0.0, Color::BLACK)]);
    note(&taken_in, PastBudget::Members);
    assert!(refused(&taken_in, Some(&add)) && refused(&taken_in, Some(&divide)));
    assert!(!refused(&taken_in, None), "the members as an area");

    let mapped = compound_of(11, vec![sq(2, 0.0, Color::BLACK)]);
    nodes.for_envelope(|| note(&mapped, PastBudget::Area));
    assert!(!refused(&mapped, None), "outside the envelope");
    assert!(nodes.for_envelope(|| refused(&mapped, None)));

    let clipping = compound_of(14, vec![sq(5, 0.0, Color::BLACK)]);
    in_region(true, || note(&clipping, PastBudget::Area));
    assert!(!refused(&clipping, None), "outside the clipping path");
    assert!(in_region(true, || refused(&clipping, None)));

    let shown = compound_of(12, vec![sq(3, 0.0, Color::BLACK)]);
    let (s, t) = (["s".to_string()], ["t".to_string()]);
    in_symbols(&s, || note(&shown, PastBudget::Area));
    assert!(!refused(&shown, None), "outside the symbol");
    assert!(!in_symbols(&t, || refused(&shown, None)), "in another symbol");
    assert!(in_symbols(&s, || refused(&shown, None)));
}

/// An answer found before the total of placed art was past its limit does not stand after it, and one
/// found where a limit left members without their own effects does not stand where they get them.
#[test]
fn a_shape_past_the_limits_is_gathered_again_when_its_members_are_drawn_in_another_way() {
    let nodes = SymbolNodes::default();
    let _scope = RefusedScope::enter(None);
    let note = |n: &Node| note_refused(n, PastBudget::Area, true, &nodes, CountedArt::now(&nodes));
    let refused = |n: &Node| refused_before(n, None, true, &nodes);

    let placed = compound_of(10, vec![sq(1, 0.0, Color::BLACK)]);
    note(&placed);
    with_placed_room(0, || {
        assert!(refused(&placed), "a full total");
        DRAWN_PLACED.set((u64::MAX, (false, false)));
        assert!(!refused(&placed), "a total past the limit");
        note(&placed);
        assert!(refused(&placed));
    });

    let visited = compound_of(11, vec![sq(2, 0.0, Color::BLACK)]);
    with_members_spent(|| note(&visited));
    assert!(!refused(&visited), "outside the drawing");
    assert!(!with_members_left(1, || refused(&visited)), "with a member left to visit");
    assert!(with_members_spent(|| refused(&visited)));
    note(&visited);
    assert!(refused(&visited) && with_members_spent(|| refused(&visited)));

    let (whole, deep, around) =
        (compound_of(13, vec![sq(4, 0.0, Color::BLACK)]), compound_of(14, vec![sq(5, 0.0, Color::BLACK)]), compound_of(15, vec![]));
    {
        let _outer = DrawnFrame::enter().unwrap();
        note(&whole);
        // Members nested too deep stay as they are while those of `deep` are gathered.
        let counted = CountedArt::now(&nodes);
        let running = DRAWN.replace((vectorcraft_doc::depth::MAX_DEPTH, 0));
        assert!(DrawnFrame::enter().is_none());
        DRAWN.set(running);
        note_refused(&deep, PastBudget::Area, true, &nodes, counted);
        let _inner = DrawnFrame::enter().unwrap();
        // So it is for a shape that `deep` is found in again.
        let counted = CountedArt::now(&nodes);
        assert!(refused(&deep), "deeper");
        note_refused(&around, PastBudget::Area, true, &nodes, counted);
        assert!(refused(&around));
    }
    assert!(refused(&whole), "no member was too deep");
    assert!(!refused(&deep), "less deep");
    assert!(!refused(&around), "less deep, around it");

    let worked = compound_of(12, vec![sq(3, 0.0, Color::BLACK)]);
    let made = vectorcraft_doc::live::with_placement_work(&mut 0, || {
        assert!(!vectorcraft_doc::live::reserve_placement_work(|| 1));
        note(&worked);
        assert!(refused(&worked));
        ((), 0)
    });
    assert!(made.is_none());
    assert!(!refused(&worked), "without the limit on the work");
}

/// The 3D art of members can have more shapes than the members have, so an answer found while members
/// take part with it does not stand where they keep their 3D effects, nor the other way round. One found
/// with less room for that art, or with images built in place of its faces, does not stand either.
#[test]
fn a_shape_past_the_limits_is_gathered_again_when_its_members_have_other_3d_art() {
    let nodes = SymbolNodes::default();
    let _scope = RefusedScope::enter(None);
    let note = |n: &Node| note_refused(n, PastBudget::Area, true, &nodes, CountedArt::now(&nodes));
    let refused = |n: &Node| refused_before(n, None, true, &nodes);

    let drawn = compound_of(10, vec![sq(1, 0.0, Color::BLACK)]);
    note(&drawn);
    assert!(refused(&drawn));
    assert!(!keeping_three_d_members(|| refused(&drawn)), "where members keep their 3D effects");
    assert!(!three_d::with_three_d_room(0, || refused(&drawn)), "without room for the art");
    assert!(!drawing_three_d_members(false, || refused(&drawn)), "with images");
    assert!(!measuring_beside_members(|| refused(&drawn)), "with the members beside the art");
    assert!(!limiting_dropped_work(|| three_d::with_dropped_room(0, || refused(&drawn))), "after too many dropped tries");
    assert!(refused(&drawn));

    let kept = compound_of(11, vec![sq(2, 0.0, Color::BLACK)]);
    keeping_three_d_members(|| note(&kept));
    assert!(!refused(&kept), "where the 3D art takes part");
    assert!(keeping_three_d_members(|| refused(&kept)));
    assert!(keeping_three_d_members(|| three_d::with_three_d_room(0, || refused(&kept))), "the room does not matter there");
}

/// The art of a symbol keeps its ids wherever it is placed, so the answers for its placements are kept
/// apart by where they lie, and looking one up does not go through those of all the others.
#[test]
fn answers_for_the_placements_of_a_shape_past_the_limits_are_kept_apart() {
    let nodes = SymbolNodes::default();
    let _scope = RefusedScope::enter(None);
    let paths = |i: i32| Node::group(NodeId(2), vec![sq(1, f64::from(i) * 20.0, Color::BLACK)]);
    let instances = |i: i32| {
        let xf = craft_geom::Affine::rotate(f64::from(i) * 0.1);
        Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "s".into(), xf })
    };
    let mut placements: Vec<Node> = (0..50).flat_map(|i| [paths(i), instances(i)]).map(|n| compound_of(10, vec![Arc::new(n)])).collect();
    for n in &placements {
        assert!(!refused_before(n, None, true, &nodes));
        note_refused(n, PastBudget::Area, true, &nodes, CountedArt::now(&nodes));
    }
    // The first square starts at 0, which is the same place as -0.
    placements.push(compound_of(10, vec![Arc::new(Node::group(NodeId(2), vec![sq(1, -0.0, Color::BLACK)]))]));
    assert_eq!(placements.len(), 101);
    assert!(placements.iter().all(|n| refused_before(n, None, true, &nodes)));
    let most = REFUSED.with_borrow(|refused| refused.as_ref().and_then(|r| r.shapes.values().map(Vec::len).max()));
    assert_eq!(most, Some(1));
}

/// A compound shape whose symbol art passes a caller's room is combined where another caller has more
/// room, also in the evaluation that found it past the smaller one.
#[test]
fn a_compound_shape_past_one_callers_room_is_combined_within_a_larger_one() {
    let squares = (0..8).map(|i| sq(0, f64::from(i) * 20.0, Color::BLACK)).collect();
    let doc = doc_with_symbols(vec![("Squares", Node::group(NodeId(0), squares))]);
    let instance = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "Squares".into(), xf: craft_geom::Affine::IDENTITY });
    let shape = compound_of(10, vec![Arc::new(instance)]);
    let _scope = RefusedScope::enter(Some(&doc));
    assert!(compound_shape_area_within(Some(&doc), &shape, 3).is_none(), "no room for the instance");
    let (area, _) = compound_shape_area_within(Some(&doc), &shape, 1000).unwrap();
    assert!((po::area(&area, FillRule::NonZero).abs() - 800.0).abs() < 0.01);
}

/// A shape refused because the steps for 3D geometry were spent is combined where that limit does not
/// hold, also in the evaluation that refused it. Once they are spent, no members are gathered for an
/// operation that would not run.
#[test]
fn a_shape_refused_for_the_steps_of_3d_geometry_is_combined_without_that_limit() {
    use vectorcraft_three_d::{spend_geometry_work, whole_geometry_work, within_geometry_work};
    let _scope = RefusedScope::enter(None);
    let mut shape = group_with("pathfinder.add");
    let shapes_of = |g: &Node| pathfinder_children(None, g, None).unwrap().len();
    let limited = within_geometry_work(1, || (shapes_of(&shape), whole_geometry_work(|| shapes_of(&shape))));
    assert_eq!(limited, (2, 1), "both members inside the limit, one shape without it");
    let walked = |f: &dyn Fn()| {
        within_geometry_work(0, || {
            assert!(!spend_geometry_work(1));
            let before = OBJECTS_WALKED.get();
            f();
            OBJECTS_WALKED.get() - before
        })
    };
    assert_eq!(walked(&|| assert_eq!(shapes_of(&shape), 2)), 0);
    shape.appearance.effects.clear();
    shape.extras_mut().compound_shape = true;
    let has_area = |g: &Node| compound_shape_area(None, g, None).is_some();
    let limited = within_geometry_work(1, || (has_area(&shape), whole_geometry_work(|| has_area(&shape))));
    assert_eq!(limited, (false, true));
    assert_eq!(walked(&|| assert!(!has_area(&shape))), 0);
}

/// The members of a group stay when the steps for 3D geometry end while the region that a clip group in it
/// clips to is worked out: the art is not taken for hidden.
#[test]
fn a_clip_region_refused_for_the_steps_of_3d_geometry_hides_no_art() {
    use vectorcraft_three_d::within_geometry_work;
    let _scope = RefusedScope::enter(None);
    let part = |id, x: f64| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 100.0, x + 40.0, 150.0)), Appearance::default()));
    let mut overlap = Node::group(NodeId(130), vec![part(131, 700.0), part(132, 710.0)]);
    overlap.extras_mut().clip_intersect = true;
    assert!(overlap.clips_by_overlap());
    let mut group = group_with("pathfinder.divide");
    let mut other = clip_group_of(overlap.clone());
    other.id = NodeId(133);
    *group.children_mut().unwrap() = vec![Arc::new(clip_group_of(overlap)), Arc::new(other)];
    let whole = pathfinder_children(None, &group, None).unwrap();
    let bounds = whole.iter().filter_map(|n| n.geometric_bounds()).reduce(|a, b| a.union(b)).unwrap();
    assert!(near(bounds, Rect::new(710.0, 100.0, 740.0, 150.0)), "{bounds:?}");
    let mut refused = 0;
    for limit in (0..24).map(|i| 1 << i) {
        let members = within_geometry_work(limit, || pathfinder_children(None, &group, None).unwrap());
        assert!(!members.is_empty(), "the art stays with {limit} steps");
        refused += usize::from(members.iter().any(|n| n.clips()));
    }
    assert!((1..24).contains(&refused), "refused for {refused} of the limits");
}

/// The members of nested compound shapes past the limits are visited a few times for each level, so a
/// nest that visits fewer members than the drawing may gives each of them its own effects.
#[test]
fn members_of_nested_compound_shapes_past_the_limits_all_get_their_effects() {
    let levels = 8;
    let n = nested_past_the_limits(levels, |id, members| with_effect(compound_of(id, members), moved_by_1()));
    let visits = 3 * levels * n.count() as u64;
    let art = with_members_left(visits, || evaluate_container(None, &n).unwrap());
    let (paths, _, effects) = paths_and_rest(&art);
    assert_eq!(effects, 0, "every shape's own effect is applied");
    let moves: Vec<f64> = std::iter::repeat_n(8.0, 200).chain((1..8).rev().map(f64::from)).collect();
    assert_eq!(paths.len(), moves.len());
    for (i, (path, x)) in paths.iter().zip(moves).enumerate() {
        assert!(near(*path, Rect::new(x, 0.0, x + 10.0, 10.0)), "square {i}: {path:?}");
    }
}

/// The ruler guides of a layer with a Pathfinder effect, a Transform effect that copies its art, or
/// fills and strokes of its own take no part: they stay last in the layer, once and unchanged.
#[test]
fn a_layers_ruler_guides_stay_last_through_its_effects() {
    use vectorcraft_doc::LayerColor;
    let guide = |id, pos| Arc::new(Node::new(NodeId(id), NodeKind::RulerGuide { vertical: true, pos, angle: 0.0, artboard: None }));
    let layer = |effect: &str, params: serde_json::Value| {
        let mut l = Node::layer(NodeId(10), "Layer 1", LayerColor::Preset(0));
        if let Some(ch) = l.children_mut() {
            *ch = vec![sq(1, 0.0, Color::rgb(1.0, 0.0, 0.0)), sq(2, 5.0, Color::rgb(0.0, 0.0, 1.0)), guide(20, 3.0), guide(21, 8.0)];
        }
        l.appearance.effects.push(Effect { id: effect.into(), params, visible: true });
        l
    };
    let tail = |n: &Node| {
        let ch = n.children().unwrap();
        assert_eq!(ch.iter().filter(|c| c.is_ruler_guide()).count(), 2, "each guide once");
        ch.iter().rev().take(2).map(|c| c.kind.clone()).collect::<Vec<_>>()
    };
    let guides = vec![guide(21, 8.0).kind.clone(), guide(20, 3.0).kind.clone()];

    let add = layer("pathfinder.add", serde_json::json!({}));
    let out = pathfinder_children(None, &add, None).unwrap();
    assert_eq!(out.len(), 3, "the united area, then the two guides");
    assert!((area(&out[0]) - 150.0).abs() < 0.01);
    assert!(out[1].is_ruler_guide() && out[2].is_ruler_guide());
    assert_eq!(tail(&evaluate_container(None, &add).unwrap()), guides);

    let copies = layer("distort.transform", serde_json::json!({"moveH": 30, "copies": 2}));
    let art = evaluate_container(None, &copies).unwrap();
    assert_eq!(tail(&art), guides);
    assert_eq!(art.children().unwrap().len(), 5, "three groups of the art, then the two guides");
    let mut art = copies.clone();
    let fx: Vec<_> = copies.appearance.effects.iter().collect();
    crate::reshape::reshape_leaves(&mut art, &fx, &copies.appearance.effects, crate::reshape::ArtOf::MEMBERS, None);
    assert_eq!(tail(&art), guides);
    assert_eq!(art.children().unwrap().len(), 5, "reshaped as members too");

    let mut painted = layer("distort.transform", serde_json::json!({"moveH": 30}));
    painted.appearance.items = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).items;
    assert_eq!(tail(&evaluate_container(None, &painted).unwrap()), guides);
}

/// The ruler guides of a sublayer in a layer with a Pathfinder effect, or a Transform effect that
/// copies its art, stay on a layer of the evaluated art, once, hidden and locked as the sublayer is.
#[test]
fn a_sublayers_ruler_guides_survive_its_layers_effects() {
    use vectorcraft_doc::LayerColor;
    let layer = |effect: &str, params: serde_json::Value, shown: bool| {
        let mut sub = Node::layer(NodeId(11), "Sub", LayerColor::Preset(1));
        (sub.visible, sub.locked) = (shown, !shown);
        if let Some(ch) = sub.children_mut() {
            *ch = vec![
                sq(2, 5.0, Color::rgb(0.0, 0.0, 1.0)),
                Arc::new(Node::new(NodeId(20), NodeKind::RulerGuide { vertical: true, pos: 3.0, angle: 0.0, artboard: None })),
            ];
        }
        let mut l = Node::layer(NodeId(10), "Layer 1", LayerColor::Preset(0));
        if let Some(ch) = l.children_mut() {
            *ch = vec![sq(1, 0.0, Color::rgb(1.0, 0.0, 0.0)), Arc::new(sub)];
        }
        l.appearance.effects.push(Effect { id: effect.into(), params, visible: true });
        l
    };
    // The guides found where ruler guides are looked for: directly in a layer or sublayer.
    fn listed(n: &Node, out: &mut Vec<(NodeId, bool, bool)>) {
        for c in n.children().into_iter().flatten() {
            if c.is_ruler_guide() {
                out.push((c.id, c.visible, c.locked));
            } else if c.is_layer() {
                listed(c, out);
            }
        }
    }
    for (effect, params) in [("pathfinder.add", serde_json::json!({})), ("distort.transform", serde_json::json!({"moveH": 30, "copies": 2}))] {
        for shown in [true, false] {
            let art = evaluate_container(None, &layer(effect, params.clone(), shown)).unwrap();
            let mut found = vec![];
            listed(&art, &mut found);
            assert_eq!(found, [(NodeId(20), shown, !shown)], "{effect}: the sublayer's guide, once, on a layer");
        }
    }
}

/// A sublayer's ruler guide inside a hidden or locked group stays hidden or locked when its layer's
/// Pathfinder effect moves it onto the layer, as the group made it.
#[test]
fn a_sublayers_ruler_guide_in_a_hidden_or_locked_group_stays_hidden_or_locked() {
    use vectorcraft_doc::LayerColor;
    for (hidden, locked) in [(true, false), (false, true), (false, false)] {
        let mut sub = Node::layer(NodeId(11), "Sub", LayerColor::Preset(1));
        if let Some(ch) = sub.children_mut() {
            *ch = vec![
                sq(2, 5.0, Color::rgb(0.0, 0.0, 1.0)),
                Arc::new(Node::new(NodeId(20), NodeKind::RulerGuide { vertical: true, pos: 3.0, angle: 0.0, artboard: None })),
            ];
        }
        let mut group = Node::group(NodeId(12), vec![Arc::new(sub)]);
        (group.visible, group.locked) = (!hidden, locked);
        let mut l = Node::layer(NodeId(10), "Layer 1", LayerColor::Preset(0));
        if let Some(ch) = l.children_mut() {
            *ch = vec![sq(1, 0.0, Color::rgb(1.0, 0.0, 0.0)), Arc::new(group)];
        }
        l.appearance.effects.push(Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
        let art = evaluate_container(None, &l).unwrap();
        let guides: Vec<_> = art.children().into_iter().flatten().filter(|c| c.is_ruler_guide()).map(|c| (c.id, c.visible, c.locked)).collect();
        assert_eq!(guides, [(NodeId(20), !hidden, locked)], "hidden {hidden}, locked {locked}");
    }
}

/// Gathering the ruler guides of nested sublayers, and of a sublayer inside nested groups, looks
/// at each member at every depth once, and takes the same guides, in the same order and
/// state, as a layer's effects keep.
#[test]
fn gathering_sublayer_ruler_guides_looks_at_each_member_once() {
    use std::cell::Cell;
    use vectorcraft_doc::LayerColor;
    const CHAIN: u64 = 6;
    let guide = |id| Arc::new(Node::new(NodeId(id), NodeKind::RulerGuide { vertical: true, pos: id as f64, angle: 0.0, artboard: None }));
    let layer = |id, children: Vec<Arc<Node>>| {
        let mut l = Node::layer(NodeId(id), "Sub", LayerColor::Preset(1));
        if let Some(ch) = l.children_mut() {
            *ch = children;
        }
        l
    };
    // Sublayers nested CHAIN deep, each holding the next before its own art and guide. The second
    // is hidden and the fourth locked.
    let first_guide = guide(201);
    let mut chain = layer(100 + CHAIN, vec![sq(300 + CHAIN, 0.0, Color::BLACK), guide(200 + CHAIN)]);
    for depth in (1..CHAIN).rev() {
        let own = if depth == 1 { first_guide.clone() } else { guide(200 + depth) };
        chain = layer(100 + depth, vec![Arc::new(chain), sq(300 + depth, 0.0, Color::BLACK), own]);
        (chain.visible, chain.locked) = (depth != 2, depth == 4);
    }
    let second_guide = chain.children().and_then(|c| c[0].children()).map(|c| c[2].clone()).unwrap();
    // A sublayer inside five nested groups, the third of them locked.
    let mut groups = layer(450, vec![guide(250), sq(350, 0.0, Color::BLACK)]);
    for depth in (1..=5).rev() {
        groups = Node::group(NodeId(400 + depth), vec![Arc::new(groups)]);
        groups.locked = depth == 3;
    }
    let free = Arc::new(Node::group(NodeId(500), vec![sq(501, 0.0, Color::BLACK), sq(502, 5.0, Color::BLACK)]));
    // A sublayer with no guide, its group holding none either.
    let quiet = Node::group(NodeId(601), vec![sq(602, 0.0, Color::BLACK), sq(603, 5.0, Color::BLACK)]);
    let quiet = Arc::new(layer(600, vec![Arc::new(quiet)]));
    let mut root = layer(10, vec![sq(1, 0.0, Color::rgb(1.0, 0.0, 0.0)), Arc::new(chain), Arc::new(groups), free.clone(), quiet.clone(), guide(20)]);
    fn members(n: &Node) -> usize {
        n.children().into_iter().flatten().map(|c| 1 + members(c)).sum()
    }
    let expected: Vec<_> = (1..=CHAIN).map(|depth| (NodeId(200 + depth), depth < 2, depth >= 4)).chain([(NodeId(250), true, true)]).collect();
    let state = |g: &[Arc<Node>]| g.iter().map(|g| (g.id, g.visible, g.locked)).collect::<Vec<_>>();

    let mut m = root.clone();
    let looked = Cell::new(0_usize);
    let is_guide = |n: &Node| {
        looked.set(looked.get() + 1);
        n.is_ruler_guide()
    };
    let mut taken = vec![];
    take_sublayer_guides(&mut m, &mut taken, &is_guide);
    assert_eq!(looked.get(), members(&root), "each member is looked at once, those of guide-free containers included");
    assert_eq!(taken[0].id, NodeId(20), "the layer's own guide comes first");
    assert_eq!(state(&taken[1..]), expected, "a sublayer's own guides, then its sublayers', each once");
    assert!(Arc::ptr_eq(&taken[1], &first_guide), "a guide with nothing to change is not copied");
    assert!(!Arc::ptr_eq(&taken[2], &second_guide), "a guide made hidden is copied");
    assert!(second_guide.visible, "the guide as it was stays as it was");
    let ch = m.children().unwrap();
    assert_eq!(ch.len(), 5, "the layer's own guide is taken");
    assert!(Arc::ptr_eq(&ch[3], &free), "a member with no sublayer guide is not copied");
    assert!(Arc::ptr_eq(&ch[4], &quiet), "a sublayer with no guide is not copied");
    let ids = |n: &Node| n.children().into_iter().flatten().map(|c| c.id).collect::<Vec<_>>();
    assert_eq!(ids(&ch[1]), [NodeId(102), NodeId(301)], "the sublayer's art stays, in order");
    assert_eq!(ids(&root.children().unwrap()[1]), [NodeId(102), NodeId(301), NodeId(201)], "the source keeps its guides");

    fn found(n: &Node, out: &mut Vec<NodeId>) {
        for c in n.children().into_iter().flatten() {
            if c.is_ruler_guide() {
                out.push(c.id);
            }
            found(c, out);
        }
    }
    for (effect, params) in [("pathfinder.add", serde_json::json!({})), ("distort.transform", serde_json::json!({"moveH": 30, "copies": 2}))] {
        root.appearance.effects = vec![Effect { id: effect.into(), params, visible: true }];
        let art = evaluate_container(None, &root).unwrap();
        let ch = art.children().unwrap();
        let tail = &ch[ch.len() - expected.len() - 1..];
        assert_eq!(tail[0].id, NodeId(20), "{effect}: the layer's own guide comes first");
        assert_eq!(state(&tail[1..]), expected, "{effect}: then the sublayers' guides");
        let mut all = vec![];
        found(&art, &mut all);
        assert_eq!(all.len(), expected.len() + 1, "{effect}: each guide once");
    }
}

/// Where each ruler guide in `n` is, at every depth, with its position, visibility and lock.
fn ruler_guides_in(n: &Node, out: &mut Vec<(NodeId, NodeKind, bool, bool)>) {
    for c in n.children().into_iter().flatten() {
        if c.is_ruler_guide() {
            out.push((c.id, c.kind.clone(), c.visible, c.locked));
        }
        ruler_guides_in(c, out);
    }
}

/// A ruler guide in a layer inside a group inside a sublayer that holds no guide of its own, at
/// any depth of that pattern, survives its layer's Pathfinder effect or Transform copies once, last
/// in the layer, hidden or locked when any container on its way was.
#[test]
fn a_ruler_guide_below_a_guide_free_sublayer_and_a_group_survives_its_layers_effects() {
    use vectorcraft_doc::LayerColor;
    let layer = |id, children: Vec<Arc<Node>>, (hidden, locked): (bool, bool)| {
        let mut l = Node::layer(NodeId(id), "Sub", LayerColor::Preset(1));
        if let Some(ch) = l.children_mut() {
            *ch = children;
        }
        (l.visible, l.locked) = (!hidden, locked);
        Arc::new(l)
    };
    let group = |id, children: Vec<Arc<Node>>, (hidden, locked): (bool, bool)| {
        let mut g = Node::group(NodeId(id), children);
        (g.visible, g.locked) = (!hidden, locked);
        Arc::new(g)
    };
    let kind = NodeKind::RulerGuide { vertical: false, pos: 7.0, angle: 0.0, artboard: None };
    let states = [(false, false), (true, false), (false, true)];
    for (effect, params) in [("pathfinder.add", serde_json::json!({})), ("distort.transform", serde_json::json!({"moveH": 30, "copies": 2}))] {
        for depth in 1..=3_u64 {
            for sub in states {
                for grp in states {
                    for inner in states {
                        // Layer 10 → sublayer → group → … → layer holding the guide, the pattern
                        // repeated `depth` times; only the innermost layer holds a guide.
                        let mut n = layer(900, vec![sq(901, 0.0, Color::BLACK), Arc::new(Node::new(NodeId(20), kind.clone()))], inner);
                        for d in (0..depth).rev() {
                            let (s, g) = if d == 0 { (sub, grp) } else { ((false, false), (false, false)) };
                            n = group(700 + d, vec![sq(710 + d, 5.0, Color::BLACK), n], g);
                            n = layer(800 + d, vec![n, sq(810 + d, 2.0, Color::BLACK)], s);
                        }
                        let mut root = Node::layer(NodeId(10), "Layer 1", LayerColor::Preset(0));
                        if let Some(ch) = root.children_mut() {
                            *ch = vec![sq(1, 0.0, Color::rgb(1.0, 0.0, 0.0)), n];
                        }
                        root.appearance.effects.push(Effect { id: effect.into(), params: params.clone(), visible: true });
                        let art = evaluate_container(None, &root).unwrap();
                        let (hidden, locked) = (sub.0 || grp.0 || inner.0, sub.1 || grp.1 || inner.1);
                        let mut all = vec![];
                        ruler_guides_in(&art, &mut all);
                        let case = format!("{effect}, depth {depth}, sublayer {sub:?}, group {grp:?}, layer {inner:?}");
                        assert_eq!(all, [(NodeId(20), kind.clone(), !hidden, locked)], "{case}: the guide, once, unchanged");
                        let last = art.children().and_then(|c| c.last()).unwrap();
                        assert_eq!(last.id, NodeId(20), "{case}: last in the layer");
                    }
                }
            }
        }
    }
}

/// A ruler guide directly in a group, in a layer or in a group with a Pathfinder effect or
/// Transform copies, survives that effect once, last in the container, hidden or locked as its
/// groups were. So does one among a group's art rather than after it.
#[test]
fn a_ruler_guide_in_a_group_survives_its_containers_effects() {
    use vectorcraft_doc::LayerColor;
    let kind = NodeKind::RulerGuide { vertical: true, pos: 4.0, angle: 0.0, artboard: None };
    let guide = || Arc::new(Node::new(NodeId(20), kind.clone()));
    for (effect, params) in [("pathfinder.add", serde_json::json!({})), ("distort.transform", serde_json::json!({"moveH": 30, "copies": 2}))] {
        for (hidden, locked) in [(false, false), (true, false), (false, true)] {
            let mut inner = Node::group(NodeId(12), vec![sq(2, 5.0, Color::BLACK), guide(), sq(3, 8.0, Color::BLACK)]);
            (inner.visible, inner.locked) = (!hidden, locked);
            let outer = Arc::new(Node::group(NodeId(11), vec![Arc::new(inner)]));
            let fx = Effect { id: effect.into(), params: params.clone(), visible: true };
            let mut l = Node::layer(NodeId(10), "Layer 1", LayerColor::Preset(0));
            if let Some(ch) = l.children_mut() {
                *ch = vec![sq(1, 0.0, Color::rgb(1.0, 0.0, 0.0)), outer.clone()];
            }
            l.appearance.effects.push(fx.clone());
            let mut g = Node::group(NodeId(13), vec![sq(1, 0.0, Color::rgb(1.0, 0.0, 0.0)), outer]);
            g.appearance.effects.push(fx.clone());
            for (what, n) in [("layer", l), ("group", g)] {
                let art = evaluate_container(None, &n).unwrap();
                let mut all = vec![];
                ruler_guides_in(&art, &mut all);
                let case = format!("{effect} on a {what}, hidden {hidden}, locked {locked}");
                assert_eq!(all, [(NodeId(20), kind.clone(), !hidden, locked)], "{case}: the guide, once, unchanged");
                assert_eq!(art.children().and_then(|c| c.last()).map(|c| c.id), Some(NodeId(20)), "{case}: last");
            }
        }
        // A group's guide placed before its art.
        let mut g = Node::group(NodeId(13), vec![guide(), sq(1, 0.0, Color::BLACK), sq(2, 5.0, Color::BLACK)]);
        g.appearance.effects.push(Effect { id: effect.into(), params: params.clone(), visible: true });
        let art = evaluate_container(None, &g).unwrap();
        let mut all = vec![];
        ruler_guides_in(&art, &mut all);
        assert_eq!(all, [(NodeId(20), kind.clone(), true, false)], "{effect}: a group's leading guide, once");
        assert_eq!(art.children().and_then(|c| c.last()).map(|c| c.id), Some(NodeId(20)), "{effect}: moved last");
    }
}

/// The ruler guides of a layer or group with a Pathfinder effect or Transform copies, one among
/// its art and one after it, go after the evaluated art in the order they were in.
#[test]
fn a_containers_ruler_guides_keep_their_order_through_its_effects() {
    use vectorcraft_doc::LayerColor;
    let guide = |id| Arc::new(Node::new(NodeId(id), NodeKind::RulerGuide { vertical: false, pos: 3.0, angle: 0.0, artboard: None }));
    for (effect, params) in [("pathfinder.add", serde_json::json!({})), ("distort.transform", serde_json::json!({"moveH": 30, "copies": 2}))] {
        let members = || vec![sq(1, 0.0, Color::BLACK), guide(20), sq(2, 5.0, Color::BLACK), guide(21)];
        let fx = Effect { id: effect.into(), params: params.clone(), visible: true };
        let mut l = Node::layer(NodeId(10), "Layer 1", LayerColor::Preset(0));
        if let Some(ch) = l.children_mut() {
            *ch = members();
        }
        l.appearance.effects.push(fx.clone());
        let mut g = Node::group(NodeId(11), members());
        g.appearance.effects.push(fx);
        for (what, n) in [("layer", l), ("group", g)] {
            let art = evaluate_container(None, &n).unwrap();
            let mut all = vec![];
            ruler_guides_in(&art, &mut all);
            let ids = all.iter().map(|(id, ..)| *id).collect::<Vec<_>>();
            assert_eq!(ids, [NodeId(20), NodeId(21)], "{effect} on a {what}: the guides, in order");
            let ch = art.children().unwrap();
            let tail = ch[ch.len() - 2..].iter().map(|c| c.id).collect::<Vec<_>>();
            assert_eq!(tail, [NodeId(20), NodeId(21)], "{effect} on a {what}: last, in order");
        }
    }
}

/// A group's own Fill + Offset Path below its contents follows the outline of a clip group among
/// its members, its clipping path, not the clipped art it hides outside that path (#7289).
#[test]
fn a_groups_own_fill_follows_a_clip_groups_clipping_path_not_its_hidden_art() {
    let mut clip = square_at_100();
    clip.id = NodeId(2);
    if let NodeKind::Path { clipping, .. } = &mut clip.kind {
        *clipping = true;
    }
    // The clipped art reaches 100 pt past the clipping path on either side.
    let hidden = Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 100.0, 300.0, 200.0)), black());
    let clipped = Node::new(NodeId(5), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(hidden)], clip: true });
    let mut g = Node::group(NodeId(10), vec![Arc::new(clipped.clone())]);
    let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
    fill.effects.push(offset_10());
    g.appearance.items = vec![AppearanceItem::Fill(fill)];
    g.appearance.set_contents_at(1);
    let near = |a: Rect, b: Rect| (a.x0 - b.x0).abs() < 0.5 && (a.y0 - b.y0).abs() < 0.5 && (a.x1 - b.x1).abs() < 0.5 && (a.y1 - b.y1).abs() < 0.5;
    let expected = Rect::new(90.0, 90.0, 210.0, 210.0);

    let art = evaluate_container(None, &g).unwrap();
    let ch = art.children().unwrap();
    assert_eq!(ch.len(), 2, "the fill's art below the clip group");
    assert_eq!(ch[0].id, NodeId(10));
    let b = drawn_bounds(&ch[0]).unwrap();
    assert!(near(b, expected), "the offset fill hugs the clipping path: {b:?}");

    // The clip group itself with that fill: the same outline.
    let mut own = clipped;
    own.appearance = g.appearance.clone();
    assert_eq!(member_shapes(None, &own).len(), 1);
    let b = member_shapes(None, &own)[0].0.bounds().unwrap();
    assert!(near(b, Rect::new(100.0, 100.0, 200.0, 200.0)), "the clipping path's region: {b:?}");
}

/// The shapes that a group's own fills paint are given once each, however many fills without effects
/// and strokes the group has, and not at all without a fill that paints. A fill with a geometry effect
/// gives its own shapes, moved by that effect.
#[test]
fn the_painted_shapes_of_a_group_come_once_for_all_of_its_fills() {
    let square = |id, x: f64| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default()));
    let mut g = Node::group(NodeId(10), vec![square(1, 0.0), square(2, 20.0)]);
    let stroke = AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 1.0));
    g.appearance.items = vec![stroke];
    assert!(crate::image_paint(None, &g).is_empty(), "only a stroke");
    let fill = |red: f32| AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(Paint::solid(Color::rgb(red, 0.0, 0.0))));
    g.appearance.items.extend([fill(0.2), fill(0.4)]);
    let mut hidden = fill(0.6);
    if let AppearanceItem::Fill(f) = &mut hidden {
        f.visible = false;
    }
    g.appearance.items.push(hidden);
    let painted = crate::image_paint(None, &g);
    let lefts = |painted: &[(craft_geom::BezPath, FillRule, AppearanceItem)]| -> Vec<f64> {
        painted.iter().map(|(bp, ..)| craft_geom::Shape::bounding_box(bp).x0).collect()
    };
    assert_eq!(lefts(&painted), [0.0, 20.0]);
    assert!(painted.iter().all(|(_, _, item)| *item == fill(0.4)), "the topmost fill that shows");

    let mut moved = fill(0.8);
    if let AppearanceItem::Fill(f) = &mut moved {
        f.opacity = 0.5;
    }
    g.appearance.items.push(moved);
    // The second effect makes a copy, an object of its own also where it lies over the original.
    for (params, expected) in [
        (serde_json::json!({"moveH": 5.0}), vec![5.0, 25.0]),
        (serde_json::json!({"moveH": 5.0, "copies": 1, "strokes": true}), vec![0.0, 5.0, 20.0, 25.0]),
    ] {
        let last = g.appearance.items.last_mut().unwrap();
        *last.effects_mut() = vec![Effect { id: "distort.transform".into(), params: params.clone(), visible: true }];
        let painted = crate::image_paint(None, &g);
        let (own, plain): (Vec<_>, Vec<_>) = painted.into_iter().partition(|(_, _, item)| !item.effects().is_empty());
        assert_eq!(lefts(&plain), [0.0, 20.0], "the fills without effects");
        let mut moved = lefts(&own);
        moved.sort_by(f64::total_cmp);
        assert_eq!(moved, expected, "{params}");
        assert!(own.iter().all(|(_, _, item)| item.opacity() == 0.5), "at the opacity of the fill, {params}");
    }
}

#[test]
fn type_path_review_frame_only_effect_preserves_baked_clip() {
    let mut t = TextObject::point(Point::ZERO, "H", CharStyle::default());
    t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 500.0, 500.0)) };
    let mut ap = Appearance::default_art();
    ap.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 30.0}), visible: true });
    t.type_path_paint = Some(Box::new(ap));
    let text = Node::new(NodeId(70), NodeKind::Text(Box::new(t)));
    let expected = crate::clip_outline(&text);
    let frame_bounds = text.type_path_shape().unwrap().geometric_bounds().unwrap();
    for layer in [false, true] {
        let children = vec![Arc::new(text.clone()), sq(71, 0.0, Color::BLACK)];
        let mut group = Node::group(NodeId(72), children);
        if layer {
            let mut doc = Document::new(600.0, 600.0);
            group = (*doc.layers.remove(0)).clone();
            *group.children_mut().unwrap() = vec![Arc::new(text.clone()), sq(71, 0.0, Color::BLACK)];
            group.id = NodeId(72);
        }
        match &mut group.kind {
            NodeKind::Group { clip, .. } | NodeKind::Layer { clip, .. } => *clip = true,
            _ => panic!("container fixture"),
        }
        let mut doc = Document::new(600.0, 600.0);
        doc.raise_next_id(10_000);
        doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
        let result = crate::bake_document(&doc).unwrap();
        let baked = result.node(NodeId(72)).unwrap();
        let children = baked.children().unwrap();
        let background = children.first().unwrap();
        assert!(background.visual_bounds().unwrap().x0 > frame_bounds.x0, "the frame moves independently");
        let inner = children.iter().find(|n| n.clips()).expect("glyph clipping group");
        let clip = inner.children().unwrap().first().unwrap();
        assert_eq!(crate::clip_outline(clip), expected, "frame effects must not enlarge the clip");
    }
}

#[test]
fn type_path_review_hidden_frame_is_not_a_solid_profile() {
    let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
    t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 500.0, 500.0)) };
    let mut ap = Appearance::default_art();
    for item in &mut ap.items {
        match item {
            AppearanceItem::Fill(f) => f.visible = false,
            AppearanceItem::Stroke(s) => s.visible = false,
        }
    }
    t.type_path_paint = Some(Box::new(ap));
    let mut text = Node::new(NodeId(70), NodeKind::Text(Box::new(t)));
    assert!(crate::solids::profile(&text).is_none(), "hidden frame cannot supply a solid profile");
    assert!(crate::solids::solid_paints(&text).is_empty(), "hidden frame cannot supply solid paint");
    let NodeKind::Text(t) = &mut text.kind else { panic!("text fixture") };
    for item in &mut t.type_path_paint.as_mut().unwrap().items {
        match item {
            AppearanceItem::Fill(f) => f.visible = true,
            AppearanceItem::Stroke(s) => s.visible = true,
        }
    }
    assert!(crate::solids::profile(&text).is_some(), "visible frame still contributes geometry");
}

#[test]
fn clipping_preview_retains_plain_frame_beside_effected_strokes() {
    check_clipping_preview_paint(false);
}

#[test]
fn clipping_preview_retains_plain_strokes_beside_effected_frame() {
    check_clipping_preview_paint(true);
}

fn check_clipping_preview_paint(frame_effect: bool) {
    let doc = Document::new(600.0, 600.0);
    let style = CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 2.0, ..Default::default() };
    let mut t = TextObject::point(Point::ZERO, "H", style);
    t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 500.0, 500.0)) };
    let mut frame = Appearance::default_art();
    if frame_effect {
        frame.effects.push(offset_10());
    }
    t.type_path_paint = Some(Box::new(frame));
    let mut text = Node::new(NodeId(70), NodeKind::Text(Box::new(t)));
    if !frame_effect {
        text.appearance.items = vec![AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 2.0))];
        text.appearance.items[0].effects_mut().push(offset_10());
    }
    let paint = text.clip_paint();
    let plain = if frame_effect { paint.stroke.unwrap() } else { paint.background.unwrap() };
    assert!(crate::preview::drawn_art(&doc.symbol_boxes(), &plain).is_none());
    let group = Node::new(NodeId(72), NodeKind::Group { children: vec![Arc::new(text)], clip: true });
    let art = crate::preview::drawn_art(&doc.symbol_boxes(), &group).unwrap();
    let children = art.children().unwrap();
    assert!(!children.is_empty());
    assert!(children.iter().any(|part| **part == plain), "unchanged paint must remain in replacement geometry");
    if !frame_effect {
        let bounds = crate::preview::visual_bounds(&doc.symbol_boxes(), &group).unwrap();
        assert!(bounds.x1 >= plain.visual_bounds().unwrap().x1, "frame must contribute to preview bounds");
    }
}

#[test]
fn separating_empty_type_clip_preserves_trailing_guides() {
    check_empty_type_clip_guides(false);
}

#[test]
fn outlining_empty_type_clip_preserves_trailing_guides() {
    check_empty_type_clip_guides(true);
}

fn check_empty_type_clip_guides(outline: bool) {
    for painted_frame in [false, true] {
        let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
        t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 500.0, 500.0)) };
        if painted_frame {
            let mut frame = Appearance::default_art();
            frame.effects.push(offset_10());
            t.type_path_paint = Some(Box::new(frame));
        }
        let mut text = Node::new(NodeId(70), NodeKind::Text(Box::new(t)));
        text.appearance.effects.push(offset_10());
        assert!(crate::reshape::clip_region_path(&text).is_none());
        let guides = vec![
            Arc::new(Node::new(NodeId(80), NodeKind::RulerGuide { vertical: true, pos: 17.0, angle: 0.0, artboard: None })),
            Arc::new(Node::new(NodeId(81), NodeKind::RulerGuide { vertical: false, pos: 29.0, angle: 0.0, artboard: None })),
        ];
        let mut layer = Node::layer(NodeId(72), "Test", vectorcraft_doc::LayerColor::Preset(0));
        *layer.children_mut().unwrap() = vec![Arc::new(text), sq(71, 0.0, Color::BLACK)].into_iter().chain(guides.iter().cloned()).collect();
        layer.set_clips(true);
        // The layer's own fill paints inside the clip, above the art.
        layer.appearance.items = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).items;
        layer.appearance.set_contents_at(1);
        layer.knockout = vectorcraft_doc::Knockout::On;
        let result = if outline {
            let mut result = layer.clone();
            crate::reshape::paint_type_clip(None, &mut result);
            result
        } else {
            crate::reshape::separate_type_clip(&layer).unwrap()
        };
        let children = result.children().unwrap();
        assert!(children.len() >= guides.len(), "guides survive an empty glyph region");
        assert_eq!(&children[children.len() - guides.len()..], guides.as_slice());
        assert!(!children.iter().any(|n| n.id == NodeId(71)), "hidden artwork is removed");
        assert_eq!(children.iter().any(|n| n.id == NodeId(70)), painted_frame, "frame paint survives independently");
        assert!(!result.clips());
        assert!(result.appearance.items.is_empty() && result.appearance.contents_index.is_none(), "the layer's fill does not paint the frame");
        assert_eq!(result.knockout, vectorcraft_doc::Knockout::Off, "the frame and the stroke do not knock each other out");

        // A clip group loses its own Pathfinder effect, which a clipping layer keeps.
        let group = Node::new(NodeId(73), NodeKind::Group { children: layer.children().unwrap().clone(), clip: true });
        for (mut n, pathfinder) in [(layer, true), (group, false)] {
            n.appearance.effects = vec![effect("pathfinder.subtract", serde_json::json!({})), offset_10()];
            let parted = if outline {
                crate::reshape::paint_type_clip(None, &mut n);
                n
            } else {
                crate::reshape::separate_type_clip(&n).unwrap()
            };
            assert!(!parted.clips());
            let ids: Vec<&str> = parted.appearance.effects.iter().map(|e| e.id.as_str()).collect();
            assert_eq!(ids.contains(&"pathfinder.subtract"), pathfinder);
            assert!(ids.contains(&"path.offsetPath"), "the other effect stays");
        }
    }
}

#[test]
fn outlining_nonempty_type_clip_preserves_plain_and_effected_frames() {
    for effected in [false, true] {
        let mut t = TextObject::point(Point::ZERO, "H", CharStyle::default());
        t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 500.0, 500.0)) };
        let mut frame = Appearance::default_art();
        if effected {
            frame.effects.push(offset_10());
        }
        t.type_path_paint = Some(Box::new(frame));
        let text = Node::new(NodeId(70), NodeKind::Text(Box::new(t)));
        let original = text.clip_paint().background.unwrap();
        let mut group = Node::new(NodeId(72), NodeKind::Group { children: vec![Arc::new(text)], clip: true });
        crate::reshape::paint_type_clip(None, &mut group);
        let children = group.children().unwrap();
        assert!(!children.is_empty());
        let background = &children[0];
        assert_eq!(background.id, original.id, "frame stays behind the glyph clip");
        assert!(!group.clips(), "frame is outside the glyph clip");
        assert!(children.iter().any(|n| n.clips()), "glyph clipping survives");
        if effected {
            assert!(background.visual_bounds().unwrap().width() > original.visual_bounds().unwrap().width(), "frame effect is evaluated");
        } else {
            assert_eq!(**background, original, "plain frame is retained unchanged");
        }
    }
}

/// Baking keeps a clipping layer's guides outside wrappers for frame and character paint.
#[test]
fn baking_nonempty_type_clip_keeps_guides_at_the_outer_level() {
    for frame in [false, true] {
        for stroke in [false, true] {
            let mut doc = Document::new(500.0, 500.0);
            let paint = if stroke { Paint::solid(Color::BLACK) } else { Paint::None };
            let style = CharStyle { stroke: paint, stroke_width: 2.0, ..Default::default() };
            let mut t = TextObject::point(Point::ZERO, "H", style);
            t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 500.0, 500.0)) };
            if frame {
                t.type_path_paint = Some(Box::new(Appearance::default_art()));
            }
            let mut text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
            text.appearance.effects.push(offset_10());
            assert!(crate::reshape::clip_region_path(&text).is_some(), "fixture has a nonempty glyph clip");
            let guides = vec![
                Arc::new(Node::new(doc.alloc_id(), NodeKind::RulerGuide { vertical: true, pos: 17.0, angle: 0.0, artboard: None })),
                Arc::new(Node::new(doc.alloc_id(), NodeKind::RulerGuide { vertical: false, pos: 29.0, angle: 0.0, artboard: None })),
            ];
            let mut layer = Node::layer(doc.alloc_id(), "Test", vectorcraft_doc::LayerColor::Preset(0));
            *layer.children_mut().unwrap() = std::iter::once(Arc::new(text)).chain(guides.iter().cloned()).collect();
            layer.set_clips(true);
            let baked = crate::bake_art(&mut doc, &layer).unwrap();
            let children = baked.children().unwrap();
            assert!(children.len() >= guides.len(), "guides survive baking");
            assert_eq!(&children[children.len() - guides.len()..], guides.as_slice(), "guides stay last, outside the glyph clip");
            assert_eq!(baked.clips(), !frame && !stroke, "only painted wrappers remove outer clipping");
            let mut all = vec![];
            ruler_guides_in(&baked, &mut all);
            assert_eq!(all.len(), guides.len(), "guides occur once");
        }
    }
}

/// Clipping backgrounds keep frame row effects inside the enclosing text effects in both bake routes.
#[test]
fn review11_clipping_frame_effect_order() {
    for row in [false, true] {
        let mut text = effect_order_type(false);
        let turn = Effect { id: "distort.transform".into(), params: serde_json::json!({"rotate": 90}), visible: true };
        let NodeKind::Text(t) = &mut text.kind else { panic!("text") };
        let ap = t.type_path_paint.as_deref_mut().unwrap();
        ap.items.retain(|i| i.is_fill());
        if row {
            ap.items[0].effects_mut().push(turn);
        } else {
            ap.effects.push(turn);
        }
        text.appearance.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"scaleH": 200}), visible: true });
        let background = text.clip_paint().background.unwrap();
        let expected = Rect::new(0.0, 0.0, 80.0, 100.0).size();
        for bake in [false, true] {
            let art = if bake {
                crate::bake_art(&mut Document::new(400.0, 400.0), &background).unwrap()
            } else {
                evaluate_container(None, &background).or_else(|| crate::reshape::own_effects_art(None, &background)).unwrap()
            };
            let b = art.geometric_bounds().unwrap();
            assert!((b.width() - expected.width).abs() < 1e-6 && (b.height() - expected.height).abs() < 1e-6, "row={row}, bake={bake}: {b:?}");
        }
    }
}

/// A transformed clipping group's own paint goes inside the glyph clip, above its frame background.
#[test]
fn review11_clipping_container_keeps_own_paint() {
    if skip_without_craft_fonts() {
        return;
    }
    let mut text = type_h();
    let NodeKind::Text(t) = &mut text.kind else { panic!("text") };
    t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)) };
    t.type_path_paint = Some(Box::new(Appearance::default_art()));
    let mut group = Node::group(NodeId(81), vec![Arc::new(text)]);
    group.set_clips(true);
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    group.appearance.set_fill(red.clone());
    group.appearance.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 10}), visible: true });
    let art = evaluate_container(None, &group).unwrap();
    let mut found = false;
    art.walk(&mut |n| found |= n.appearance.fill_paint() == red);
    assert!(found, "container fill survives the frame-first wrapper");
}

/// A symbol instance in a clipping path takes no part in a compound shape or a Pathfinder
/// operation, in a plain clip group, one with a geometry effect, one in an envelope and one in a
/// symbol's art, while one among the clipped art does.
#[test]
fn an_instance_in_a_clipping_path_is_no_leaf() {
    let instance = |id: u64, symbol: &str| {
        let xf = craft_geom::Affine::IDENTITY;
        Arc::new(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf }))
    };
    let red = Color::rgb(1.0, 0.0, 0.0);
    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let wide = Node::path(NodeId(20), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 10.0)), look);
    let clip = Arc::new(Node::group(NodeId(1), vec![sq(2, 0.0, red), instance(3, "Wide")]));
    let mut plain = Node::group(NodeId(4), vec![clip, sq(5, 5.0, red), instance(6, "Wide")]);
    plain.set_clips(true);
    let mut moved = plain.clone();
    moved.appearance.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 10}), visible: true });
    let envelope = NodeKind::Envelope {
        content: vec![Arc::new(plain.clone())],
        kind: Box::new(vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 5.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
        fidelity: 50.0,
        editing: false,
        options: Default::default(),
        frame: Box::new(craft_geom::Affine::IDENTITY),
    };
    let envelope = Node::new(NodeId(7), envelope);
    let mut doc = Document::new(100.0, 100.0);
    for (name, art) in [("Wide", wide), ("Clipped", plain.clone())] {
        doc.symbols.push(vectorcraft_doc::Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
    }
    let hook = |n: &Node| crate::outline_object(Some(&doc), n);
    for (what, n) in [("plain", plain), ("moved", moved), ("envelope", envelope), ("symbol", (*instance(8, "Clipped")).clone())] {
        let leaves = member_leaves(Some(&doc), &n, Some(&hook));
        let wide = leaves.iter().filter(|l| l.geometric_bounds().is_some_and(|b| b.width() > 25.0)).count();
        assert_eq!((leaves.len(), wide), (3, 1), "{what}: the two squares and the clipped instance");
    }
}

/// A symbol instance with an effect of its own takes no part in a Pathfinder operation either when it
/// is in a clipping path, in a group whose effect runs after the instance's.
#[test]
fn an_instance_with_its_own_effect_in_a_clipping_path_is_no_leaf() {
    let red = Color::rgb(1.0, 0.0, 0.0);
    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let wide = Node::path(NodeId(20), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 10.0)), look);
    let mut doc = Document::new(100.0, 100.0);
    doc.symbols.push(vectorcraft_doc::Symbol { name: "Wide".into(), art: Arc::new(wide), dynamic: false });
    let mut instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Wide".into(), xf: craft_geom::Affine::IDENTITY });
    instance.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 2}), visible: true });
    let mut region = Node::group(NodeId(1), vec![sq(2, 0.0, red), Arc::new(instance)]);
    region.appearance.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 10}), visible: true });
    let mut clipped = Node::group(NodeId(4), vec![Arc::new(region), sq(5, 5.0, red)]);
    clipped.set_clips(true);
    let hook = |n: &Node| crate::outline_object(Some(&doc), n);
    let leaves = member_leaves(Some(&doc), &clipped, Some(&hook));
    let widths: Vec<_> = leaves.iter().filter_map(|l| l.geometric_bounds()).map(|b| b.width()).collect();
    assert_eq!(widths.len(), 2, "the square that clips and the one it clips: {widths:?}");
    assert!(widths.iter().all(|w| *w < 25.0), "{widths:?}");
}

/// The same instance as a member of an Intertwine in that group takes no part either, while the other
/// member does.
#[test]
fn an_instance_with_its_own_effect_in_an_intertwine_in_a_clipping_path_is_no_leaf() {
    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let wide = Node::path(NodeId(20), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 10.0)), look);
    let mut doc = Document::new(100.0, 100.0);
    doc.symbols.push(vectorcraft_doc::Symbol { name: "Wide".into(), art: Arc::new(wide), dynamic: false });
    let mut instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Wide".into(), xf: craft_geom::Affine::IDENTITY });
    instance.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 2}), visible: true });
    let intertwine = Node::new(NodeId(6), NodeKind::Intertwine { children: vec![sq(2, 0.0, Color::BLACK), Arc::new(instance)] });
    let mut region = Node::group(NodeId(1), vec![Arc::new(intertwine)]);
    region.appearance.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 10}), visible: true });
    let mut clipped = Node::group(NodeId(4), vec![Arc::new(region), sq(5, 5.0, Color::BLACK)]);
    clipped.set_clips(true);
    let hook = |n: &Node| crate::outline_object(Some(&doc), n);
    let leaves = member_leaves(Some(&doc), &clipped, Some(&hook));
    let widths: Vec<_> = leaves.iter().filter_map(|l| l.geometric_bounds()).map(|b| b.width()).collect();
    assert_eq!(widths.len(), 2, "the square that clips and the one it clips: {widths:?}");
    assert!(widths.iter().all(|w| *w < 25.0), "{widths:?}");
}

/// The opacity mask of an object in a clipping path draws its symbol instances with their own effects,
/// as any other mask does: here in a repeat with an effect of its own.
#[test]
fn a_mask_in_a_clipping_path_draws_the_instances_in_its_live_objects() {
    let mut doc = Document::new(100.0, 100.0);
    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let art = Node::path(NodeId(20), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
    doc.symbols.push(vectorcraft_doc::Symbol { name: "Square".into(), art: Arc::new(art), dynamic: false });
    let mut instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Square".into(), xf: craft_geom::Affine::IDENTITY });
    instance.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 2}), visible: true });
    let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(instance)], 0.0, 0.0);
    if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
        (*rows, *cols) = (1, 1);
    }
    let mut mask = Node::new(NodeId(4), NodeKind::Repeat(grid));
    mask.appearance.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 10}), visible: true });
    let left = |region: bool| {
        let art = in_region(region, || crate::reshape::outlined_mask_art(Some(&doc), &mask, None));
        let mut instances = 0;
        art.walk(&mut |n| instances += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. })));
        instances
    };
    assert_eq!(left(false), 0, "the instance is drawn");
    assert_eq!(left(true), 0, "in a clipping path too");
}

/// A placed document in the clipping path of a clip group takes part in a compound shape or a
/// Pathfinder operation as its frame, alone and in a blend, while one among the clipped art takes
/// part as its art, which is smaller here.
#[test]
fn a_placed_document_in_a_clipping_path_is_a_leaf_of_its_frame() {
    let placed = |id: u64, y: f64| {
        let p = vectorcraft_doc::PlacedDocument {
            link: vectorcraft_doc::LinkInfo::new("/art/small.vectorcraft"),
            key: "leaf-frame-small-art".into(),
            bounding: false,
            page_box: Default::default(),
            width: 40.0,
            height: 20.0,
            xf: craft_geom::Affine::translate((0.0, y)),
            placement: Default::default(),
        };
        let art = Node::group(NodeId(0), vec![sq(1, 5.0, Color::BLACK)]);
        vectorcraft_doc::placed_document::prime(&p, Default::default(), (Document::new(40.0, 20.0), art, Rect::new(0.0, 0.0, 40.0, 20.0)));
        Arc::new(Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(p))))
    };
    let blend = Node::new(NodeId(5), NodeKind::Blend { children: vec![placed(2, 0.0), placed(3, 100.0)], spec: Default::default() });
    let mut doc = Document::new(100.0, 100.0);
    doc.images.insert("leaf-frame-small-art".into(), vectorcraft_doc::ImageBlob::new("application/json", vec![]));
    let hook = |n: &Node| crate::outline_object(Some(&doc), n);
    for (what, clip) in
        [("alone", placed(2, 0.0)), ("in a group", Arc::new(Node::group(NodeId(4), vec![placed(2, 0.0)]))), ("in a blend", Arc::new(blend))]
    {
        let mut group = Node::group(NodeId(6), vec![clip, placed(7, 0.0)]);
        group.set_clips(true);
        let widths: Vec<f64> = member_leaves(Some(&doc), &group, Some(&hook)).iter().filter_map(|l| Some(l.geometric_bounds()?.width())).collect();
        let (clipped, region) = widths.split_last().unwrap();
        assert!((clipped - 10.0).abs() < 1e-6, "{what}: the clipped art {widths:?}");
        assert!(!region.is_empty() && region.iter().all(|w| (w - 40.0).abs() < 1e-6), "{what}: the frames {widths:?}");
    }
}

/// Art of a symbol in perspective that holds a graph takes the unlinked masks of the graph's copies
/// of its designs through the projection.
#[test]
fn unlinked_masks_of_graph_designs_follow_the_projection() {
    let projection = [1.0, 0.2, 3.0, 0.1, 1.0, 2.0, 0.01, 0.02, 1.0];
    let attachment = vectorcraft_doc::PerspectiveAttachment { projection: Some(projection), ..Default::default() };
    let h = attachment.homography().unwrap();
    for in_graph in [true, false] {
        let mut copy = masked_by(white_square(1), white_square(4), false);
        copy.extras_mut().graph_design_art = true;
        let mut graph = Node::group(NodeId(3), vec![Arc::new(copy)]);
        graph.extras_mut().graph = in_graph.then(Default::default);
        crate::reshape::project_leaves(&mut graph, &h, None);
        let copy = &graph.children().unwrap()[0];
        let mask = copy.extras().mask.as_deref().unwrap();
        assert!(!mask.linked);
        let square = white_square(4);
        assert_ne!(copy.path_data(), square.path_data(), "the copy is projected");
        let expected = if in_graph { copy.path_data() } else { square.path_data() };
        assert_eq!(mask.art.path_data(), expected, "in a graph: {in_graph}");
    }
}

/// The masks that an envelope around an image gives the image's pieces stay linked when it is
/// evaluated in the art of a design's mask, also when the image shares the id of the design's object
/// or is masked itself. The masks of the design are unlinked again.
#[test]
fn masks_of_image_pieces_in_the_masks_of_graph_designs_stay_linked() {
    use vectorcraft_doc::{EnvelopeKind, live};
    let projection = [1.0, 0.2, 3.0, 0.1, 1.0, 2.0, 0.01, 0.02, 1.0];
    let attachment = vectorcraft_doc::PerspectiveAttachment { projection: Some(projection), ..Default::default() };
    let h = attachment.homography().unwrap();
    for [copy, art, envelope, own] in [[5, 6, 7, 8], [0; 4]] {
        for masked in [false, true] {
            let design = |n: Node, art: Node| {
                let mut n = masked_by(n, art, false);
                n.name = Some("design".into());
                n
            };
            let image = if masked { design(image_node(copy), white_square(own)) } else { image_node(copy) };
            let warp = EnvelopeKind::Warp { style: "arc".into(), bend: 35.0, h: 0.0, v: 0.0, horizontal: true, version: live::WARP_NET };
            let options = live::EnvelopeOptions { preserve_shape: live::PreserveShape::Transparency, ..Default::default() };
            let kind = NodeKind::Envelope {
                content: vec![Arc::new(image)],
                kind: Box::new(warp),
                fidelity: 100.0,
                editing: false,
                options,
                frame: Box::new(craft_geom::Affine::IDENTITY),
            };
            let art = Node::group(NodeId(art), vec![Arc::new(Node::new(NodeId(envelope), kind))]);
            let mut member = design(white_square(copy), art);
            member.extras_mut().graph_design_art = true;
            let mut graph = Node::group(NodeId(3), vec![Arc::new(member)]);
            graph.extras_mut().graph = Some(Default::default());
            crate::reshape::project_leaves(&mut graph, &h, None);
            let (mut designs, mut pieces) = (0, 0);
            vectorcraft_doc::swatches::walk_with_masks(&graph, &mut |n| {
                let Some(mask) = n.extras().mask.as_deref() else { return };
                let design = n.name.as_deref() == Some("design");
                *(if design { &mut designs } else { &mut pieces }) += 1;
                assert_eq!(mask.linked, !design, "one id {}, masked image {masked}", copy == 0);
            });
            assert_eq!(designs, 1 + usize::from(masked), "the masks of the design are kept");
            assert!(pieces > 0, "the image is cut into masked pieces");
        }
    }
}

/// With Don't Fill Open Paths on, a group's own fill leaves out its open subpaths whatever the
/// group's effects make of them: Offset Path and Outline Stroke close them.
#[test]
fn a_groups_fill_leaves_out_the_open_paths_its_own_effects_close() {
    use craft_geom::SubPath;
    let triangle = || SubPath::polyline(&[Point::new(60.0, 0.0), Point::new(80.0, 0.0), Point::new(60.0, 20.0)], false);
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
    let bare = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
    let node = |id: u64, path: PathData| Arc::new(Node::path(NodeId(id), path, bare.clone()));
    let mixed = PathData::new(square.subpaths.iter().cloned().chain([triangle()]).collect());
    let mask = |path: PathData| {
        let mut clip = Node::path(NodeId(5), path, Appearance::default());
        if let NodeKind::Path { clipping, .. } = &mut clip.kind {
            *clipping = true;
        }
        let mut g = Node::group(NodeId(6), vec![Arc::new(clip), node(7, shapes::rectangle(Rect::new(60.0, 0.0, 90.0, 30.0)))]);
        if let NodeKind::Group { clip, .. } = &mut g.kind {
            *clip = true;
        }
        Arc::new(g)
    };
    let members = [
        ("two paths", vec![node(1, square.clone()), node(2, PathData::single(triangle()))]),
        ("one path of both", vec![node(1, mixed.clone())]),
        ("a clipping path of both", vec![mask(mixed)]),
        ("a sublayer's group", vec![node(1, square.clone()), Arc::new(Node::group(NodeId(3), vec![node(2, PathData::single(triangle()))]))]),
        ("an open clipping path", vec![node(1, square), mask(PathData::single(triangle()))]),
    ];
    let effects = [offset_10(), effect("path.outlineStroke", serde_json::json!({}))];
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    for (what, children) in members {
        for e in &effects {
            for on in [false, true] {
                let mut d = Document::new(100.0, 100.0);
                d.setup.dont_fill_open_paths = on;
                let mut g = Node::group(NodeId(10), children.clone());
                g.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(red.clone()))];
                g.appearance.effects.push(e.clone());
                let drawn = evaluate_container(Some(&d), &d.with_open_fills_hidden_in(&g)).unwrap();
                let mut filled: Option<Rect> = None;
                drawn.walk(&mut |n| {
                    if n.appearance.items.iter().any(|i| i.is_fill() && *i.paint() == red)
                        && let Some(b) = n.geometric_bounds()
                    {
                        filled = Some(filled.map_or(b, |f| f.union(b)));
                    }
                });
                let right = filled.unwrap_or_else(|| panic!("{what}, {}: the square is filled", e.id)).x1;
                assert_eq!(right > 50.0, !on, "{what}, {}, setting {on}: the fill ends at {right}", e.id);
            }
        }
    }
}

/// The region of an open clipping path stays out of the fill around it beside a member that its own
/// effect reshapes, as it does without one: also when the clipping path has an effect that leaves it
/// open.
#[test]
fn a_groups_fill_leaves_out_an_open_clipping_path_beside_a_member_with_an_effect() {
    for own in [None, Some("addon.path.split"), Some("addon.path.dashes")] {
        fill_leaves_out_an_open_clipping_path(own);
    }
}

fn fill_leaves_out_an_open_clipping_path(own: Option<&str>) {
    let square = |x: f64| shapes::rectangle(Rect::new(x, 0.0, x + 20.0, 20.0));
    let line = craft_geom::SubPath::polyline(&[Point::new(60.0, 0.0), Point::new(80.0, 0.0), Point::new(60.0, 20.0)], false);
    let mut clip = Node::path(NodeId(2), PathData::single(line), Appearance::default());
    if let NodeKind::Path { clipping, .. } = &mut clip.kind {
        *clipping = true;
    }
    // One long dash: the first anchors, which enclose an area.
    clip.appearance.effects.extend(own.map(|id| effect(id, serde_json::json!({"dash1": 35.0, "gap1": 100.0}))));
    let mut mask = Node::group(NodeId(3), vec![Arc::new(clip), Arc::new(Node::path(NodeId(4), square(60.0), Appearance::default()))]);
    if let NodeKind::Group { clip, .. } = &mut mask.kind {
        *clip = true;
    }
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let first = with_effect(Node::path(NodeId(1), square(0.0), Appearance::default()), offset_10());
    let mut g = Node::group(NodeId(10), vec![Arc::new(first), Arc::new(mask)]);
    g.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(red.clone()))];
    g.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 1.0})));
    let mut d = Document::new(100.0, 100.0);
    d.setup.dont_fill_open_paths = true;
    let drawn = evaluate_container(Some(&d), &d.with_open_fills_hidden_in(&g)).unwrap();
    let mut rights = vec![];
    drawn.walk(&mut |n| {
        if n.appearance.items.iter().any(|i| i.is_fill() && *i.paint() == red)
            && let Some(b) = n.geometric_bounds()
        {
            rights.push(b.x1);
        }
    });
    assert!(!rights.is_empty(), "{own:?}: the square is filled");
    assert!(rights.iter().all(|x| *x < 50.0), "{own:?}: the fill reaches {rights:?}");
}

/// The fill of a group leaves out the open steps of a blend in it whose own effect closes them, in
/// a repeat too, and paints them with the setting off.
#[test]
fn a_groups_fill_leaves_out_the_open_steps_a_live_members_own_effect_closes() {
    let bare = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
    let key = |id, x: f64| {
        let line = craft_geom::SubPath::polyline(&[Point::new(x, 0.0), Point::new(x + 20.0, 0.0), Point::new(x, 20.0)], false);
        Arc::new(Node::path(NodeId(id), PathData::single(line), bare.clone()))
    };
    let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(1), ..Default::default() };
    let blend = Node::new(NodeId(20), NodeKind::Blend { children: vec![key(21, 60.0), key(22, 120.0)], spec: Box::new(spec) });
    let blend = with_effect(blend, offset_10());
    let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(blend.clone())], 0.0, 0.0);
    if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
        (*rows, *cols) = (1, 1);
    }
    let repeat = Node::new(NodeId(30), NodeKind::Repeat(grid));
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let square = Arc::new(Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), bare.clone()));
    for (what, live) in [("a blend", blend), ("a blend in a repeat", repeat)] {
        for on in [false, true] {
            let mut g = Node::group(NodeId(10), vec![square.clone(), Arc::new(live.clone())]);
            g.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(red.clone()))];
            g.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 1.0})));
            let mut d = Document::new(200.0, 100.0);
            d.setup.dont_fill_open_paths = on;
            let drawn = evaluate_container(Some(&d), &d.with_open_fills_hidden_in(&g)).unwrap();
            let mut rights = vec![];
            drawn.walk(&mut |n| {
                if n.appearance.items.iter().any(|i| i.is_fill() && *i.paint() == red)
                    && let Some(b) = n.geometric_bounds()
                {
                    rights.push(b.x1);
                }
            });
            assert!(!rights.is_empty(), "{what}, setting {on}: the square is filled");
            assert_eq!(rights.iter().all(|x| *x < 50.0), on, "{what}, setting {on}: the fill reaches {rights:?}");
        }
    }
}

/// The fill of a group paints the closed steps of a blend at the size its own effect gives them, also
/// when the blend is in a group with a 3D effect.
#[test]
fn a_groups_fill_paints_the_closed_steps_of_a_blend_with_its_own_effect() {
    let blend = with_effect(blend_of_squares(), offset_10());
    let solid = with_effect(Node::group(NodeId(5), vec![Arc::new(blend.clone())]), effect(crate::solids::EXTRUDE, serde_json::json!({})));
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    for (what, member) in [("a blend", blend), ("a blend in a solid", solid)] {
        for on in [false, true] {
            let mut g =
                with_effect(Node::group(NodeId(10), vec![Arc::new(member.clone())]), effect("distort.transform", serde_json::json!({"moveH": 1.0})));
            g.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(red.clone()))];
            let mut d = Document::new(800.0, 800.0);
            d.setup.dont_fill_open_paths = on;
            let drawn = evaluate_container(Some(&d), &d.with_open_fills_hidden_in(&g)).unwrap();
            let mut right = f64::MIN;
            drawn.walk(&mut |n| {
                if n.appearance.items.iter().any(|i| i.is_fill() && *i.paint() == red)
                    && let Some(b) = n.geometric_bounds()
                {
                    right = right.max(b.x1);
                }
            });
            // The last square ends at 400 pt, 410 pt with the offset, and moves by 1 pt.
            assert!((right - 411.0).abs() < 1e-6, "{what}, setting {on}: the fill ends at {right}");
        }
    }
}

/// A path that was closed keeps the fill of its group when the group's own effect opens it.
#[test]
fn a_groups_fill_paints_the_closed_paths_its_own_effects_open() {
    let square = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default());
    let line = craft_geom::SubPath::polyline(&[Point::new(60.0, 0.0), Point::new(80.0, 0.0), Point::new(60.0, 20.0)], false);
    let line = Node::path(NodeId(2), PathData::single(line), Appearance::default());
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let mut g = with_effect(Node::group(NodeId(10), vec![Arc::new(square), Arc::new(line)]), effect("addon.path.dashes", serde_json::json!({})));
    g.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(red.clone()))];
    let mut d = Document::new(100.0, 100.0);
    d.setup.dont_fill_open_paths = true;
    let drawn = evaluate_container(Some(&d), &d.with_open_fills_hidden_in(&g)).unwrap();
    let mut fills = vec![];
    drawn.walk(&mut |n| {
        if let Some(AppearanceItem::Fill(f)) = n.appearance.items.first()
            && f.paint == red
        {
            fills.push((f.effects.is_empty(), n.geometric_bounds().map(|b| b.x1 < 50.0)));
        }
    });
    assert_eq!(fills, [(true, Some(true))], "the square's dashes, with no effect left to drop them");
}

/// The copies of a group that each carry its shadow leave out the open paths too, when an effect
/// listed after the copies closes them, also when a Transform effect between two that make copies has
/// moved the art, which makes a compound path of a path with an open and a closed part.
#[test]
fn a_groups_fill_leaves_out_the_open_paths_closed_after_copies_that_carry_a_shadow() {
    let line = || craft_geom::SubPath::polyline(&[Point::new(60.0, 0.0), Point::new(80.0, 0.0), Point::new(60.0, 20.0)], false);
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
    let node = |id: u64, path: PathData| Arc::new(Node::path(NodeId(id), path, Appearance::default()));
    let mixed = PathData::new(square.subpaths.iter().cloned().chain([line()]).collect());
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let copies = |v: f64| effect("distort.transform", serde_json::json!({"moveV": v, "copies": 1}));
    let shadow = || effect("stylize.dropShadow", serde_json::json!({}));
    let moved = || effect("distort.transform", serde_json::json!({"moveV": 5.0}));
    let mut d = Document::new(100.0, 100.0);
    d.setup.dont_fill_open_paths = true;
    for (what, members) in [("two paths", vec![node(1, square), node(2, PathData::single(line()))]), ("one path of both", vec![node(1, mixed)])] {
        for (before, squares) in [
            (vec![shadow(), copies(100.0)], 2),
            (vec![shadow(), copies(100.0), copies(400.0)], 4),
            (vec![shadow(), copies(100.0), moved(), copies(400.0)], 4),
        ] {
            let mut g = Node::group(NodeId(10), members.clone());
            g.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(red.clone()))];
            g.appearance.effects = before.iter().cloned().chain([offset_10()]).collect();
            let shown = d.with_open_fills_hidden_in(&g);
            assert_eq!(crate::reshape::copied_container_raster_at(&shown), Some(before.len() - 1), "each copy carries the shadow");
            let drawn = evaluate_container(Some(&d), &shown).unwrap();
            let mut fills = vec![];
            drawn.walk(&mut |n| {
                if n.appearance.items.iter().any(|i| i.is_fill() && *i.paint() == red) {
                    fills.extend(n.geometric_bounds().map(|b| b.x1 < 50.0));
                }
            });
            assert_eq!(fills, vec![true; squares], "{what}: the squares and not the lines");
        }
    }
}

/// `n` with the id 0 on every object, as in a step of a blend.
fn as_step(mut n: Node) -> Node {
    n.id = NodeId(0);
    for c in n.children_mut().into_iter().flatten() {
        *c = Arc::new(as_step(Node::clone(c)));
    }
    n
}

/// A Transform effect that scales by 200% and makes one copy.
fn doubled_copy() -> Effect {
    effect("distort.transform", serde_json::json!({"scaleH": 200, "scaleV": 200, "copies": 1}))
}

fn feathered() -> Effect {
    effect("stylize.feather", serde_json::json!({"radius": 5}))
}

/// Effects that combine the members, then copy them twice with an Offset Path effect between. That effect
/// does not keep the first copies of a Shaper group with a fill of its own from carrying the feather: once
/// its members are combined it is no Shaper group.
fn combined_copies_of_copies() -> Vec<Effect> {
    vec![effect("pathfinder.add", serde_json::json!({})), feathered(), doubled_copy(), offset_10(), doubled_copy()]
}

/// The copies of a Shaper group are made about the shapes it draws, without its own fill, also with the id 0
/// on every object, and when an earlier Transform effect has made copies.
#[test]
fn a_shaper_group_is_copied_about_its_shapes_with_the_id_zero_and_after_other_copies() {
    for (what, effects) in [("one", vec![feathered(), doubled_copy()]), ("two", vec![doubled_copy(), feathered(), doubled_copy()])] {
        let mut group = shaper_group(effects);
        group.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)))];
        let t = group.appearance.effects.len() - 1;
        assert_eq!(crate::reshape::copied_container_raster_at(&group), Some(t), "{what}: each copy carries the feather");
        let [named, step] = [group.clone(), as_step(group)].map(|g| evaluate_container(None, &g).unwrap());
        for (ids, art) in [("ids of their own", &named), ("the id 0", &step)] {
            assert_eq!(art.children().unwrap().len(), 2, "{what}, {ids}: the group and its copy");
        }
        assert_eq!(step.geometric_bounds(), named.geometric_bounds(), "{what}");
    }
}

/// Only the art of a group's own fills and strokes is given as theirs: not the members of a group with the
/// id 0 on every object, not the copies that a Transform effect made, and not the crop marks of a copy.
#[test]
fn the_own_paint_of_a_group_is_told_from_its_members_copies_and_marks() {
    let marks = || effect(crate::CROP_MARKS, serde_json::json!({}));
    let plain = || Node::group(NodeId(10), vec![sq(1, 0.0, Color::BLACK), sq(2, 20.0, Color::BLACK)]);
    for (what, mut group, effects, copies) in [
        ("no effect", plain(), vec![], 1),
        ("copies without a raster effect", plain(), vec![doubled_copy()], 1),
        ("copies with a feather", plain(), vec![feathered(), doubled_copy()], 2),
        ("copies with crop marks", plain(), vec![marks(), doubled_copy()], 2),
        ("copies of copies", plain(), vec![feathered(), doubled_copy(), marks(), doubled_copy()], 4),
        ("a combined Shaper group", shaper_group(vec![]), combined_copies_of_copies(), 4),
    ] {
        group.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0))))];
        group.appearance.effects = effects;
        for (ids, g) in [("ids of their own", group.clone()), ("the id 0", as_step(group.clone()))] {
            let art = evaluate_container(None, &g).unwrap();
            let red = |paint: &Node| {
                let mut red = true;
                paint.walk(&mut |n| red &= n.appearance.items.iter().all(|i| *i.paint() == Paint::solid(Color::rgb(1.0, 0.0, 0.0))));
                red
            };
            let (mut found, mut found_in) = (vec![], vec![]);
            each_own_paint_art(&g, &art, &mut |row, paint| found.push((row, red(paint))));
            each_own_paint_art_in(None, &g, &art, &mut |row, paint| found_in.push((row, red(paint))));
            assert_eq!(found, vec![(0, true); copies], "{what}, {ids}");
            assert_eq!(found_in, found, "{what}, {ids}: evaluated once more");
        }
    }
}

/// The copies of a group, and the copies of those, carry the raster effects and the SVG filter of the group and
/// the shadow of its own fill scaled with them, and the shadow and the SVG filter of a member as a Transform
/// effect that copies a group leaves them, also with the id 0 on every object.
#[test]
fn the_shadows_and_filters_of_members_in_copies_do_not_follow_the_group_with_the_id_zero() {
    let shadow = || effect("stylize.dropShadow", serde_json::json!({}));
    let filter = |origin: f64| {
        let xml = r#"<filter id="Shift"><feOffset dx="3"/></filter>"#;
        effect(crate::SVG_FILTER, serde_json::json!({"name": "Shift", "xml": xml, "scale": 2.0, "origin": [origin, origin]}))
    };
    let marks = || effect(crate::CROP_MARKS, serde_json::json!({}));
    let member = || with_effect(with_effect(Node::clone(&sq(1, 0.0, Color::BLACK)), shadow()), filter(5.0));
    let plain = || Node::group(NodeId(10), vec![Arc::new(member())]);
    for (what, mut group, effects, copies) in [
        ("copies", plain(), vec![filter(10.0), feathered(), doubled_copy()], 2),
        ("copies of copies", plain(), vec![filter(10.0), feathered(), doubled_copy(), marks(), doubled_copy()], 4),
        ("a combined Shaper group", shaper_group(vec![]), combined_copies_of_copies(), 4),
    ] {
        let mut fill = FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
        fill.effects = vec![shadow()];
        group.appearance.items = vec![AppearanceItem::Fill(fill)];
        group.appearance.effects = effects;
        let [named, step] = [group.clone(), as_step(group)].map(|g| {
            let (mut of_objects, mut of_fills) = (vec![], vec![]);
            evaluate_container(None, &g).unwrap().walk(&mut |n| {
                let raster = |e: &&Effect| ["stylize.dropShadow", "stylize.feather", crate::SVG_FILTER].contains(&e.id.as_str());
                let drawn = |effects: &[Effect]| effects.iter().filter(raster).map(|e| (e.id.clone(), e.params.clone())).collect::<Vec<_>>();
                of_objects.extend(drawn(&n.appearance.effects));
                of_fills.extend(n.appearance.items.iter().flat_map(|i| drawn(i.effects())));
            });
            (of_objects, of_fills)
        });
        let feathers = named.0.iter().filter(|(id, _)| id == "stylize.feather").count();
        assert_eq!((feathers, named.1.len()), (copies, copies), "{what}: one feather and one shadow of the fill for each copy");
        assert_eq!(step, named, "{what}");
    }
}

/// An open part of a member keeps its stroke in a group with the id 0 on every object whose copies carry a
/// feather: only the group's own fills leave out what a later effect closes.
#[test]
fn an_open_part_of_a_member_keeps_its_stroke_with_the_id_zero() {
    let line = craft_geom::SubPath::polyline(&[Point::new(60.0, 0.0), Point::new(80.0, 0.0), Point::new(60.0, 20.0)], false);
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)).subpaths[0].clone();
    let member = Node::path(NodeId(1), PathData::new(vec![square, line]), Appearance::default_art());
    let mut group = Node::group(NodeId(10), vec![Arc::new(member)]);
    let copied = effect("distort.transform", serde_json::json!({"moveV": 100, "copies": 1}));
    group.appearance.effects = vec![feathered(), copied, offset_10()];
    let mut d = Document::new(100.0, 100.0);
    d.setup.dont_fill_open_paths = true;
    let shown = d.with_open_fills_hidden_in(&group).into_owned();
    let [named, step] = [shown.clone(), as_step(shown)].map(|g| {
        let mut strokes = vec![];
        evaluate_container(Some(&d), &g).unwrap().walk(&mut |n| {
            if n.appearance.items.iter().any(|i| !i.is_fill()) {
                strokes.extend(n.geometric_bounds().map(|b| b.x1 > 50.0));
            }
        });
        strokes.into_iter().filter(|past_the_square| *past_the_square).count()
    });
    assert!(named > 1, "the line in the group and in its copy: {named}");
    assert_eq!(step, named);
}

/// The fill of a group paints the closed subpath of a member with an open one where the effects of the
/// group put it in the whole member: Roughen goes by the place of a subpath in its path.
#[test]
fn a_groups_fill_follows_the_closed_subpath_of_a_member_with_an_open_one() {
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let roughen = effect("distort.roughen", serde_json::json!({"size": 10, "detail": 5}));
    let copies = effect("distort.transform", serde_json::json!({"moveV": 60, "copies": 1}));
    let close = effect("addon.path.close", serde_json::json!({}));
    let outline = effect("path.offsetPath", serde_json::json!({"offset": 0.001}));
    for (what, effects, count) in [
        ("closed", vec![close.clone(), roughen.clone()], 1),
        ("copied", vec![close.clone(), copies, roughen.clone()], 2),
        ("split", vec![close, roughen, outline], 1),
    ] {
        for name in [None, Some(format!("{}#0", open_fills::OPEN_PARTS))] {
            let corner = craft_geom::SubPath::polyline(&[Point::new(60.0, 0.0), Point::new(80.0, 0.0), Point::new(60.0, 20.0)], false);
            let square = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)).subpaths[0].clone();
            let mut member = Node::path(NodeId(1), PathData::new(vec![corner, square]), Appearance::default());
            member.name = name.clone();
            let mut g = Node::group(NodeId(10), vec![Arc::new(member)]);
            g.appearance.effects = effects.clone();
            g.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(red.clone()))];
            let fills = |on: bool| {
                let mut d = Document::new(200.0, 200.0);
                d.setup.dont_fill_open_paths = on;
                let drawn = evaluate_container(Some(&d), &d.with_open_fills_hidden_in(&g)).unwrap();
                let mut subpaths = vec![];
                drawn.walk(&mut |n| {
                    if let NodeKind::Path { path, .. } = &n.kind
                        && n.appearance.items.iter().any(|i| i.is_fill() && *i.paint() == red)
                    {
                        subpaths.extend(path.subpaths.clone());
                    }
                });
                subpaths
            };
            let lefts = |all: &[craft_geom::SubPath]| {
                let mut xs: Vec<_> = all.iter().filter_map(|sp| PathData::single(sp.clone()).bounds()).map(|b| (b.y0, b.x0, b.x1)).collect();
                xs.retain(|(_, x0, _)| *x0 < 40.0);
                xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
                xs
            };
            let (whole, closed) = (fills(false), fills(true));
            assert_eq!(closed.len(), count, "{what}, member named {name:?}: the squares alone");
            let (whole, closed) = (lefts(&whole), lefts(&closed));
            let near = |(a, b): (&(f64, f64, f64), &(f64, f64, f64))| [a.0 - b.0, a.1 - b.1, a.2 - b.2].iter().all(|d| d.abs() < 1e-3);
            assert!(
                whole.len() == count && closed.len() == count && whole.iter().zip(&closed).all(near),
                "{what}, member named {name:?}: {closed:?} for {whole:?}"
            );
        }
    }
}

/// The effects of a member that follow one closing its open subpaths measure the whole member, so the
/// fill of its group is on the closed subpath where the member draws it.
#[test]
fn a_groups_fill_follows_a_member_whose_own_effects_close_and_turn_it() {
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let corner = craft_geom::SubPath::polyline(&[Point::new(60.0, 0.0), Point::new(80.0, 0.0), Point::new(60.0, 20.0)], false);
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)).subpaths[0].clone();
    let path = Node::path(NodeId(1), PathData::new(vec![square, corner]), Appearance::default());
    let close_and_turn = |n: Node| {
        let n = with_effect(n, effect("addon.path.close", serde_json::json!({})));
        with_effect(n, effect("distort.transform", serde_json::json!({"rotate": 180})))
    };
    let members = [("a path", close_and_turn(path.clone())), ("a group", close_and_turn(Node::group(NodeId(3), vec![Arc::new(path)])))];
    for (what, member) in members {
        let turned = effect("distort.transform", serde_json::json!({"moveH": 1}));
        let mut g = with_effect(Node::group(NodeId(10), vec![Arc::new(member)]), turned);
        g.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(red.clone()))];
        for (on, expected) in [(false, (1.0, 81.0)), (true, (61.0, 81.0))] {
            let mut d = Document::new(200.0, 200.0);
            d.setup.dont_fill_open_paths = on;
            let drawn = evaluate_container(Some(&d), &d.with_open_fills_hidden_in(&g)).unwrap();
            let mut filled: Option<Rect> = None;
            drawn.walk(&mut |n| {
                if n.appearance.items.iter().any(|i| i.is_fill() && *i.paint() == red)
                    && let Some(b) = n.geometric_bounds()
                {
                    filled = Some(filled.map_or(b, |f| f.union(b)));
                }
            });
            let b = filled.unwrap_or_else(|| panic!("{what}, setting {on}: the square is filled"));
            assert!(
                (b.x0 - expected.0).abs() < 1e-6 && (b.x1 - expected.1).abs() < 1e-6,
                "{what}, setting {on}: the fill is from {} to {}, not {expected:?}",
                b.x0,
                b.x1
            );
        }
    }
}

/// A hidden member with open and closed subpaths stays out of the box that the effects of a layer
/// measure, so the layer's fill is where it is without Don't Fill Open Paths.
#[test]
fn a_hidden_member_does_not_move_the_fill_of_a_layer() {
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let square = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default());
    let line = craft_geom::SubPath::polyline(&[Point::new(560.0, 0.0), Point::new(580.0, 0.0), Point::new(560.0, 20.0)], false);
    let far = shapes::rectangle(Rect::new(500.0, 0.0, 520.0, 20.0)).subpaths[0].clone();
    let mut hidden = Node::path(NodeId(3), PathData::new(vec![line, far]), Appearance::default());
    hidden.visible = false;
    // An open path that is drawn, so that the closed ones are looked for.
    let open = craft_geom::SubPath::polyline(&[Point::new(2.0, 2.0), Point::new(18.0, 2.0), Point::new(2.0, 18.0)], false);
    let open = Node::path(NodeId(4), PathData::single(open), Appearance::default());
    let mut layer = Node::layer(NodeId(10), "Layer", vectorcraft_doc::LayerColor::Preset(0));
    *layer.children_mut().unwrap() = vec![Arc::new(square), Arc::new(open), Arc::new(hidden)];
    // The offset closes the open paths and joins what it makes of them; the Transform scales about the box.
    let scale = effect("distort.transform", serde_json::json!({"scaleH": 50}));
    layer.appearance.effects = vec![effect("path.offsetPath", serde_json::json!({"offset": 1})), scale];
    layer.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(red.clone()))];
    let square_fill = |on: bool| {
        let mut d = Document::new(800.0, 200.0);
        d.setup.dont_fill_open_paths = on;
        let drawn = evaluate_container(Some(&d), &d.with_open_fills_hidden_in(&layer)).unwrap();
        let mut lefts = vec![];
        drawn.walk(&mut |n| {
            if n.appearance.items.iter().any(|i| i.is_fill() && *i.paint() == red) {
                lefts.extend(n.geometric_bounds().map(|b| b.x0));
            }
        });
        lefts.into_iter().reduce(f64::min).unwrap_or_else(|| panic!("setting {on}: nothing has the fill"))
    };
    let (whole, closed) = (square_fill(false), square_fill(true));
    assert!((whole - closed).abs() < 1e-6, "the fill starts at {closed}, and at {whole} with the setting off");
}

/// Which subpaths a group's fill leaves out does not depend on the names of its members.
#[test]
fn a_groups_fill_paints_a_closed_member_whatever_its_name() {
    let line = craft_geom::SubPath::polyline(&[Point::new(60.0, 0.0), Point::new(80.0, 0.0), Point::new(60.0, 20.0)], false);
    let line = Arc::new(Node::path(NodeId(2), PathData::single(line), Appearance::default()));
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let mut d = Document::new(100.0, 100.0);
    d.setup.dont_fill_open_paths = true;
    let mark = || Some(open_fills::OPEN_PARTS.to_string());
    for (path_name, group_name) in [(None, None), (mark(), None), (None, mark()), (mark(), mark())] {
        let mut square = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default());
        square.name = path_name.clone();
        let mut inner = Node::group(NodeId(3), vec![Arc::new(square)]);
        inner.name = group_name.clone();
        let mut g = with_effect(Node::group(NodeId(10), vec![Arc::new(inner), line.clone()]), offset_10());
        g.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(red.clone()))];
        let drawn = evaluate_container(Some(&d), &d.with_open_fills_hidden_in(&g)).unwrap();
        let (mut fills, mut names) = (vec![], vec![]);
        drawn.walk(&mut |n| {
            if n.appearance.items.iter().any(|i| i.is_fill() && *i.paint() == red) {
                fills.extend(n.geometric_bounds().map(|b| b.x1 < 50.0));
            }
            names.extend(n.name.clone());
        });
        assert_eq!(fills, [true], "the square and not the line, with names {path_name:?} and {group_name:?}");
        assert_eq!(names, group_name.into_iter().chain(path_name).collect::<Vec<_>>(), "the members keep their names");
    }
}

/// Finding the subpaths a group's fill leaves out costs a bounded placement nothing more, and a fill
/// takes no room for the open path that it leaves out.
#[test]
fn a_groups_fill_costs_a_bounded_placement_only_the_paths_it_paints() {
    use craft_geom::SubPath;
    let line = SubPath::polyline(&[Point::new(0.0, 60.0), Point::new(20.0, 60.0), Point::new(0.0, 80.0)], false);
    let squares = [0.0, 60.0].map(|x| shapes::rectangle(Rect::new(x, 0.0, x + 20.0, 20.0)).subpaths[0].clone());
    let squares = Node::path(NodeId(1), PathData::new(squares.to_vec()), Appearance::default());
    let line = Node::path(NodeId(2), PathData::single(line), Appearance::default());
    let mut g = with_effect(Node::group(NodeId(10), vec![Arc::new(squares), Arc::new(line)]), offset_10());
    g.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0))))];
    let place = |on: bool, limit: usize| {
        let mut d = Document::new(100.0, 100.0);
        d.setup.dont_fill_open_paths = on;
        let g = d.with_open_fills_hidden_in(&g);
        let mut left = limit;
        let drawn = vectorcraft_doc::live::with_placement_work(&mut left, || (evaluate_container(Some(&d), &g), 0));
        (drawn.is_some_and(|(art, _)| art.is_some()), limit - left)
    };
    let (drawn, cost) = place(false, 1000);
    assert!(drawn && cost > 0, "the squares' two outlines are charged: {cost}");
    let (drawn, unfilled) = place(true, cost);
    assert!(drawn && unfilled < cost, "the open path takes no room: {unfilled} of {cost}");
    assert_eq!(place(true, unfilled), (true, unfilled), "drawn when it just fits");
    assert!(!place(true, unfilled - 1).0, "a limit too small for the group still refuses it");
}

/// The fills and strokes of a group nested in live art become art among its members. They count
/// toward the generation budget before they are made: each of two rows takes three objects for two
/// squares (two paths in a group) and one for a clip group of three, whose region is one path. With
/// room for one less, the group keeps its rows as they are.
#[test]
fn the_paint_of_groups_in_live_art_is_made_within_the_generation_budget() {
    use vectorcraft_doc::live::with_generation_budget;

    let squares = |n: u64| -> Vec<Arc<Node>> { (1..=n).map(|i| sq(i, 5.0 * i as f64, Color::rgb(1.0, 0.0, 0.0))).collect() };
    let mut clipped = squares(3);
    if let NodeKind::Path { clipping, .. } = &mut Arc::make_mut(&mut clipped[0]).kind {
        *clipping = true;
    }
    let clip_group = Node::new(NodeId(11), NodeKind::Group { children: clipped, clip: true });
    for (mut inner, takes) in [(Node::group(NodeId(11), squares(2)), 6), (clip_group, 2)] {
        inner.appearance = Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 2.0).into();
        let members = inner.children().unwrap().len();
        let art = Node::group(NodeId(10), vec![Arc::new(inner)]);
        let painted = |limit: usize| {
            let mut art = art.clone();
            let whole = with_generation_budget(limit, || paint_groups(None, &mut art));
            let inner = &art.children().unwrap()[0];
            (whole, inner.children().unwrap().len(), has_plain_group_paint(inner))
        };
        assert_eq!(painted(takes - 1), (false, members, true));
        assert!(painted(takes).0, "the rows fit exactly");
        assert_eq!(painted(1000), (true, members + 2, false), "the members, the fill and the stroke");
    }
}

#[test]
fn a_symbol_in_linked_mask_art_follows_the_projection() {
    let projection = [1.0, 0.2, 3.0, 0.1, 1.0, 2.0, 0.01, 0.02, 1.0];
    let attachment = vectorcraft_doc::PerspectiveAttachment { projection: Some(projection), ..Default::default() };
    let h = attachment.homography().unwrap();
    let square = white_square(4);
    let mut projected_square = square.clone();
    crate::reshape::project_leaves(&mut projected_square, &h, None);
    for (owner, linked) in [(white_square(1), true), (image_node(1), true), (white_square(1), false)] {
        for inner_linked in [true, false] {
            let symbol = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "Mask".into(), xf: craft_geom::Affine::IDENTITY });
            let symbol = masked_by(symbol, square.clone(), inner_linked);
            let art = masked_by(owner.clone(), symbol, linked);
            let mut group = Node::group(NodeId(3), vec![Arc::new(art)]);
            crate::reshape::project_leaves(&mut group, &h, None);
            let [owner] = group.children().unwrap().as_slice() else { panic!("the projected group keeps its one member") };
            let mask = owner.extras().mask.as_ref().expect("the opacity mask is retained");
            assert_eq!(mask.art.projection().map(|p| p.to_array()), linked.then_some(projection));
            let inner = mask.art.extras().mask.as_ref().expect("the symbol mask is retained");
            let expected = if linked && inner_linked { &projected_square } else { &square };
            assert_eq!(inner.art.path_data(), expected.path_data(), "outer link {linked}, inner link {inner_linked}");
        }
    }
}

/// A clip group's own fill below its contents paints below every member its clipping path clips,
/// wherever the clipping path sits.
#[test]
fn a_clip_groups_fill_below_its_contents_goes_below_all_the_clipped_members() {
    let mut mask = Node::path(NodeId(3), shapes::rectangle(Rect::new(-5.0, -5.0, 20.0, 20.0)), Appearance::default());
    mask.set_clipping_path(true);
    let mask = Arc::new(mask);
    for on_top in [true, false] {
        let (a, b) = (sq(1, 0.0, Color::rgb(1.0, 0.0, 0.0)), sq(2, 5.0, Color::rgb(0.0, 0.0, 1.0)));
        let children = if on_top { vec![a, b, mask.clone()] } else { vec![mask.clone(), a, b] };
        let mut g = Node::new(NodeId(10), NodeKind::Group { children, clip: true });
        g.appearance.items.push(AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(0.0, 1.0, 0.0)))));
        g.appearance.set_contents_at(1);
        let m = evaluate_container(None, &g).unwrap();
        let ids: Vec<u64> = m.children().unwrap().iter().map(|c| c.id.0).collect();
        // The fill's art takes the group's id.
        assert_eq!(ids, if on_top { [10, 1, 2, 3] } else { [3, 10, 1, 2] }, "clipping path on top: {on_top}");
    }
}

/// Pathfinder keeps the copies of a brushed stroke row's own Transform effect regardless of
/// whether `stackOrder` is omitted, `"below"`, or `"above"`.
#[test]
fn pathfinder_keeps_brushed_stroke_copies_for_all_stack_orders() {
    let run = |extra: Option<&str>| {
        let mut n = (*sq(1, 0.0, Color::BLACK)).clone();
        n.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0).into();
        let st = n.appearance.stroke_mut().unwrap();
        st.brush = Some("Charcoal".into());
        let mut p = serde_json::json!({"moveH": 20, "copies": 2});
        if let Some(order) = extra {
            p["stackOrder"] = serde_json::json!(order);
        }
        st.effects.push(effect("distort.transform", p));
        let g = with_effect(Node::group(NodeId(10), vec![Arc::new(n)]), effect("pathfinder.add", serde_json::json!({})));
        let out = pathfinder_children(None, &g, None).unwrap();
        let mut boxes = vec![];
        for c in &out {
            c.walk(&mut |n| {
                let subpaths = n.path_data().into_iter().flat_map(|p| &p.subpaths);
                boxes.extend(subpaths.filter_map(|sp| PathData::new(vec![sp.clone()]).bounds()));
            });
        }
        boxes
    };
    let omitted = run(None);
    let below = run(Some("below"));
    let above = run(Some("above"));
    assert_eq!(below, omitted, "below matches omitted in Pathfinder");
    assert_eq!(above, omitted, "above matches omitted in Pathfinder");
    // The square is 10 pt wide and its stroke 4 pt, so the copies 20 pt apart do not touch.
    let at = |x: f64| omitted.iter().any(|b| b.width() < 20.0 && b.x0 < x + 5.0 && x + 5.0 < b.x1);
    assert_eq!([0.0, 20.0, 40.0].map(at), [true; 3], "the square and both copies: {omitted:?}");
}
