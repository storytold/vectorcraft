use super::*;
use craft_geom::{Anchor, Point, Rect, shapes};
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{CharStyle, Effect, FillLayer, NodeId, TextObject};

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

fn group_with(effect: &str) -> Node {
    let mut g = Node::group(NodeId(10), vec![sq(1, 0.0, Color::rgb(1.0, 0.0, 0.0)), sq(2, 5.0, Color::rgb(0.0, 0.0, 1.0))]);
    g.appearance.effects.push(Effect { id: effect.into(), params: serde_json::json!({}), visible: true });
    g
}

fn area(n: &Node) -> f64 {
    po::area(n.path_data().unwrap(), FillRule::NonZero).abs()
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

/// Trap takes each member's top fill that paints: a hidden fill on top is skipped, and a member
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

#[test]
fn soft_mix_blends_cmyk_bottom_to_top_and_drops_strokes() {
    let mut g = two_overlapping_cmyk_squares();
    g.appearance.effects.push(Effect { id: "pathfinder.softMix".into(), params: serde_json::json!({"mixingRate": 50.0}), visible: true });
    let [c, m, y, k] = overlap_cmyk(&g);
    assert!((c - 0.3).abs() < 0.02 && (m - 0.43).abs() < 0.02 && (y - 0.35).abs() < 0.02 && (k - 0.05).abs() < 0.02, "{c} {m} {y} {k}");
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

/// Outline strokes each edge with the top fill that paints, keeping that fill's opacity, blend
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
            assert!(n.appearance.items.iter().all(|i| i.paint().is_none()), "{effect}: {n:#?}");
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
/// paints), with Remove Unpainted Artwork on or off, and Divide leaves the area's pieces
/// unpainted for the shape's fill to paint.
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
    let items: Vec<&AppearanceItem> = n.appearance.items.iter().filter(|i| paints(i) && !geometry(i.effects()).is_empty()).collect();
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

/// A 3D effect on a live object other than a blend draws nothing on its own, so the art of that
/// object in a group has only its geometry effects applied.
#[test]
fn a_3d_effect_on_a_live_member_that_draws_flat_is_left_out() {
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
    for (what, kind) in [("repeat", NodeKind::Repeat(grid)), ("envelope", envelope)] {
        for (own, width) in [(vec![solid()], 100.0), (vec![solid(), scaled(50.0)], 50.0)] {
            let member = own.into_iter().fold(Node::new(NodeId(20), kind.clone()), with_effect);
            let g = with_effect(Node::group(NodeId(10), vec![Arc::new(member)]), effect("distort.transform", serde_json::json!({"moveH": 50})));
            let art = evaluate_container(None, &g).unwrap();
            let member = &art.children().unwrap()[0];
            assert!(member.appearance.effects.is_empty(), "{what}: {:?}", member.appearance.effects);
            let w = member.geometric_bounds().unwrap().width();
            assert!((w - width).abs() < 0.1, "{what}: {w}");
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

/// A member with a linked opacity mask keeps its own effects on it, so its mask moves with it
/// under the group's Transform; so does a member with a 3D effect, whose later geometry effects
/// apply to its 3D art.
#[test]
fn members_with_linked_masks_or_3d_effects_keep_their_own_effects() {
    let mut masked = with_effect(square_at_100(), offset_10());
    masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(
        Node::path(NodeId(2), shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)), black()),
        true,
    )));
    let mut solid = with_effect(square_at_100(), effect(crate::solids::EXTRUDE, serde_json::json!({})));
    solid.id = NodeId(3);
    solid.appearance.effects.push(scaled(50.0));
    let moved = effect("distort.transform", serde_json::json!({"moveH": 50, "strokes": true}));
    let g = with_effect(Node::group(NodeId(10), vec![Arc::new(masked), Arc::new(solid)]), moved);
    let art = evaluate_container(None, &g).unwrap();
    let ch = art.children().unwrap();
    assert!(matches!(ch[0].kind, NodeKind::Path { .. }) && crate::reshape::geometry_effects(&ch[0]).len() == 1, "{:?}", ch[0].kind);
    let mask = ch[0].extras().mask.as_deref().unwrap().art.geometric_bounds().unwrap();
    assert!((mask.x0 - 150.0).abs() < 1e-6, "the mask moves with the square: {mask:?}");
    assert!(matches!(ch[1].kind, NodeKind::Path { .. }) && ch[1].appearance.effects.len() == 2, "{:?}", ch[1].kind);
}

/// A nested group with a 3D effect stays as it is, with its members: the Transform listed after
/// its Extrude still applies to its 3D art.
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
        // The linked member keeps its own effect live, and the design copy applies its own effect
        // inside the mask. Each mask's stored art takes the group's horizontal move only.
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
    // The operation calls the hook for all three symbols. The geometry check stops at the first refused charge.
    for (left, expected_calls, spent) in [(0, 3, true), (3, 4, true), (4, 5, true), (6, 6, false)] {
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
        leaves(None, &inner, Some(&hook), &nodes, None, &mut out);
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
    leaves(None, n, None, &SymbolNodes::default(), None, &mut out);
    matches!(out.as_slice(), [one] if is_empty_operand(one))
}

/// A compound shape takes part in the operation around it as the shapes its own Pathfinder effect
/// leaves: Outline leaves the two outlines of an area with a hole, which its fill paints, so the
/// hole is filled, in a group with an effect and in another compound shape.
#[test]
fn a_nested_compound_shapes_outline_takes_part_as_its_outlines() {
    let framed = || framed_shape("pathfinder.outline", serde_json::json!({}));
    for op in ["pathfinder.add", "pathfinder.divide"] {
        for member in [framed(), Node::group(NodeId(13), vec![Arc::new(framed())])] {
            let g = with_effect(Node::group(NodeId(20), vec![Arc::new(member)]), effect(op, serde_json::json!({})));
            let out = pathfinder_children(None, &g, None).unwrap();
            let got: f64 = out.iter().map(|n| area(n)).sum();
            assert!((got - 900.0).abs() < 0.01, "{op}: {got}");
            for n in &out {
                assert_eq!(n.appearance.fill_paint().color(), Some(Color::rgb(0.0, 1.0, 0.0)), "{op}: the compound shape's fill");
                assert_eq!(n.appearance.items.iter().filter(|i| !i.is_fill() && paints(i)).count(), 1, "{op}: Outline's stroke, once");
            }
        }
    }
    let mut outer = Node::group(NodeId(20), vec![Arc::new(framed())]);
    outer.extras_mut().compound_shape = true;
    let got = po::area(&compound_shape_area(None, &outer, None).unwrap(), FillRule::NonZero).abs();
    assert!((got - 900.0).abs() < 0.01, "{got}");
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

/// Crop crops to the front shape alone: the whole area of a compound shape of two squares apart, and
/// one of the two squares that its own Divide effect leaves, as with the squares of a group.
#[test]
fn crop_takes_each_shape_a_nested_compound_shapes_effect_leaves_as_its_own() {
    let bar = || Arc::new(Node::path(NodeId(3), shapes::rectangle(Rect::new(-5.0, 2.0, 35.0, 4.0)), black()));
    let mut shape = Node::group(NodeId(11), vec![sq(1, 0.0, Color::BLACK), sq(2, 20.0, Color::BLACK)]);
    shape.extras_mut().compound_shape = true;
    let divided = with_effect(shape.clone(), effect("pathfinder.divide", serde_json::json!({})));
    let mut group = divided.clone();
    group.extras_mut().compound_shape = false;
    for (front, want, width) in [(shape, 40.0, 30.0), (divided, 20.0, 10.0), (group, 20.0, 10.0)] {
        let (got, bounds) = combined(vec![bar(), Arc::new(front)], "pathfinder.crop");
        assert!((got - want).abs() < 0.01, "{got}, not {want}");
        assert!((bounds.unwrap().width() - width).abs() < 0.01, "{bounds:?}");
    }
}

/// A compound shape's Pathfinder effect runs before its geometry effects, and its opacity and blend
/// mode apply once to each shape the effect leaves.
#[test]
fn a_nested_compound_shapes_effect_runs_before_its_geometry_effects() {
    let moved = effect("distort.transform", serde_json::json!({"moveH": 100}));
    let mut shape = with_effect(framed_shape("pathfinder.outline", serde_json::json!({})), moved);
    (shape.opacity, shape.blend) = (0.5, BlendMode::Multiply);
    let out = member_leaves(None, &shape, None);
    let total: f64 = out.iter().map(area).sum();
    assert_eq!(out.len(), 2, "the outer outline and the hole's: {out:?}");
    assert!((total - 1000.0).abs() < 0.01, "{total}");
    let bounds = out.iter().filter_map(|n| n.geometric_bounds()).reduce(|a, b| a.union(b)).unwrap();
    assert!((bounds.x0 - 100.0).abs() < 0.01 && (bounds.x1 - 130.0).abs() < 0.01, "{bounds:?}");
    for n in &out {
        assert!((n.opacity - 0.5).abs() < 1e-6, "{}", n.opacity);
        assert_eq!(n.blend, BlendMode::Multiply);
    }
}

/// The outlines that Outline leaves of a filled compound shape take part filled after the compound
/// shape's geometry effects too: a Transform effect that copies them, and Roughen, which moves the
/// two ends of an outline apart. The pieces of a Divide around it cover both.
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

/// An open outline closes as a fill closes it: with a straight line between ends that are apart,
/// whatever their handles, and with one anchor where the ends meet.
#[test]
fn an_open_outline_closes_as_its_fill_does() {
    let corner = |x: f64, y: f64| Anchor::corner(Point::new(x, y));
    let mut apart = SubPath::new(
        vec![
            Anchor::with_handles(Point::new(0.0, 0.0), Point::new(-5.0, 5.0), Point::new(0.0, 0.0)),
            corner(10.0, 0.0),
            Anchor::with_handles(Point::new(10.0, 10.0), Point::new(10.0, 10.0), Point::new(5.0, 15.0)),
        ],
        false,
    );
    close_outline(&mut apart);
    assert!(apart.closed);
    assert_eq!(apart.anchors.len(), 3);
    assert!(apart.segment_is_line(2), "{apart:?}");
    let into = Point::new(-5.0, 5.0);
    let mut ring =
        SubPath::new(vec![corner(0.0, 0.0), corner(10.0, 0.0), corner(10.0, 10.0), Anchor::with_handles(Point::ZERO, into, Point::ZERO)], false);
    close_outline(&mut ring);
    assert!(ring.closed);
    assert_eq!(ring.anchors.len(), 3);
    assert_eq!(ring.anchors[0].h_in, into);
}

/// The fills and strokes of a compound shape paint each shape its effect leaves below or above the
/// stroke Outline gives it, as its contents slot says, and an unplaced gradient spans them all.
#[test]
fn a_nested_compound_shapes_paints_keep_their_order_and_gradient() {
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    for slot in [0, 1] {
        let mut shape = framed_shape("pathfinder.outline", serde_json::json!({}));
        shape.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(red.clone()))];
        shape.appearance.set_contents_at(slot);
        let out = member_leaves(None, &shape, None);
        assert_eq!(out.len(), 2, "slot {slot}");
        for n in &out {
            let fills: Vec<bool> = n.appearance.items.iter().map(|i| i.is_fill()).collect();
            assert_eq!(fills, [slot == 1, slot == 0], "slot {slot}: bottom to top");
        }
    }
    // Two squares apart, 0 to 10 and 20 to 30, are two pieces of Divide.
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let place = |a: &Appearance| -> GradientGeom {
        let Paint::Gradient(g) = a.fill_paint() else { panic!("a gradient fill: {a:?}") };
        g.geom.expect("placed")
    };
    let mut shape = with_effect(
        Node::group(NodeId(10), vec![sq(1, 0.0, Color::BLACK), sq(2, 20.0, Color::BLACK)]),
        effect("pathfinder.divide", serde_json::json!({})),
    );
    shape.extras_mut().compound_shape = true;
    shape.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(gradient))];
    let mut whole = (*shape.appearance).clone();
    whole.pin_gradients(Rect::new(0.0, 0.0, 30.0, 10.0));
    let want = place(&whole);
    let out = member_leaves(None, &shape, None);
    assert_eq!(out.len(), 2, "{out:?}");
    for n in &out {
        assert!((area(n) - 100.0).abs() < 0.01);
        let got = place(&n.appearance);
        assert!(got.start.distance(want.start) < 0.01 && got.end.distance(want.end) < 0.01, "one gradient across both: {got:?}, not {want:?}");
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
        // They keep their own paint, also where the shape's own paint is asked for.
        let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let own = member_leaves_in_own_paint(None, &shape, None);
        assert_eq!(own.len(), 260, "{id}");
        assert!(own.iter().all(|n| n.appearance.fill_paint() == red), "{id}: the members' own fill");
    }
}

/// In its own paint, a compound shape without fills and strokes gives shapes without any, also with
/// Outline, and the shapes of one with an unplaced gradient have it unplaced.
#[test]
fn a_compound_shapes_own_paint_is_what_it_has() {
    use vectorcraft_color::{Gradient, GradientPaint};
    let gradient = AppearanceItem::Fill(FillLayer::new(Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())))));
    for id in ["pathfinder.divide", "pathfinder.outline"] {
        for items in [vec![], vec![gradient.clone()]] {
            let mut shape =
                with_effect(Node::group(NodeId(10), vec![sq(1, 0.0, Color::BLACK), sq(2, 20.0, Color::BLACK)]), effect(id, serde_json::json!({})));
            shape.extras_mut().compound_shape = true;
            shape.appearance.items = items.clone();
            let out = member_leaves_in_own_paint(None, &shape, None);
            assert!(out.len() > 1, "{id}: {out:?}");
            for n in &out {
                assert_eq!(n.appearance.items, items, "{id}");
            }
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

/// A square from `x` to `x + 10` without a fill or stroke.
fn bare_sq(id: u64, x: f64) -> Arc<Node> {
    let mut n = (*sq(id, x, Color::BLACK)).clone();
    n.appearance.items.clear();
    Arc::new(n)
}

/// The paths that `n` takes part in a Pathfinder effect as, back to front.
fn operands(n: &Node, hook: Option<OutlineHook>) -> Vec<Node> {
    let mut out = vec![];
    leaves(None, n, hook, &SymbolNodes::default(), Some(&OwnPaint::default()), &mut out);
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
    assert_eq!(look(member_leaves(None, &mix, None)), (plain, own));
    let _mixing = Mixing::enter(true);
    assert_eq!(look(member_leaves(None, &mix, None)), (own, plain));
}

/// A compound shape in a nested operation past the budget is painted as it is drawn, with the stroke of
/// its Outline effect, for a mix as for the other operations. This also holds in an evaluation that
/// asks for the compound shape's own paint, which it gives outside such an operation.
#[test]
fn a_nested_operation_past_its_budget_takes_a_compound_shape_as_it_is_drawn() {
    let mut shape = framed_shape("pathfinder.outline", serde_json::json!({}));
    shape.id = NodeId(1000);
    // The fills and strokes on each of the outlines: the outer one and the hole's.
    let rows = |lv: Vec<Node>| -> Vec<(usize, usize)> {
        let count = |l: &Node, fill: bool| l.appearance.items.iter().filter(|i| i.is_fill() == fill && paints(i)).count();
        lv.iter().filter(|l| l.id == NodeId(1000)).map(|l| (count(l, true), count(l, false))).collect()
    };
    assert_eq!(rows(member_leaves_in_own_paint(None, &shape, None)), [(1, 0); 2], "outside an operation");
    for id in ["pathfinder.divide", "pathfinder.hardMix", "pathfinder.softMix"] {
        let mut group = crossing_bars(130, id);
        group.children_mut().unwrap().push(Arc::new(shape.clone()));
        assert_eq!(rows(member_leaves(None, &group, None)), [(1, 1); 2], "{id}: as drawn");
        assert_eq!(rows(member_leaves_in_own_paint(None, &group, None)), [(1, 1); 2], "{id}: in its own paint");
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
/// toward the budget of the evaluation, which stops them.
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
    for (levels, spent) in [(2, false), (6, true)] {
        let nodes = SymbolNodes::default();
        nodes.restart_with(100);
        leaves(None, &nested(levels), None, &nodes, Some(&OwnPaint::default()), &mut vec![]);
        assert_eq!(nodes.spent(), spent, "{levels} levels");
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
    crate::reshape::reshape_leaves(&mut art, &copies.appearance.effects.iter().collect::<Vec<_>>(), &copies.appearance.effects, None);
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

/// Finding the subpaths a group's fill leaves out costs a bounded placement nothing more: a group
/// that fits with Don't Fill Open Paths off fits with it on.
#[test]
fn a_group_costs_a_bounded_placement_the_same_with_open_paths_unfilled() {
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
    assert_eq!(place(true, cost), (true, cost), "drawn within the same limit");
    assert!(!place(true, cost - 1).0, "a limit too small for the group still refuses it");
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
