//! Live effects on the clipping path of a clip group: the region it clips to takes the shape its
//! geometry effects give it, on the canvas as in an export.

use std::sync::Arc;

use craft_geom::{PathData, Rect, Shape, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Arrowhead, Document, Effect, Node, NodeId, NodeKind};

use crate::{bake_document, clip_has_effects, clip_outline, expanded_clip};

fn fx(id: &str, params: Value) -> Effect {
    Effect { id: id.into(), params, visible: true }
}

/// A 100 pt square clipping path at (50, 50) with `effects`.
fn clipping_path(id: u64, effects: Vec<Effect>) -> Node {
    let mut p = Node::path(NodeId(id), shapes::rectangle(Rect::new(50.0, 50.0, 150.0, 150.0)), Appearance::default());
    if let NodeKind::Path { clipping, .. } = &mut p.kind {
        *clipping = true;
    }
    p.appearance.effects = effects;
    p
}

/// Black 40 pt point type at (5, 60) with `effects`.
fn text(id: u64, effects: Vec<Effect>) -> Node {
    use vectorcraft_doc::text::{CharStyle, TextObject};
    let style = CharStyle { size: 40.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let mut t = Node::new(NodeId(id), NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(5.0, 60.0), "IIII", style))));
    t.appearance.effects = effects;
    t
}

/// A clip group: `clip` clipping a red 200 pt square at the origin.
pub(super) fn clip_group(id: u64, clip: Node) -> Node {
    let art = Node::path(
        NodeId(id + 100),
        shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)),
        Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0),
    );
    Node::new(NodeId(id), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true })
}

fn bounds(n: &Node) -> Rect {
    clip_outline(n).map(|(bp, _)| bp.bounding_box()).unwrap()
}

/// The clipping path of the first clip group in `doc` after an export bakes it.
fn baked_clip(doc: &Document) -> Arc<Node> {
    fn first(n: &Arc<Node>) -> Option<Arc<Node>> {
        match &n.kind {
            NodeKind::Group { clip: true, .. } => n.clipping_path().cloned(),
            _ => n.children()?.iter().find_map(first),
        }
    }
    let baked = bake_document(doc).unwrap();
    baked.layers.iter().find_map(first).unwrap()
}

#[test]
fn transform_moves_the_clip() {
    let clip = clipping_path(1, vec![fx("distort.transform", json!({"moveH": 60}))]);
    let b = bounds(&clip);
    assert!((b.x0 - 110.0).abs() < 1e-6 && (b.x1 - 210.0).abs() < 1e-6, "the clip moves with the clipping path: {b:?}");
    assert!((b.y0 - 50.0).abs() < 1e-6 && (b.y1 - 150.0).abs() < 1e-6, "{b:?}");
}

/// An expanded clipping path clips as before without effects; a hidden member of a group is not
/// part of the region and keeps its effects.
#[test]
fn an_expanded_clipping_path_keeps_its_region() {
    let offset = || fx("path.offsetPath", json!({"offset": 5}));
    let shadow = || fx("stylize.dropShadow", json!({}));
    let mut hidden = clipping_path(3, vec![offset()]);
    hidden.visible = false;
    let mut group = Node::group(NodeId(1), vec![Arc::new(clipping_path(2, vec![offset(), shadow()])), Arc::new(hidden.clone())]);
    group.appearance.effects = vec![shadow()];
    let expanded = expanded_clip(&group).unwrap();
    assert_eq!(bounds(&expanded), bounds(&group));
    assert!(!clip_has_effects(&expanded));
    assert_eq!(*expanded.children().unwrap()[1], hidden);

    // The geometry effect of a fill is in the region too.
    let mut filled = clipping_path(4, vec![]);
    filled.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
    filled.appearance.items[0].effects_mut().push(offset());
    let expanded = expanded_clip(&filled).unwrap();
    assert_eq!(bounds(&expanded), bounds(&filled));
    assert!(matches!(expanded.kind, NodeKind::Path { .. }) && expanded.is_clipping_path() && !clip_has_effects(&expanded));

    assert!(expanded_clip(&clipping_path(5, vec![])).is_none());
    assert!(expanded_clip(&Node::group(NodeId(6), vec![Arc::new(hidden)])).is_none());
}

/// A symbol instance in the clipping path of opacity mask art, alone or in a Repeat, adds nothing
/// to the region where the instances in the mask become art, and one among the clipped art becomes
/// its symbol's art.
#[test]
fn an_instance_in_a_masks_clipping_path_adds_nothing_to_the_region() {
    let instance = |id: u64| Arc::new(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "Wide".into(), xf: craft_geom::Affine::IDENTITY }));
    let mut doc = Document::new(400.0, 400.0);
    let look = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
    let wide = Node::path(NodeId(20), shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 300.0)), look);
    doc.symbols.push(vectorcraft_doc::Symbol { name: "Wide".into(), art: Arc::new(wide), dynamic: false });
    let repeat = Node::new(NodeId(4), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(vec![instance(5)], 20.0, 20.0)));
    for (what, member) in [("instance", instance(3)), ("repeat", Arc::new(repeat))] {
        let clip = Node::group(NodeId(1), vec![Arc::new(clipping_path(2, vec![])), member]);
        let mut art = clip_group(6, clip);
        art.children_mut().unwrap().push(instance(7));
        let mut n = Node::path(NodeId(8), shapes::rectangle(Rect::new(50.0, 50.0, 150.0, 150.0)), Appearance::default_art());
        n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
        let mut left = 1_000;
        assert!(crate::draw_mask_art(&doc, &mut n, &mut left, false, &|_| true), "{what}");
        let members = n.extras().mask.as_ref().unwrap().art.children().unwrap().clone();
        assert_eq!(bounds(&members[0]), Rect::new(50.0, 50.0, 150.0, 150.0), "{what}");
        assert!(matches!(members[2].kind, NodeKind::Group { .. }), "{what}: the clipped instance becomes art: {:?}", members[2]);
    }
}

/// A brushed stroke of a clipping path becomes its brush art beside the region.
#[test]
fn expand_art_expands_a_clipping_paths_brushed_stroke() {
    for compound in [false, true] {
        let mut clip = clipping_path(2, vec![]);
        clip.set_clipping_path(false);
        if compound {
            clip = Node::new(NodeId(3), NodeKind::Compound { children: vec![Arc::new(clip)], rule: craft_geom::FillRule::EvenOdd });
        }
        clip.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0).into();
        clip.appearance.stroke_mut().unwrap().brush = Some("Test brush".into());
        assert!(clip.appearance.is_basic());
        let mut group = clip_group(1, clip);
        let mut d = Document::new(400.0, 400.0);
        let mut calls = 0;
        crate::expand_art(&mut d, &mut group, &mut |d, path, _, _| {
            calls += 1;
            Some(Node::path(d.alloc_id(), path.clone(), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)))
        });
        assert_eq!(calls, 1);
        group.walk(&mut |n| assert!(n.appearance.stroke().is_none_or(|s| s.brush.is_none())));
        assert!(group.children().unwrap().iter().any(|n| n.clips()));
    }
}

/// The pieces of a clipping path that paints as a group expand, in a group in it as well.
#[test]
fn expand_art_expands_the_members_of_a_painted_clipping_group() {
    let mut stroke = clipping_path(2, vec![]);
    stroke.set_clipping_path(false);
    stroke.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0).into();
    stroke.appearance.stroke_mut().unwrap().brush = Some("Test brush".into());
    // A piece has fills or strokes, not both.
    stroke.appearance.items.retain(|i| !i.is_fill());
    let mut fill = clipping_path(3, vec![]);
    fill.set_clipping_path(false);
    fill.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    fill.appearance.items.retain(|i| i.is_fill());
    let item = fill.appearance.items[0].clone();
    fill.appearance.items.push(item);
    let nested = Node::group(NodeId(4), vec![Arc::new(stroke), Arc::new(fill)]);
    let mut pieces = Node::group(NodeId(5), vec![Arc::new(nested)]);
    pieces.extras_mut().clip_pieces = true;
    let mut group = clip_group(1, pieces);
    let mut d = Document::new(400.0, 400.0);
    let mut calls = 0;
    crate::expand_art(&mut d, &mut group, &mut |d, path, _, _| {
        calls += 1;
        Some(Node::path(d.alloc_id(), path.clone(), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)))
    });
    assert_eq!(calls, 1);
    group.walk(&mut |n| {
        assert!(n.appearance.stroke().is_none_or(|s| s.brush.is_none()));
        assert!(n.appearance.is_basic());
    });
    assert!(group.children().unwrap().iter().any(|n| n.clips()));
}

#[test]
fn roughen_clips_as_an_export_does() {
    let mut d = Document::new(400.0, 400.0);
    let layer = d.layers[0].id;
    let group = clip_group(1, clipping_path(2, vec![fx("distort.roughen", json!({"size": 10, "detail": 10, "relative": false}))]));
    d.insert(Some(layer), 0, group.clone()).unwrap();
    let NodeKind::Group { children, .. } = &group.kind else { panic!("not a group") };
    let live = clip_outline(&children[0]).unwrap();
    let exported = clip_outline(&baked_clip(&d)).unwrap();
    assert_eq!(live.1, exported.1);
    assert_eq!(live.0, exported.0, "the canvas clips by the outline the export writes");
    assert_ne!(live.0.bounding_box(), Rect::new(50.0, 50.0, 150.0, 150.0), "the roughened outline, not the plain square");
}

#[test]
fn nested_members_keep_their_effects() {
    // A group as the clipping path: its member's Transform effect moves its part of the region.
    let moved = clipping_path(2, vec![fx("distort.transform", json!({"moveV": 60}))]);
    let group = Node::group(NodeId(1), vec![Arc::new(moved)]);
    let b = bounds(&group);
    assert!((b.y0 - 110.0).abs() < 1e-6 && (b.y1 - 210.0).abs() < 1e-6, "{b:?}");
    // A clip group as the clipping path clips by its own clipping path, effects and all.
    let nested = clip_group(3, clipping_path(4, vec![fx("distort.transform", json!({"moveH": -30}))]));
    let b = bounds(&nested);
    assert!((b.x0 - 20.0).abs() < 1e-6 && (b.x1 - 120.0).abs() < 1e-6, "{b:?}");
    // So does the nested clip group's own effect.
    let mut nested = clip_group(7, clipping_path(8, vec![]));
    nested.appearance.effects.push(fx("distort.transform", json!({"moveH": 30})));
    let b = bounds(&nested);
    assert!((b.x0 - 80.0).abs() < 1e-6 && (b.x1 - 180.0).abs() < 1e-6, "{b:?}");
    // The group's own Transform effect applies on top of its members'.
    let mut group = Node::group(NodeId(5), vec![Arc::new(clipping_path(6, vec![fx("distort.transform", json!({"moveV": 60}))]))]);
    group.appearance.effects.push(fx("distort.transform", json!({"moveH": 10})));
    let b = bounds(&group);
    assert!((b.x0 - 60.0).abs() < 1e-6 && (b.y0 - 110.0).abs() < 1e-6, "{b:?}");
}

#[test]
fn a_roughened_group_clips_as_an_export_does() {
    // Two members side by side, Roughen on the group: each member is roughened, as in the export.
    let member = |id: u64, x: f64| {
        Arc::new(Node::path(
            NodeId(id),
            shapes::rectangle(Rect::new(x, 50.0, x + 40.0, 150.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        ))
    };
    let mut clip = Node::group(NodeId(2), vec![member(3, 50.0), member(4, 110.0)]);
    clip.appearance.effects.push(fx("distort.roughen", json!({"size": 10, "detail": 10, "relative": false})));
    let mut d = Document::new(400.0, 400.0);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, clip_group(1, clip.clone())).unwrap();
    let live = clip_outline(&clip).unwrap();
    assert_eq!(live.0, clip_outline(&baked_clip(&d)).unwrap().0, "the canvas clips by the outline the export writes");
    assert_ne!(live.0.bounding_box(), Rect::new(50.0, 50.0, 150.0, 150.0));
}

#[test]
fn a_compound_paths_member_keeps_its_effect() {
    // A ring whose hole a Transform effect moves 20 pt right, as the export bakes it.
    let ring = |effects: Vec<Effect>| {
        let outer = Node::path(NodeId(3), shapes::rectangle(Rect::new(50.0, 50.0, 150.0, 150.0)), Appearance::default());
        let mut hole = Node::path(NodeId(4), shapes::rectangle(Rect::new(75.0, 75.0, 125.0, 125.0)), Appearance::default());
        hole.appearance.effects = effects;
        Node::new(NodeId(2), NodeKind::Compound { children: vec![Arc::new(outer), Arc::new(hole)], rule: craft_geom::FillRule::EvenOdd })
    };
    let moved = ring(vec![fx("distort.transform", json!({"moveH": 20}))]);
    let mut d = Document::new(400.0, 400.0);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, clip_group(1, moved.clone())).unwrap();
    let live = clip_outline(&moved).unwrap();
    assert_eq!(live, clip_outline(&baked_clip(&d)).unwrap(), "the canvas clips by the outline the export writes");
    assert_ne!(live, clip_outline(&ring(vec![])).unwrap(), "the hole moves");
    // With a Transform of the compound path's own moving the whole ring 10 pt down after it.
    let mut both = moved.clone();
    both.appearance.effects.push(fx("distort.transform", json!({"moveV": 10})));
    let mut d = Document::new(400.0, 400.0);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, clip_group(1, both.clone())).unwrap();
    let live = clip_outline(&both).unwrap();
    assert_eq!(live, clip_outline(&baked_clip(&d)).unwrap(), "the canvas clips by the outline the export writes");
    assert_ne!(live.0.bounding_box(), clip_outline(&moved).unwrap().0.bounding_box(), "the ring moves down");
}

#[test]
fn the_clipping_paths_effects_apply_before_the_clip_groups() {
    // Scale 50 % on the clipping path, then Offset Path 10 on its clip group: the region is the
    // half-size square grown by 10, as if the clipping path had been drawn at half size.
    let group = |clip: Node| {
        let mut g = clip_group(1, clip);
        g.appearance.effects.push(fx("path.offsetPath", json!({"offset": 10})));
        g
    };
    let scaled = group(clipping_path(2, vec![fx("distort.transform", json!({"scaleH": 50, "scaleV": 50}))]));
    let mut half = clipping_path(2, vec![]);
    if let NodeKind::Path { path, .. } = &mut half.kind {
        *path = shapes::rectangle(Rect::new(75.0, 75.0, 125.0, 125.0));
    }
    let want = bounds(&group(half));
    let got = bounds(&scaled);
    assert!((got.x0 - want.x0).abs() < 0.5 && (got.x1 - want.x1).abs() < 0.5, "{got:?} against {want:?}");
    assert!((want.x0 - 65.0).abs() < 0.5, "{want:?}");
    // The clip group as the canvas evaluates it for its effect, and as an export bakes it.
    let evaluated = crate::evaluate_container(None, &scaled).unwrap();
    let NodeKind::Group { children, clip: true } = &evaluated.kind else { panic!("not a clip group") };
    let b = clip_outline(&children[0]).unwrap().0.bounding_box();
    assert!((b.x0 - want.x0).abs() < 0.5 && (b.x1 - want.x1).abs() < 0.5, "evaluated: {b:?} against {want:?}");
    let mut d = Document::new(400.0, 400.0);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, scaled).unwrap();
    let b = clip_outline(&baked_clip(&d)).unwrap().0.bounding_box();
    assert!((b.x0 - want.x0).abs() < 0.5 && (b.x1 - want.x1).abs() < 0.5, "exported: {b:?} against {want:?}");
}

#[test]
fn a_clip_group_with_a_fill_or_stroke_of_its_own_clips_as_the_canvas_does() {
    // A clip group with a fill or a stroke of its own and no effects: the export turns its paint
    // into art and still clips by the outline the canvas clips by, Transform copies included.
    let items = [
        vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK))),
        vectorcraft_doc::AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 2.0)),
    ];
    let copies = || fx("distort.transform", json!({"moveH": 60, "copies": 1}));
    let roughen = fx("distort.roughen", json!({"size": 10, "detail": 10, "relative": false}));
    // A ring: a compound path of two squares with effects `own`, its hole with effects `hole_fx`.
    let ring = |hole_fx: Vec<Effect>, own: Vec<Effect>| {
        let outer = Node::path(NodeId(3), shapes::rectangle(Rect::new(50.0, 50.0, 150.0, 150.0)), Appearance::default());
        let mut hole = Node::path(NodeId(4), shapes::rectangle(Rect::new(75.0, 75.0, 125.0, 125.0)), Appearance::default());
        hole.appearance.effects = hole_fx;
        let mut c = Node::new(NodeId(2), NodeKind::Compound { children: vec![Arc::new(outer), Arc::new(hole)], rule: craft_geom::FillRule::EvenOdd });
        c.appearance.effects = own;
        c
    };
    let clips = [
        ("copies", clipping_path(2, vec![copies()])),
        ("roughen", clipping_path(2, vec![roughen])),
        ("a compound path's copies", ring(vec![], vec![copies()])),
        ("a compound path member's copies", ring(vec![copies()], vec![])),
    ];
    for item in &items {
        for (what, clip) in &clips {
            let mut d = Document::new(400.0, 400.0);
            let layer = d.layers[0].id;
            let live = clip_outline(clip).unwrap();
            let mut group = clip_group(1, clip.clone());
            group.appearance.items.push(item.clone());
            d.insert(Some(layer), 0, group).unwrap();
            let exported = clip_outline(&baked_clip(&d)).unwrap();
            assert_eq!(live, exported, "{what} with {item:?}: the canvas clips by the outline the export writes");
        }
    }
    // The middle of the ring, which its copy 60 pt to the right doesn't reach, stays outside the clip,
    // also when the ring has a stroke, with an Offset Path of its own or without.
    let mut painted = ring(vec![], vec![copies()]);
    painted.appearance.items.push(items[1].clone());
    let mut grown = painted.clone();
    grown.appearance.items[0].effects_mut().push(fx("path.offsetPath", json!({"offset": 2})));
    let mut marked = grown.clone();
    marked.set_clipping_path(true);
    for clip in [&clips[2].1, &painted, &grown, &marked] {
        let mut d = Document::new(400.0, 400.0);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, clip_group(1, clip.clone())).unwrap();
        for (what, (outline, rule)) in [("canvas", clip_outline(clip).unwrap()), ("export", clip_outline(&baked_clip(&d)).unwrap())] {
            let inside = |x: f64| craft_geom::hit::fill_contains(&outline, rule, craft_geom::Point::new(x, 100.0));
            assert_eq!([60.0, 100.0, 160.0, 200.0].map(inside), [true, false, false, true], "{what}");
        }
    }
    let b = bounds(&clips[0].1);
    assert!((b.x0 - 50.0).abs() < 1e-6 && (b.x1 - 210.0).abs() < 1e-6, "the clip covers both copies: {b:?}");
}

#[test]
fn nested_effects_apply_before_the_clip_groups() {
    // The clip group grows its clipping path by 10 (Offset Path). Inside the clipping path a
    // Transform moves a member 60 pt right: the region grows from the moved member.
    let evaluated = |clip: Node| {
        let mut g = clip_group(1, clip);
        g.appearance.effects.push(fx("path.offsetPath", json!({"offset": 10})));
        let e = crate::evaluate_container(None, &g).unwrap();
        let NodeKind::Group { children, clip: true } = &e.kind else { panic!("not a clip group") };
        clip_outline(&children[0]).unwrap().0.bounding_box()
    };
    let moved = || clipping_path(3, vec![fx("distort.transform", json!({"moveH": 60}))]);
    let close = |a: Rect, b: Rect| (a.x0 - b.x0).abs() < 0.5 && (a.x1 - b.x1).abs() < 0.5 && (a.y0 - b.y0).abs() < 0.5;
    let want = Rect::new(100.0, 40.0, 220.0, 160.0);
    // A group holding the member.
    let b = evaluated(Node::group(NodeId(2), vec![Arc::new(moved())]));
    assert!(close(b, want), "group: {b:?}");
    // A compound path of the member, with a Transform of its own moving it 10 pt down.
    let mut compound = Node::new(NodeId(2), NodeKind::Compound { children: vec![Arc::new(moved())], rule: craft_geom::FillRule::NonZero });
    compound.appearance.effects.push(fx("distort.transform", json!({"moveV": 10})));
    let b = evaluated(compound);
    assert!(close(b, Rect::new(100.0, 50.0, 220.0, 170.0)), "compound: {b:?}");
}

/// An arched envelope of a square with `appearance`, with Distort Appearance and Distort Pattern Fills on.
fn arched_square(id: u64, appearance: Appearance) -> Node {
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
    let square = Node::path(NodeId(id + 1), shapes::rectangle(Rect::new(50.0, 50.0, 150.0, 150.0)), appearance);
    Node::new(
        NodeId(id),
        NodeKind::Envelope {
            content: vec![Arc::new(square)],
            kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
            frame: Box::new(craft_geom::Affine::IDENTITY),
            options: EnvelopeOptions { distort_appearance: true, distort_pattern_fills: true, ..Default::default() },
            fidelity: 50.0,
            editing: false,
        },
    )
}

#[test]
fn projecting_a_linked_mask_keeps_envelope_clipping_effects() {
    let plain = arched_square(10, Appearance::default_art());
    let mut own = plain.clone();
    own.appearance.effects.push(fx("path.offsetPath", json!({"offset": 10})));
    super::assert_projected_mask_clip_region(plain.clone(), own);

    let mut source = plain.clone();
    Arc::make_mut(&mut source.children_mut().unwrap()[0]).appearance.effects.push(fx("path.offsetPath", json!({"offset": 10})));
    super::assert_projected_mask_clip_region(plain, source);
}

/// With Distort Appearance on, the Transform effect of a group or of type that is a clipping path
/// moves the region before the envelope bends it: the region is that of the same clipping path moved
/// there by itself.
#[test]
fn an_envelope_bends_the_region_that_the_effects_of_a_clipping_group_or_type_make() {
    use craft_geom::{Affine, Point};
    use vectorcraft_doc::{CharStyle, TextObject};

    let style = CharStyle { size: 100.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let text = Node::new(NodeId(2), NodeKind::Text(Box::new(TextObject::point(Point::new(50.0, 150.0), "H", style))));
    let group = Node::group(NodeId(2), vec![Arc::new(clipping_path(3, vec![]))]);
    for (name, clip) in [("group", group), ("type", text)] {
        let region = |clip: Node| {
            let mut envelope = arched_square(10, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            let NodeKind::Envelope { content, .. } = &mut envelope.kind else { panic!("an envelope") };
            // The square at 0 to 400 points gives every envelope the same box.
            let square = Node::path(NodeId(11), shapes::rectangle(Rect::new(0.0, 0.0, 400.0, 400.0)), Appearance::default());
            *content = vec![Arc::new(square), Arc::new(clip_group(1, clip))];
            let clips = clips_in([&crate::expand_live_deep(None, &envelope)]);
            assert_eq!(clips.len(), 1, "{name}");
            bounds(&clips[0])
        };
        let mut moved = clip.clone();
        moved.transform(Affine::translate((150.0, 0.0)), false);
        let mut effect = clip.clone();
        effect.appearance.effects.push(fx("distort.transform", json!({"moveH": 150})));
        let (plain, moved, effect) = (region(clip), region(moved), region(effect));
        let differs = |a: Rect, b: Rect| (a.x0 - b.x0).abs().max((a.y0 - b.y0).abs()).max((a.x1 - b.x1).abs()).max((a.y1 - b.y1).abs());
        assert!(differs(moved, effect) < 0.5, "{name}: {effect:?}, moved by itself: {moved:?}");
        assert!(differs(moved, plain + craft_geom::Vec2::new(150.0, 0.0)) > 1.0, "{name}: the bent region moved is another one");
    }
}

/// A grid of copies of `clip`'s clip group, and a blend of two of those groups.
fn repeat_and_blend(clip: &Node) -> [Node; 2] {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, RepeatSpec};
    let key = |id| Arc::new(clip_group(id, clip.clone()));
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
    [
        Node::new(NodeId(1), NodeKind::Repeat(RepeatSpec::grid(vec![key(2)], 20.0, 20.0))),
        Node::new(NodeId(1), NodeKind::Blend { children: vec![key(2), key(3)], spec }),
    ]
}

/// The clipping paths of the clip groups in `art`, in order.
fn clips_in<'a>(art: impl IntoIterator<Item = &'a Node>) -> Vec<Arc<Node>> {
    fn collect(n: &Node, out: &mut Vec<Arc<Node>>) {
        match &n.kind {
            NodeKind::Group { children, clip: true } => out.extend(children.first().cloned()),
            _ => n.children().into_iter().flatten().for_each(|c| collect(c, out)),
        }
    }
    let mut out = vec![];
    art.into_iter().for_each(|n| collect(n, &mut out));
    out
}

#[test]
fn an_envelope_clipping_in_a_repeat_or_blend_exports_the_region_the_canvas_clips_to() {
    let red = || Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    for appearance in [Appearance::basic(Paint::None, red(), 20.0), Appearance::basic(red(), red(), 20.0)] {
        let envelope = arched_square(10, appearance);
        // The envelope as the clipping path, and a group that holds it.
        for clip in [envelope.clone(), Node::group(NodeId(20), vec![Arc::new(envelope)])] {
            for live in repeat_and_blend(&clip) {
                // The canvas evaluates one level and clips by the live envelopes in the copies.
                let canvas = clips_in(&crate::expand_live(None, &live));
                let exported = clips_in([&crate::expand_live_deep(None, &live)]);
                assert!(canvas.len() > 1);
                assert_eq!(canvas.len(), exported.len());
                for (live, written) in canvas.iter().zip(&exported) {
                    let region = clip_outline(live);
                    assert!(region.is_some());
                    assert_eq!(clip_outline(written), region, "the stroke does not widen the region");
                }
            }
        }
    }
}

/// The clipping path of a clip group with clipping path `clip`, as a direct export writes it.
fn clip_as_exported(clip: &Node) -> Arc<Node> {
    let mut d = Document::new(400.0, 400.0);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, clip_group(200, clip.clone())).unwrap();
    baked_clip(&d)
}

/// Asserts that `a` and `b` clip to the same region, by its bounds and area.
fn assert_same_region(a: &Node, b: &Node, what: &str) {
    let [(a, _), (b, _)] = [a, b].map(|n| clip_outline(n).expect("a region"));
    let (p, q) = (a.bounding_box(), b.bounding_box());
    let edges = [p.x0 - q.x0, p.y0 - q.y0, p.x1 - q.x1, p.y1 - q.y1];
    assert!(edges.iter().all(|d| d.abs() < 1e-3), "{what}: {p:?} and {q:?}");
    assert!((a.area().abs() - b.area().abs()).abs() < 0.1, "{what}: areas {} and {}", a.area(), b.area());
}

/// `envelope` with Distort Appearance set to `on`.
fn distorting_appearance(mut envelope: Node, on: bool) -> Node {
    let NodeKind::Envelope { options, .. } = &mut envelope.kind else { panic!("not an envelope") };
    options.distort_appearance = on;
    envelope
}

#[test]
fn geometry_effects_in_an_envelope_reshape_the_region_it_clips_to() {
    let offset = || fx("path.offsetPath", json!({"offset": 10}));
    let unpainted = || Appearance::basic(Paint::None, Paint::None, 0.0);
    let plain = arched_square(10, unpainted());
    let region = |n: &Node| clip_outline(n).expect("a region");
    // Offset Path on the path, on its fill and on a group around it.
    let mut own = unpainted();
    own.effects.push(offset());
    let own = arched_square(10, own);
    let mut on_fill = unpainted();
    for item in &mut on_fill.items {
        if let vectorcraft_doc::AppearanceItem::Fill(f) = item {
            f.effects.push(offset());
        }
    }
    let on_fill = arched_square(10, on_fill);
    let mut on_group = plain.clone();
    let content = on_group.children_mut().unwrap();
    let mut group = Node::group(NodeId(13), std::mem::take(content));
    group.appearance.effects.push(offset());
    content.push(Arc::new(group));
    // Offset Path on a blend of two copies of the path.
    let mut on_blend = plain.clone();
    let content = on_blend.children_mut().unwrap();
    let spec = Box::new(vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(1), ..Default::default() });
    let mut blend = Node::new(NodeId(14), NodeKind::Blend { children: vec![content[0].clone(), content[0].clone()], spec });
    blend.appearance.effects.push(offset());
    *content = vec![Arc::new(blend)];

    for (what, envelope) in [("path", own), ("fill", on_fill), ("group", on_group), ("blend", on_blend)] {
        let [on, off] = [true, false].map(|on| distorting_appearance(envelope.clone(), on));
        for clip in [&on, &off] {
            assert_ne!(region(clip), region(&plain), "{what}: Offset Path reshapes the region");
            // The canvas, a direct export and an exported repeat or blend clip alike.
            assert_same_region(clip, &clip_as_exported(clip), what);
            let held = Node::group(NodeId(20), vec![Arc::new(clip.clone())]);
            assert_same_region(&held, clip, what);
            assert_same_region(&held, &clip_as_exported(&held), what);
            // The enclosing group's effect moves the region after the envelope reshapes it.
            let moved = fx("distort.transform", json!({"moveH": 30}));
            let mut expected = crate::reshape::clip_region_path(clip).unwrap();
            expected.appearance.effects.push(moved.clone());
            for member in [clip.clone(), held, clip_group(21, clip.clone())] {
                let mut outer = Node::group(NodeId(22), vec![Arc::new(member)]);
                outer.appearance.effects.push(moved.clone());
                assert_same_region(&outer, &expected, what);
                assert_same_region(&clip_as_exported(&outer), &expected, what);
            }
            // The clip group itself or a plain group around it moves the existing clip region.
            let clipped = clip_group(21, clip.clone());
            for mut outer in [clipped.clone(), Node::group(NodeId(22), vec![Arc::new(clipped)])] {
                outer.appearance.effects.push(moved.clone());
                let canvas = crate::evaluate_container(None, &outer).unwrap();
                let canvas_clips = clips_in([&canvas]);
                assert_same_region(&canvas_clips[0], &expected, what);
                let mut d = Document::new(400.0, 400.0);
                let layer = d.layers[0].id;
                d.insert(Some(layer), 0, outer).unwrap();
                assert_same_region(&baked_clip(&d), &expected, what);
            }
            for live in repeat_and_blend(clip) {
                let canvas = clips_in(&crate::expand_live(None, &live));
                let exported = clips_in([&crate::expand_live_deep(None, &live)]);
                assert!(canvas.len() > 1);
                assert_eq!(canvas.len(), exported.len());
                for (live, written) in canvas.iter().zip(&exported) {
                    assert_same_region(live, written, what);
                }
            }
        }
        // Without Distort Appearance the effect applies to the shape the envelope has bent.
        let mut late = crate::reshape::clip_region_path(&plain).unwrap();
        late.appearance.effects.push(offset());
        assert_same_region(&off, &late, what);
        // With it, the envelope bends the paths, groups and live objects with their effects applied.
        assert_ne!(region(&on), region(&off), "{what}");
    }
}

/// A grid of one copy of `clip`'s clip group.
fn single_repeat(clip: Node) -> Node {
    use vectorcraft_doc::{RepeatKind, RepeatSpec};
    let mut spec = RepeatSpec::grid(vec![Arc::new(clip_group(20, clip))], 20.0, 20.0);
    let RepeatKind::Grid { rows, cols, .. } = &mut spec.kind else { panic!("a grid") };
    (*rows, *cols) = (1, 1);
    Node::new(NodeId(21), NodeKind::Repeat(spec))
}

#[test]
fn pathfinder_combines_clipped_repeat_contents_before_a_group_transform() {
    use vectorcraft_doc::{RepeatKind, RepeatSpec};

    let move_down = fx("distort.transform", json!({"moveV": 5}));
    let move_right = fx("distort.transform", json!({"moveH": 30}));
    for (case, source_effect, repeat_effect, y0, y1) in
        [("plain", false, false, 0.0, 10.0), ("source effect", true, false, 0.0, 15.0), ("repeat effect", false, true, 5.0, 15.0)]
    {
        let mut clip = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
        clip.set_clipping_path(true);
        if source_effect {
            clip.appearance.effects.push(move_down.clone());
        }
        let art = Node::path(
            NodeId(2),
            shapes::rectangle(Rect::new(5.0, 0.0, 15.0, 10.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        let source = Node::new(NodeId(3), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
        let mut spec = RepeatSpec::grid(vec![Arc::new(source)], 20.0, 20.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut spec.kind else { panic!("a grid") };
        (*rows, *cols) = (1, 1);
        let mut repeat = Node::new(NodeId(4), NodeKind::Repeat(spec));
        if repeat_effect {
            repeat.appearance.effects.push(move_down.clone());
        }
        for nested in [false, true] {
            let mut group = Node::group(NodeId(5), vec![Arc::new(repeat.clone())]);
            group.appearance.effects.push(fx("pathfinder.add", json!({})));
            if nested {
                group = Node::group(NodeId(6), vec![Arc::new(group)]);
            }
            group.appearance.effects.push(move_right.clone());
            // Unite covers both rectangles, including the art behind the clip.
            let expected = Rect::new(30.0, y0, 45.0, y1);
            let unlimited = |_: usize| true;
            for (reserving, outline) in [(false, clip_outline(&group)), (true, crate::clip::clip_outline_reserving(&group, Some(&unlimited)))] {
                let region = outline.expect("the united art clips").0.bounding_box();
                assert!(near_rect(region, expected), "{case}, nested {nested}, reserving {reserving}: {region:?}, expected {expected:?}");
            }
            // The group as the clipping path in a repeat, as an export writes its copies.
            let clips = clips_in([&crate::expand_live_deep(None, &single_repeat(group.clone()))]);
            let [clip] = clips.as_slice() else { panic!("{case}, nested {nested}: one clip group") };
            let region = clip_outline(clip).expect("the united art clips in an export").0.bounding_box();
            assert!(near_rect(region, expected), "{case}, nested {nested}, exported: {region:?}, expected {expected:?}");
        }
    }
}

#[test]
fn hidden_live_members_a_pathfinder_keeps_count_in_the_reserved_bounds() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec};

    let rect = |id, x| {
        let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), black))
    };
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
    let mut hidden = Node::new(NodeId(3), NodeKind::Blend { children: vec![rect(1, 80.0), rect(2, 90.0)], spec });
    hidden.visible = false;
    // 200 rectangles over each other have 19,900 overlapping pairs.
    let past = 200_usize;
    assert!(past * (past - 1) / 2 > crate::group::PATHFINDER_MAX_OVERLAPS);
    for (effect, copies) in [("pathfinder.add", past), (crate::trap::TRAP, 1)] {
        let mut members: Vec<Arc<Node>> = (0..copies).map(|i| rect(100 + i as u64, 0.0)).collect();
        members.push(Arc::new(hidden.clone()));
        let mut combined = Node::group(NodeId(4), members);
        combined.appearance.effects.push(fx(effect, json!({})));
        let mut group = Node::group(NodeId(5), vec![Arc::new(combined)]);
        group.appearance.effects.push(fx("distort.transform", json!({"scaleH": 50})));
        let unlimited = |_: usize| true;
        let drawn = clip_outline(&group).expect("the rectangles clip").0.bounding_box();
        let reserved = crate::clip::clip_outline_reserving(&group, Some(&unlimited)).expect("the rectangles clip").0.bounding_box();
        assert!(near_rect(reserved, drawn), "{effect}: {reserved:?}, drawn {drawn:?}");
    }
}

/// With its live art charged, as a linked opacity mask projected for print has it, a clipping repeat
/// takes a placed document by its frame, also in an envelope and when the file cannot be read.
#[test]
fn a_placed_document_clips_by_its_frame_in_the_reserved_region() {
    use vectorcraft_doc::{RepeatKind, RepeatSpec};

    let placed = Node::new(
        NodeId(3),
        NodeKind::PlacedDocument(Box::new(vectorcraft_doc::PlacedDocument {
            link: vectorcraft_doc::LinkInfo::new("/art/unread-in-a-reserved-clip.vectorcraft"),
            key: "unread-in-a-reserved-clip".into(),
            bounding: false,
            page_box: Default::default(),
            width: 40.0,
            height: 20.0,
            xf: craft_geom::Affine::IDENTITY,
            placement: Default::default(),
        })),
    );
    let mut envelope = arched_square(4, Appearance::default());
    *envelope.children_mut().unwrap() = vec![Arc::new(placed.clone())];
    for (what, member) in [("placed", placed), ("in an envelope", distorting_appearance(envelope, false))] {
        let rect = Node::path(NodeId(2), shapes::rectangle(Rect::new(100.0, 0.0, 110.0, 10.0)), Appearance::default());
        let mut group = Node::group(NodeId(5), vec![Arc::new(member), Arc::new(rect)]);
        group.appearance.effects.push(fx("distort.transform", json!({"moveH": 30})));
        let mut spec = RepeatSpec::grid(vec![Arc::new(group)], 20.0, 20.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut spec.kind else { panic!("a grid") };
        (*rows, *cols) = (1, 1);
        let clip = Node::new(NodeId(6), NodeKind::Repeat(spec));
        let unlimited = |_: usize| true;
        let drawn = clip_outline(&clip).expect("the frame and the rectangle clip").0;
        let reserved = crate::clip::clip_outline_reserving(&clip, Some(&unlimited)).expect("the frame and the rectangle clip").0;
        let b = drawn.bounding_box();
        assert!(b.x0 < 40.0 && (b.x1 - 140.0).abs() < 0.5, "{what}: the frame and the rectangle move: {b:?}");
        assert!(near_rect(reserved.bounding_box(), b), "{what}: {:?}, drawn {b:?}", reserved.bounding_box());
        assert!((reserved.area().abs() - drawn.area().abs()).abs() < 0.5, "{what}: {} and {}", reserved.area(), drawn.area());
    }
}

/// An Outline Stroke effect without a width takes the 2 pt width of the characters' strokes where the
/// type is in a clipping envelope too.
#[test]
fn outline_stroke_on_type_in_a_clipping_envelope_takes_its_stroke_width() {
    let region = |params: Value| {
        let mut text = painted_type(3, true, true);
        text.appearance.effects.push(fx("path.outlineStroke", params));
        let mut envelope = arched_square(4, Appearance::default());
        *envelope.children_mut().unwrap() = vec![Arc::new(text)];
        extent(&envelope)
    };
    let own = region(json!({}));
    assert_extent(own, region(json!({"width": 2})), "the width of the strokes");
    assert!(own.1 > region(json!({"width": 1})).1 + 10.0, "wider than strokes of 1 pt: {own:?}");
}

/// The shapes that a Shaper group keeps take no part in its Pathfinder effect, so the art they
/// generate is not charged.
#[test]
fn a_pathfinder_effect_does_not_charge_the_shapes_a_shaper_group_keeps() {
    let square = || Arc::new(Node::path(NodeId(2), shapes::rectangle(Rect::new(50.0, 50.0, 150.0, 150.0)), Appearance::default_art()));
    let mut spec = vectorcraft_doc::RepeatSpec::grid(vec![square()], 120.0, 120.0);
    let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut spec.kind else { panic!("a grid") };
    (*rows, *cols) = (20, 20);
    let kept = Node::group(NodeId(4), vec![Arc::new(Node::new(NodeId(3), NodeKind::Repeat(spec)))]);
    let charge = |shaper: bool, nested: bool| {
        let mut group = Node::group(NodeId(5), vec![Arc::new(kept.clone()), square()]);
        group.extras_mut().shaper = shaper.then(Box::default);
        if nested {
            group = Node::group(NodeId(6), vec![Arc::new(group)]);
        }
        group.appearance.effects.push(fx("pathfinder.add", json!({})));
        let charged = std::cell::Cell::new(0_usize);
        let reserve = |nodes: usize| {
            charged.set(charged.get() + nodes);
            true
        };
        assert!(crate::clip::clip_outline_reserving(&group, Some(&reserve)).is_some());
        charged.get()
    };
    for nested in [false, true] {
        assert!(charge(false, nested) >= 400, "nested {nested}: the copies in another group");
        assert!(charge(true, nested) < 400, "nested {nested}: the copies in the shapes that are kept");
    }
}

/// A placed document takes part in a Pathfinder effect as its frame, so its art is not charged.
#[test]
fn a_pathfinder_effect_charges_a_placed_document_as_its_frame() {
    let placed = vectorcraft_doc::PlacedDocument {
        link: vectorcraft_doc::LinkInfo::new("/art/charged-as-a-frame.vectorcraft"),
        key: "charged-as-a-frame".into(),
        bounding: false,
        page_box: Default::default(),
        width: 40.0,
        height: 20.0,
        xf: craft_geom::Affine::IDENTITY,
        placement: Default::default(),
    };
    let square = |id| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()));
    let art = Node::group(NodeId(0), (1..=300).map(square).collect());
    vectorcraft_doc::placed_document::prime(&placed, Default::default(), (Document::new(40.0, 20.0), art, Rect::new(0.0, 0.0, 40.0, 20.0)));
    let mut group = Node::group(NodeId(302), vec![Arc::new(Node::new(NodeId(301), NodeKind::PlacedDocument(Box::new(placed)))), square(303)]);
    group.appearance.effects.push(fx("pathfinder.add", json!({})));
    let charged = std::cell::Cell::new(0_usize);
    let reserve = |nodes: usize| {
        charged.set(charged.get() + nodes);
        true
    };
    let region = crate::clip::clip_outline_reserving(&group, Some(&reserve)).expect("the frame clips").0.bounding_box();
    assert!(near_rect(region, Rect::new(0.0, 0.0, 40.0, 20.0)), "{region:?}");
    assert!(charged.get() < 300, "the art of the file: {}", charged.get());
}

/// The patches of a gradient mesh whose effect applies before an envelope bends it are charged too.
#[test]
fn a_mesh_baked_before_its_clipping_envelope_is_charged() {
    use vectorcraft_doc::live::{GradientMesh, MeshAppearance};

    let square = shapes::rectangle(Rect::new(50.0, 50.0, 150.0, 150.0));
    let mut mesh = GradientMesh::for_path(&square, 1, 1, Color::BLACK, MeshAppearance::Flat, 0.0).unwrap();
    mesh.points[0].color = Color::rgb(1.0, 1.0, 1.0);
    let mut mesh = Node::new(NodeId(3), NodeKind::Mesh(mesh));
    mesh.appearance.effects.push(fx("path.offsetPath", json!({"offset": 10})));
    let mut envelope = arched_square(4, Appearance::default());
    *envelope.children_mut().unwrap() = vec![Arc::new(mesh.clone())];
    let charge = |clip: &Node| {
        let charged = std::cell::Cell::new(0_usize);
        let reserve = |nodes: usize| {
            charged.set(charged.get() + nodes);
            true
        };
        assert!(crate::clip::clip_outline_reserving(clip, Some(&reserve)).is_some());
        charged.get()
    };
    let (alone, bent) = (charge(&mesh), charge(&envelope));
    assert!(alone > 8, "the patches of the mesh: {alone}");
    assert!(bent >= alone, "{bent} in the envelope and {alone} on its own");
}

/// A clipping path of members that do not overlap once the effect in its envelope has moved the bent
/// shape hides the art in an export too.
#[test]
fn a_clip_without_a_region_hides_its_art_in_an_export() {
    let mut appearance = Appearance::default();
    appearance.effects.push(fx("distort.transform", json!({"moveH": 200})));
    let envelope = distorting_appearance(arched_square(10, appearance), false);
    let square = Node::path(NodeId(12), shapes::rectangle(Rect::new(50.0, 50.0, 150.0, 150.0)), Appearance::default());
    let mut clip = Node::group(NodeId(13), vec![Arc::new(envelope), Arc::new(square)]);
    clip.extras_mut().clip_intersect = true;
    assert!(clip_outline(&clip).is_none(), "the members do not overlap");
    let hiding = crate::clip::clip_for_bake(&clip).expect("the export keeps the empty region");
    let [guide] = hiding.children().unwrap().as_slice() else { panic!("a guide: {hiding:?}") };
    assert!(matches!(guide.kind, NodeKind::Path { guide: true, .. }));
    assert!(clip_outline(&clip_as_exported(&clip)).is_none());
}

/// Two members of a clipping path that cross too often to combine clip by the first one, so the clipped
/// art stays shown, and an edit that requires whole effects stops. With a third member that leaves
/// little of the second, the region is what all three cover.
#[test]
fn a_clip_by_members_too_complex_to_combine_keeps_a_region() {
    // 1,100 bars across and 1,100 down: 4,840,000 pairs of their edges cross.
    let bars = |across: bool| {
        let bar = |i: u32| {
            let at = f64::from(i) * 0.5;
            shapes::rectangle(if across { Rect::new(0.0, at, 550.0, at + 0.25) } else { Rect::new(at, 0.0, at + 0.25, 550.0) }).subpaths
        };
        PathData::new((0..1100).flat_map(bar).collect())
    };
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
    let member = |id, path| Arc::new(Node::path(NodeId(id), path, Appearance::default()));
    let mut clip = Node::group(NodeId(9), vec![member(1, bars(true)), member(2, bars(false))]);
    clip.extras_mut().clip_intersect = true;
    let area = |region: Option<(craft_geom::BezPath, craft_geom::FillRule)>| {
        let (region, rule) = region.unwrap();
        craft_pathops::try_area(&PathData::from_bezpath(&region), rule).unwrap()
    };
    let across = area(clip_outline(&clip));
    assert!((across - 1100.0 * 550.0 * 0.25).abs() < 1.0, "{across}");
    assert_eq!(crate::try_whole_effects(|| clip_outline(&clip).is_some()), Err(crate::IncompleteEffect));
    assert_eq!(crate::try_whole_effects(|| crate::clips_partly(&clip)), Ok(true));

    // In a group that clips by the union of its members, the overlap is combined for its own effect.
    let mut inner = clip.clone();
    inner.appearance.effects.push(fx("distort.transform", json!({"moveH": 30})));
    let around = Node::group(NodeId(10), vec![Arc::new(inner)]);
    assert!(!around.clips_by_overlap());
    assert!(crate::clips_partly(&around));

    // 40 bars of each kind are in the square.
    clip.children_mut().unwrap().push(member(3, square));
    assert!(!crate::clips_partly(&clip));
    let crossings = area(crate::try_whole_effects(|| clip_outline(&clip)).unwrap());
    assert!((crossings - 40.0 * 40.0 * 0.25 * 0.25).abs() < 0.1, "{crossings}");
}

/// Asserts that a Transform effect on the clip group of `clip`, on a group around it or on a group
/// around a repeat of it moves the region of `clip`, on the canvas and in a direct export.
fn assert_region_moves_with_the_groups_around_it(clip: &Node, what: &str) {
    let moved = fx("distort.transform", json!({"moveH": 30}));
    let mut expected = crate::reshape::clip_region_path(clip).unwrap();
    expected.appearance.effects.push(moved.clone());
    let held = clip_group(22, Node::group(NodeId(23), vec![Arc::new(clip.clone())]));
    let around = |n: Node| Node::group(NodeId(24), vec![Arc::new(n)]);
    for mut outer in [clip_group(22, clip.clone()), held, around(clip_group(22, clip.clone())), around(single_repeat(clip.clone()))] {
        outer.appearance.effects.push(moved.clone());
        let canvas = crate::evaluate_container(None, &outer).unwrap();
        assert_same_region(&clips_in([&canvas])[0], &expected, what);
        let mut d = Document::new(400.0, 400.0);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, outer).unwrap();
        assert_same_region(&baked_clip(&d), &expected, what);
    }
}

#[test]
fn an_envelopes_own_effect_reshapes_its_region_before_the_effects_around_it() {
    let offset = || fx("path.offsetPath", json!({"offset": 10}));
    for on in [true, false] {
        let what = if on { "Distort Appearance on" } else { "Distort Appearance off" };
        let mut clip = distorting_appearance(arched_square(10, Appearance::basic(Paint::None, Paint::None, 0.0)), on);
        let mut late = crate::reshape::clip_region_path(&clip).unwrap();
        late.appearance.effects.push(offset());
        clip.appearance.effects.push(offset());
        assert_same_region(&clip, &late, what);
        assert_same_region(&clip_as_exported(&clip), &late, what);
        assert_region_moves_with_the_groups_around_it(&clip, what);
        for live in repeat_and_blend(&clip) {
            let canvas = clips_in(&crate::expand_live(None, &live));
            let exported = clips_in([&crate::expand_live_deep(None, &live)]);
            assert!(canvas.len() > 1);
            assert_eq!(canvas.len(), exported.len());
            for (live, written) in canvas.iter().zip(&exported) {
                assert_same_region(live, written, what);
            }
        }
    }
}

#[test]
fn effects_on_the_fill_of_type_in_a_clipping_envelope_leave_its_region_as_it_is() {
    vectorcraft_text::register_envelope_ink();
    let clip = |effects: Vec<Effect>| {
        let mut text = painted_type(11, false, false);
        text.appearance = Appearance::basic(blue(), Paint::None, 0.0).into();
        text.appearance.items.iter_mut().filter(|i| i.is_fill()).for_each(|i| i.effects_mut().extend(effects.iter().cloned()));
        let mut envelope = arched_square(10, Appearance::default());
        *envelope.children_mut().unwrap() = vec![Arc::new(text)];
        envelope
    };
    let (plain, offset) = (clip(vec![]), clip(vec![fx("path.offsetPath", json!({"offset": 2}))]));
    let what = "type in an envelope";
    assert_same_region(&offset, &plain, what);
    assert_same_region(&clip_as_exported(&offset), &plain, what);
    assert_region_moves_with_the_groups_around_it(&offset, what);
}

#[test]
fn an_envelope_clip_in_a_repeat_keeps_its_region_under_a_group_effect() {
    let mut appearance = Appearance::basic(Paint::None, Paint::None, 0.0);
    appearance.effects.push(fx("path.offsetPath", json!({"offset": 10})));
    let envelope = arched_square(10, appearance);
    let moved = fx("distort.transform", json!({"moveH": 30}));
    let mut expected = crate::reshape::clip_region_path(&envelope).unwrap();
    expected.appearance.effects.push(moved.clone());

    let mut outer = Node::group(NodeId(22), vec![Arc::new(single_repeat(envelope))]);
    outer.appearance.effects.push(moved);
    let mut d = Document::new(400.0, 400.0);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, outer).unwrap();
    assert_same_region(&baked_clip(&d), &expected, "the envelope's region moves with the enclosing group");
}

#[test]
fn an_envelope_clip_keeps_its_region_where_other_type_stays_type() {
    use vectorcraft_doc::text::{CharStyle, TextObject};
    if vectorcraft_text::CRAFT_FONTS.is_empty() {
        eprintln!("skipped: built without craft-fonts (set CRAFT_FONTS_DIR to a craft-fonts checkout to run it)");
        return;
    }
    let mut appearance = Appearance::basic(Paint::None, Paint::None, 0.0);
    appearance.effects.push(fx("path.offsetPath", json!({"offset": 10})));
    let envelope = arched_square(10, appearance);
    let moved = fx("distort.transform", json!({"moveH": 30}));
    let mut expected = crate::reshape::clip_region_path(&envelope).unwrap();
    expected.appearance.effects.push(moved.clone());
    let style = CharStyle { size: 40.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let text = Node::new(NodeId(5), NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(5.0, 60.0), "IIII", style))));
    let mut outer = Node::group(NodeId(1), vec![Arc::new(clip_group(2, envelope)), Arc::new(text)]);
    outer.appearance.effects.push(moved);
    let mut d = Document::new(400.0, 400.0);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, outer).unwrap();
    let baked = bake_document(&d).unwrap();
    let mut kept = false;
    for layer in &baked.layers {
        layer.walk(&mut |n| kept |= matches!(n.kind, NodeKind::Text(_)));
    }
    assert!(kept, "the other type stays type");
    let clips = clips_in(baked.layers.iter().map(Arc::as_ref));
    assert_eq!(clips.len(), 1);
    assert_same_region(&clips[0], &expected, "the envelope's region moves with the group");
}

#[test]
fn geometry_effects_in_a_blend_or_a_distorted_repeater_reshape_the_region_it_clips_to() {
    use vectorcraft_doc::repeater::BoundaryDistortion;
    use vectorcraft_doc::{BlendSpacing, BlendSpec, RepeatKind, RepeatSpec};
    let moved = |h: f64| fx("distort.transform", json!({"moveH": h}));

    // Keys with the same effect, and keys whose effects differ: the canvas applies them to the steps.
    for (first, last) in [(60.0, 60.0), (60.0, 200.0)] {
        let key = |id, h| Arc::new(clipping_path(id, vec![moved(h)]));
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
        let blend = Node::new(NodeId(1), NodeKind::Blend { children: vec![key(2, first), key(3, last)], spec });
        let b = bounds(&blend);
        assert!((b.x1 - last - 150.0).abs() < 1e-6 && (b.y0 - 50.0).abs() < 1e-6 && (b.y1 - 150.0).abs() < 1e-6, "{b:?}");
        assert_same_region(&blend, &clip_as_exported(&blend), "blend");
    }

    let repeater = |distorted: bool| {
        let square = |id, side| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, side, side)), Appearance::default_art());
        let mut spec = RepeatSpec::repeater(vec![Arc::new(square(2, 10.0))], Arc::new(square(3, 100.0)));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.distorted = distorted;
        // Without Distorted, stored distortion has an outline, which the copies fill.
        grid.boundary_distortion = distorted.then(|| Box::new(BoundaryDistortion { outline: None, effects: vec![moved(20.0)] }));
        Node::new(NodeId(1), NodeKind::Repeat(spec))
    };
    let (plain, b) = (bounds(&repeater(false)), bounds(&repeater(true)));
    assert!((b.x0 - plain.x0 - 20.0).abs() < 1e-6 && (b.x1 - plain.x1 - 20.0).abs() < 1e-6, "{b:?} from {plain:?}");
    assert_same_region(&repeater(true), &clip_as_exported(&repeater(true)), "distorted Repeater");
}

#[test]
fn only_visible_geometry_effects_in_an_envelope_reshape_its_region() {
    let with = |effect: Option<Effect>| {
        let mut appearance = Appearance::basic(Paint::None, Paint::None, 0.0);
        appearance.effects.extend(effect);
        arched_square(10, appearance)
    };
    let offset = fx("path.offsetPath", json!({"offset": 10}));
    let off = Effect { visible: false, ..offset.clone() };
    for effect in [None, Some(off), Some(fx("blur.gaussian", json!({"radius": 5})))] {
        assert!(crate::reshaped_clip_outline(&with(effect)).is_none());
    }
    assert!(crate::reshaped_clip_outline(&with(Some(offset))).is_some());
}

#[test]
fn an_envelope_clipping_in_a_repeat_or_blend_applies_effects_and_keeps_its_pattern_fill() {
    use vectorcraft_doc::{PatternDef, pattern::pattern_paint};
    let offset_path = || fx("path.offsetPath", json!({"offset": 10}));
    // `marked`: the contents are a path that Make Clipping Mask marked as a clipping path.
    let exported = |marked: bool, effects: Vec<Effect>| {
        let mut appearance = Appearance::basic(Paint::None, Paint::None, 0.0);
        appearance.effects = effects;
        let mut envelope = arched_square(10, appearance);
        for shape in envelope.children_mut().unwrap() {
            Arc::make_mut(shape).set_clipping_path(marked);
        }
        repeat_and_blend(&envelope).map(|live| clips_in([&crate::expand_live_deep(None, &live)]))
    };
    let region = |clip: &Node| clip_outline(clip).expect("an unpainted clipping path clips");
    for marked in [false, true] {
        for (plain, offset) in exported(marked, vec![]).iter().zip(&exported(marked, vec![offset_path()])) {
            assert!(plain.len() > 1 && plain.len() == offset.len());
            for (plain, offset) in plain.iter().zip(offset) {
                assert_ne!(region(offset), region(plain), "Offset Path reshapes the region, marked {marked}");
                // The effect on the shape the envelope has already bent.
                let mut late = Node::clone(plain);
                for shape in late.children_mut().unwrap() {
                    Arc::make_mut(shape).appearance.effects.push(offset_path());
                }
                assert_ne!(region(&late), region(plain));
                assert_ne!(region(offset), region(&late), "Offset Path applies before the envelope bends the contents, marked {marked}");
            }
        }
    }

    let mut doc = Document::new(400.0, 400.0);
    let tile =
        Node::path(NodeId(90), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    doc.patterns.push(PatternDef::new("Tiles", vec![Arc::new(tile)]));
    for live in repeat_and_blend(&arched_square(10, Appearance::basic(pattern_paint("Tiles"), Paint::None, 0.0))) {
        let clips = clips_in([&crate::expand_live_deep(Some(&doc), &live)]);
        assert!(clips.len() > 1);
        for clip in clips {
            let [shape] = clip.children().unwrap().as_slice() else { panic!("not one shape: {clip:?}") };
            assert!(matches!(shape.appearance.fill_paint(), Paint::Pattern { .. }), "the pattern fill stays paint: {shape:?}");
        }
    }
}

#[test]
fn clipping_type_keeps_its_effect_where_other_type_stays_type() {
    // Type moved 30 pt right by its Transform clips a red square, beside other type, in a group
    // that a Transform moves 10 pt down: the export keeps the other type as type and outlines the
    // clipping type, which still clips where the canvas clips.
    let clipped = clip_group(2, text(3, vec![fx("distort.transform", json!({"moveH": 30}))]));
    let mut outer = Node::group(NodeId(1), vec![Arc::new(clipped), Arc::new(text(5, vec![]))]);
    outer.appearance.effects.push(fx("distort.transform", json!({"moveV": 10})));
    fn clip_of(n: &Node) -> Option<Rect> {
        match &n.kind {
            NodeKind::Group { children, clip: true } => Some(clip_outline(children.first()?)?.0.bounding_box()),
            _ => n.children()?.iter().find_map(|c| clip_of(c)),
        }
    }
    if vectorcraft_text::CRAFT_FONTS.is_empty() {
        eprintln!("skipped: built without craft-fonts (set CRAFT_FONTS_DIR to a craft-fonts checkout to run it)");
        return;
    }
    let plain = clip_outline(&text(3, vec![])).unwrap().0.bounding_box();
    let canvas = clip_of(&crate::evaluate_container(None, &outer).unwrap()).unwrap();
    let mut d = Document::new(400.0, 400.0);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, outer).unwrap();
    let baked = bake_document(&d).unwrap();
    let mut exported = None;
    for l in &baked.layers {
        exported = exported.or_else(|| clip_of(l));
    }
    let exported = exported.unwrap();
    assert!((canvas.x0 - plain.x0 - 30.0).abs() < 0.5 && (canvas.y0 - plain.y0 - 10.0).abs() < 0.5, "{canvas:?} from {plain:?}");
    assert!((exported.x0 - canvas.x0).abs() < 0.5 && (exported.y0 - canvas.y0).abs() < 0.5, "exported {exported:?}, canvas {canvas:?}");
    // The outlined clipping type keeps its black fill, which paints behind the clipped art.
    let outlined = crate::reshape::clipping_text_outline(&text(3, vec![fx("distort.transform", json!({"moveH": 30}))])).unwrap();
    fn fills(n: &Node) -> usize {
        n.appearance.items.iter().filter(|i| matches!(i, vectorcraft_doc::AppearanceItem::Fill(f) if f.paint != Paint::None)).count()
            + n.children().into_iter().flatten().map(|c| fills(c)).sum::<usize>()
    }
    assert!(fills(&outlined) > 0, "{outlined:?}");
}

/// The crop marks that the copies of clipping type carry clip nothing.
#[test]
fn the_crop_marks_on_copies_of_clipping_type_clip_nothing() {
    if vectorcraft_text::CRAFT_FONTS.is_empty() {
        eprintln!("skipped: built without craft-fonts (set CRAFT_FONTS_DIR to a craft-fonts checkout to run it)");
        return;
    }
    let copies = |marks: bool| {
        let effects = marks.then(|| fx(crate::CROP_MARKS, json!({}))).into_iter().chain([fx("distort.transform", json!({"moveH": 80, "copies": 1}))]);
        crate::clip::with_clip_effects_applied(&text(3, effects.collect())).unwrap()
    };
    let (plain, marked) = (copies(false), copies(true));
    let mut names = vec![];
    marked.walk(&mut |n| names.extend(n.name.clone()));
    assert!(!names.iter().any(|n| n == vectorcraft_doc::marks::TrimMarks::GROUP_NAME), "{names:?}");
    assert_eq!(marked.geometric_bounds(), plain.geometric_bounds());
}

#[test]
fn a_painted_clipping_paths_gradient_follows_its_effect() {
    // A clipping path filled with a gradient placed across it, moved 60 pt right by its Transform
    // effect, in a clip group with an effect of its own: the gradient moves with the path.
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let geom = GradientGeom { start: (50.0, 100.0).into(), end: (150.0, 100.0).into(), aspect: 1.0, focal: None };
    let placed = Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..GradientPaint::new(Gradient::new(GradientKind::Linear, stops)) }));
    let mut clip = clipping_path(2, vec![fx("distort.transform", json!({"moveH": 60}))]);
    clip.appearance = Appearance { effects: clip.appearance.effects.clone(), ..Appearance::basic(placed, Paint::None, 0.0) }.into();
    let mut group = clip_group(1, clip);
    group.appearance.effects.push(fx("path.offsetPath", json!({"offset": 0})));
    let evaluated = crate::evaluate_container(None, &group).unwrap();
    let NodeKind::Group { children, clip: true } = &evaluated.kind else { panic!("not a clip group") };
    let Paint::Gradient(g) = children[0].appearance.fill_paint() else { panic!("no gradient") };
    let start = g.geom.unwrap().start;
    assert!((start.x - 110.0).abs() < 1e-6, "the gradient starts at the moved path's left edge: {start:?}");
}

#[test]
fn a_nested_clip_groups_hidden_clipping_path_keeps_its_effect() {
    // A clip group used as a clipping path clips by its clipping path whether it is shown or not.
    let mut d = Document::new(400.0, 400.0);
    let layer = d.layers[0].id;
    let mut hidden = clipping_path(4, vec![fx("distort.transform", json!({"moveH": -30}))]);
    hidden.visible = false;
    let outer = clip_group(1, clip_group(3, hidden));
    d.insert(Some(layer), 0, outer.clone()).unwrap();
    let NodeKind::Group { children, .. } = &outer.kind else { panic!("not a group") };
    let b = bounds(&children[0]);
    assert!((b.x0 - 20.0).abs() < 1e-6 && (b.x1 - 120.0).abs() < 1e-6, "{b:?}");
    assert_eq!(clip_outline(&children[0]), clip_outline(&baked_clip(&d)), "the canvas clips by the outline the export writes");
}

#[test]
fn a_fills_geometry_effect_shapes_the_clip_as_an_export_does() {
    // The clipping path's fill has a Transform effect moving it 60 pt right; the path has none.
    let mut d = Document::new(400.0, 400.0);
    let layer = d.layers[0].id;
    let mut clip = clipping_path(2, vec![]);
    clip.appearance = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 0.0)), Paint::None, 0.0).into();
    for item in &mut clip.appearance.items {
        if let vectorcraft_doc::AppearanceItem::Fill(f) = item {
            f.effects.push(fx("distort.transform", json!({"moveH": 60})));
        }
    }
    let group = clip_group(1, clip);
    d.insert(Some(layer), 0, group.clone()).unwrap();
    let NodeKind::Group { children, .. } = &group.kind else { panic!("not a group") };
    let live = clip_outline(&children[0]).unwrap();
    let exported = clip_outline(&baked_clip(&d)).unwrap();
    assert_eq!(live.0.bounding_box(), exported.0.bounding_box(), "the canvas clips by the outline the export writes");
    assert!((live.0.bounding_box().x1 - 210.0).abs() < 1e-6, "the moved fill reaches 210: {:?}", live.0.bounding_box());
    // A path of a compound clipping path with a fill effect of its own stays part of the region.
    let mut member = clipping_path(4, vec![]);
    member.appearance = children[0].appearance.clone();
    let other = Node::path(NodeId(5), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default());
    let compound =
        Node::new(NodeId(3), NodeKind::Compound { children: vec![Arc::new(member), Arc::new(other)], rule: craft_geom::FillRule::NonZero });
    assert_eq!(bounds(&compound), Rect::new(0.0, 0.0, 150.0, 150.0));
}

#[test]
fn a_fills_geometry_effect_shapes_the_clip_before_the_effects_around_it() {
    // Offset Path 10 on the fill of an unpainted clipping path, in a group that its Transform
    // scales to 50 %: the region is the grown square at half size, 60 pt across, as it is when the
    // clipping path is the member of a group that clips by its members.
    let clip_with = |fill: Paint| {
        let mut clip = clipping_path(3, vec![]);
        clip.appearance = Appearance::basic(fill, Paint::None, 0.0).into();
        for item in &mut clip.appearance.items {
            if let vectorcraft_doc::AppearanceItem::Fill(f) = item {
                f.effects.push(fx("path.offsetPath", json!({"offset": 10})));
            }
        }
        clip
    };
    let scaled = |clip: Node| {
        let mut outer = Node::group(NodeId(1), vec![Arc::new(clip_group(2, clip))]);
        outer.appearance.effects.push(fx("distort.transform", json!({"scaleH": 50, "scaleV": 50})));
        outer
    };
    fn first_clip(n: &Node) -> Option<Arc<Node>> {
        match &n.kind {
            NodeKind::Group { clip: true, .. } => n.clipping_path().cloned(),
            _ => n.children()?.iter().find_map(|c| first_clip(c)),
        }
    }
    let clip_of = |n: &Node| clip_outline(&first_clip(n).unwrap()).unwrap().0.bounding_box();
    let close = |r: Rect| (r.width() - 60.0).abs() < 0.5 && (r.height() - 60.0).abs() < 0.5;
    let nested = clip_of(&crate::evaluate_container(None, &scaled(Node::group(NodeId(4), vec![Arc::new(clip_with(Paint::None))]))).unwrap());
    assert!(close(nested), "nested: {nested:?}");
    let outer = scaled(clip_with(Paint::None));
    let canvas = clip_of(&crate::evaluate_container(None, &outer).unwrap());
    assert!(close(canvas), "canvas: {canvas:?}");
    let mut d = Document::new(400.0, 400.0);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, outer).unwrap();
    let baked = bake_document(&d).unwrap();
    let exported = baked.layers.iter().find_map(|l| first_clip(l)).map(|c| clip_outline(&c).unwrap().0.bounding_box()).unwrap();
    assert!(close(exported), "exported: {exported:?}");
    // A clipping path that paints its fill clips alike and paints the fill it clips by.
    let painted = first_clip(&crate::evaluate_container(None, &scaled(clip_with(Paint::solid(Color::BLACK)))).unwrap()).unwrap();
    assert!(close(clip_outline(&painted).unwrap().0.bounding_box()), "painted: {painted:?}");
    let fill = painted.clip_paint().fill.unwrap();
    assert!(close(fill.geometric_bounds().unwrap()), "painted fill: {fill:?}");
}

#[test]
fn a_stroke_measured_warp_bends_the_clipping_path_and_its_fill_alike() {
    let mut clip = clipping_path(3, vec![fx("warp.arc", json!({"bend": 50, "version": 1, "strokeBounds": true}))]);
    clip.appearance.items = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 30.0).items;
    let fill = clip.clip_paint().fill.unwrap();
    assert!(!fill.appearance.has_drawn_stroke());
    let region = bounds(&clip);
    let painted = crate::bake::leaf_base(&fill).unwrap().0.bounds().unwrap();
    assert!(
        [region.x0 - painted.x0, region.y0 - painted.y0, region.x1 - painted.x1, region.y1 - painted.y1].iter().all(|d| d.abs() < 1e-6),
        "{region:?} {painted:?}"
    );
}

#[test]
fn a_painted_clipping_paths_fill_and_stroke_effects_apply_before_the_effects_around_it() {
    // A clipping path with a black fill grown by Offset Path 10 and a 2 pt blue stroke moved 30 pt
    // right by a Transform, in a group that its Transform scales to 50 %: the fill paints the grown
    // square at half size, 60 pt across, and the stroke the square at half size, 15 pt right of
    // it, on the canvas and in an export alike.
    let mut clip = clipping_path(3, vec![]);
    clip.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 2.0).into();
    for item in &mut clip.appearance.items {
        match item {
            vectorcraft_doc::AppearanceItem::Fill(f) => f.effects.push(fx("path.offsetPath", json!({"offset": 10}))),
            vectorcraft_doc::AppearanceItem::Stroke(s) => s.effects.push(fx("distort.transform", json!({"moveH": 30}))),
        }
    }
    let mut outer = Node::group(NodeId(1), vec![Arc::new(clip_group(2, clip.clone()))]);
    outer.appearance.effects.push(fx("distort.transform", json!({"scaleH": 50, "scaleV": 50})));
    fn first_clip(n: &Node) -> Option<Arc<Node>> {
        match &n.kind {
            NodeKind::Group { clip: true, .. } => n.clipping_path().cloned(),
            _ => n.children()?.iter().find_map(|c| first_clip(c)),
        }
    }
    let check = |what: &str, c: &Node| {
        let paint = c.clip_paint();
        let fill = paint.fill.as_ref().and_then(Node::geometric_bounds).unwrap();
        assert!((fill.width() - 60.0).abs() < 0.5 && (fill.height() - 60.0).abs() < 0.5, "{what} fill: {fill:?}");
        let stroke = paint.stroke.as_ref().and_then(Node::geometric_bounds).unwrap();
        assert!((stroke.width() - 50.0).abs() < 0.5 && (stroke.x0 - fill.x0 - 20.0).abs() < 0.5, "{what} stroke: {stroke:?} fill: {fill:?}");
    };
    let evaluated = crate::evaluate_container(None, &outer).unwrap();
    let canvas = first_clip(&evaluated).unwrap();
    check("canvas", &canvas);
    // The clip group's box takes in the stroke's width, as for a path that paints its stroke.
    let stroke = canvas.clip_paint().stroke.as_ref().and_then(Node::geometric_bounds).unwrap();
    let visual = evaluated.children().and_then(|ch| ch.first()).and_then(|g| g.visual_bounds()).unwrap();
    assert!(visual.x1 > stroke.x1 + 0.25, "{visual:?} {stroke:?}");
    let mut d = Document::new(400.0, 400.0);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, outer).unwrap();
    check("exported", &baked_clip(&d));
    // Without effects around it, the export paints the fill and the stroke as the canvas does.
    let mut d = Document::new(400.0, 400.0);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, clip_group(2, clip.clone())).unwrap();
    let paint = baked_clip(&d).clip_paint();
    let fill = paint.fill.as_ref().and_then(Node::geometric_bounds);
    let stroke = paint.stroke.as_ref().and_then(Node::geometric_bounds);
    assert_eq!(fill.map(|f| f.width()), Some(120.0), "{paint:?}");
    assert_eq!(stroke.map(|s| s.x0), Some(80.0), "{paint:?}");
    // A piece that an effect around it splits into several paths (a compound path), or puts in a
    // group with its copies, still paints.
    let NodeKind::Group { children, .. } = &canvas.kind else { panic!("not the pieces: {canvas:?}") };
    let mut split = canvas.as_ref().clone();
    let mut compound = children[0].as_ref().clone();
    compound.kind = NodeKind::Compound { children: vec![children[0].clone(), children[0].clone()], rule: craft_geom::FillRule::NonZero };
    let copies = Node::group(NodeId(9), vec![children[1].clone(), children[1].clone()]);
    if let Some(ch) = split.children_mut() {
        ch[0] = Arc::new(compound);
        ch[1] = Arc::new(copies);
    }
    let paint = split.clip_paint();
    assert!(paint.fill.is_some() && paint.stroke.is_some(), "{split:?}");
    let stroke = paint.stroke.unwrap();
    assert_eq!(stroke.children().map(|ch| ch.len()), Some(1), "only the stroke's group: {stroke:?}");
}

/// The weights of the strokes in `n`, at every depth.
fn stroke_widths(n: &Node) -> Vec<f64> {
    let own = n.appearance.items.iter().filter_map(|i| match i {
        vectorcraft_doc::AppearanceItem::Stroke(s) => Some(s.width),
        vectorcraft_doc::AppearanceItem::Fill(_) => None,
    });
    own.chain(n.children().into_iter().flatten().flat_map(|c| stroke_widths(c))).collect()
}

fn same_box(a: Rect, b: Rect) -> bool {
    [(a.x0, b.x0), (a.y0, b.y0), (a.x1, b.x1), (a.y1, b.y1)].iter().all(|(a, b)| (a - b).abs() < 1e-6)
}

/// The same 100 pt square at (50, 50) as a clipping path and as an unmarked compound path, with a
/// black fill and a blue 2 pt stroke.
fn painted_clips() -> [(&'static str, Node); 2] {
    let square = Node::path(NodeId(4), shapes::rectangle(Rect::new(50.0, 50.0, 150.0, 150.0)), Appearance::default());
    let compound = Node::new(NodeId(3), NodeKind::Compound { children: vec![Arc::new(square)], rule: craft_geom::FillRule::NonZero });
    [("path", clipping_path(3, vec![])), ("compound path", compound)].map(|(what, mut n)| {
        n.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 2.0).into();
        (what, n)
    })
}

/// A Transform effect with Scale Strokes & Effects on scales the stroke a clipping path paints, on
/// the canvas and in an export alike, whether the path or its stroke has the effect.
#[test]
fn a_clipping_paths_stroke_scales_alike_on_the_canvas_and_in_an_export() {
    let scale = || fx("distort.transform", json!({"scaleH": 200, "scaleV": 200, "strokes": true}));
    for (what, clip) in painted_clips() {
        for own in [true, false] {
            let mut clip = clip.clone();
            if own {
                clip.appearance.effects.push(scale());
            } else {
                clip.appearance.stroke_mut().unwrap().effects.push(scale());
            }
            let canvas = crate::reshape(None, &clip.clip_paint().stroke.unwrap(), None);
            let canvas = canvas.unwrap_or_else(|| panic!("{what}, own {own}: the canvas draws the stroke at its own weight"));
            let mut d = Document::new(400.0, 400.0);
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, clip_group(2, clip.clone())).unwrap();
            let baked = baked_clip(&d);
            if own {
                assert!(matches!(baked.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }), "{what}: one shape stays one path: {baked:?}");
            }
            let paint = baked.clip_paint();
            let exported = paint.stroke.unwrap();
            for (at, stroke) in [("canvas", &canvas), ("export", &exported)] {
                let widths = stroke_widths(stroke);
                assert!(!widths.is_empty() && widths.iter().all(|w| (w - 4.0).abs() < 1e-6), "{what}, own {own}, {at}: {widths:?}");
                let b = stroke.geometric_bounds().unwrap();
                assert!(b.x0.abs() < 1e-6 && (b.x1 - 200.0).abs() < 1e-6, "{what}, own {own}, {at}: {b:?}");
            }
            let fill = paint.fill.unwrap().geometric_bounds().unwrap();
            assert!((fill.width() - if own { 200.0 } else { 100.0 }).abs() < 1e-6, "{what}, own {own}: {fill:?}");
            let (canvas, exported) = (bounds(&clip), bounds(&baked));
            assert!(same_box(canvas, exported), "{what}, own {own}: the region: {canvas:?} {exported:?}");
            assert!(same_box(canvas, Rect::new(0.0, 0.0, 200.0, 200.0)), "{what}, own {own}: {canvas:?}");
        }
    }
}

/// Each copy that a clipping path's Transform effect makes has its own stroke weight, and the
/// region is that of every copy. The transparency stays on what the path paints.
#[test]
fn a_clipping_paths_copies_scale_their_strokes_alike_on_the_canvas_and_in_an_export() {
    for (what, mut clip) in painted_clips() {
        clip.opacity = 0.5;
        clip.appearance.effects.push(fx("distort.transform", json!({"scaleH": 200, "scaleV": 200, "moveH": 200, "copies": 1, "strokes": true})));
        let mut d = Document::new(400.0, 400.0);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, clip_group(2, clip.clone())).unwrap();
        let baked = baked_clip(&d);
        let canvas = crate::reshape(None, &clip.clip_paint().stroke.unwrap(), None);
        let canvas = canvas.unwrap_or_else(|| panic!("{what}: the canvas draws the copies at one weight"));
        let paint = baked.clip_paint();
        for (at, stroke) in [("canvas", &canvas), ("export", &paint.stroke.unwrap())] {
            let mut widths = stroke_widths(stroke);
            widths.sort_by(f64::total_cmp);
            assert_eq!(widths, [2.0, 4.0], "{what}, {at}");
        }
        assert!(paint.fill.is_some(), "{what}: the fill still paints");
        fn opacity(n: &Node) -> f64 {
            f64::from(n.opacity) * n.children().and_then(|ch| ch.first()).map_or(1.0, |c| opacity(c))
        }
        assert!((opacity(&baked) - 0.5).abs() < 1e-6, "{what}: the opacity applies once: {baked:?}");
        for b in [bounds(&clip), bounds(&baked)] {
            assert!(same_box(b, Rect::new(50.0, 0.0, 400.0, 200.0)), "{what}: the region of both copies: {b:?}");
        }
    }
}

/// The fill of a clipping path takes the path's 6 pt stroke for an Outline Stroke effect when a
/// Transform effect with Scale Strokes & Effects on copies it too, and its pieces hold no strokes.
#[test]
fn a_clipping_paths_copied_fill_covers_the_region_that_outline_stroke_gives() {
    for (what, mut clip) in painted_clips() {
        clip.appearance.stroke_mut().unwrap().width = 6.0;
        clip.appearance.effects.push(fx("path.outlineStroke", json!({})));
        clip.appearance.effects.push(fx("distort.transform", json!({"moveH": 200, "copies": 1, "strokes": true})));
        let region = bounds(&clip);
        assert!(near_rect(region, Rect::new(47.0, 47.0, 353.0, 153.0)), "{what}: {region:?}");
        let mut d = Document::new(400.0, 400.0);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, clip_group(2, clip.clone())).unwrap();
        let baked = baked_clip(&d);
        assert!(near_rect(bounds(&baked), region), "{what}: the exported region is {:?}, want {region:?}", bounds(&baked));
        let fill = baked.clip_paint().fill.unwrap();
        assert!(stroke_widths(&fill).is_empty(), "{what}: {fill:?}");
        let fill = fill.geometric_bounds().unwrap();
        assert!(near_rect(fill, region), "{what}: the fill covers {fill:?}, the region is {region:?}");
    }
}

/// The stroke that an Outline Stroke effect on a clipping path's fill takes adds no shape of its own
/// to the region of a scaled path: the gap between the fill's outline and an inset stroke stays out.
#[test]
fn the_stroke_that_a_clipping_paths_fill_outlines_adds_nothing_to_the_region() {
    for (what, mut clip) in painted_clips() {
        clip.appearance.effects.push(fx("distort.transform", json!({"scaleH": 200, "scaleV": 200, "strokes": true})));
        clip.appearance.fill_mut().unwrap().effects.push(fx("path.outlineStroke", json!({})));
        let stroke = clip.appearance.stroke_mut().unwrap();
        stroke.width = 6.0;
        stroke.effects.push(fx("path.offsetPath", json!({"offset": -20})));
        let (region, rule) = clip_outline(&clip).unwrap();
        let holds = |x: f64| {
            let winding = region.winding(craft_geom::Point::new(x, 100.0));
            if rule == craft_geom::FillRule::EvenOdd { winding % 2 != 0 } else { winding != 0 }
        };
        // The scaled square's left edge is at 0: the 12 pt outline is around it. Scale Strokes & Effects
        // doubles the inset as well, so the stroke's path starts at 40.
        for (x, inside) in [(-9.0, false), (-3.0, true), (3.0, true), (13.0, false), (37.0, false), (43.0, true), (100.0, true)] {
            assert_eq!(holds(x), inside, "{what}: at {x}");
        }
        let mut d = Document::new(400.0, 400.0);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, clip_group(2, clip)).unwrap();
        let stroke = baked_clip(&d).clip_paint().stroke.and_then(|n| n.geometric_bounds()).unwrap();
        assert!(same_box(stroke, Rect::new(40.0, 40.0, 160.0, 160.0)), "{what}: the exported stroke {stroke:?}");
    }
}

/// A stroke whose own Transform effect scales it follows the copies that the clipping path's
/// Transform effect makes to the same places on the canvas and in an export.
#[test]
fn a_strokes_scaling_transform_draws_a_clipping_paths_copies_in_one_place() {
    for (what, mut clip) in painted_clips() {
        clip.appearance.effects.push(fx("distort.transform", json!({"moveH": 200, "copies": 1})));
        let stroke = clip.appearance.stroke_mut().unwrap();
        stroke.opacity = 0.5;
        stroke.effects.push(fx("distort.transform", json!({"scaleH": 200, "scaleV": 200, "strokes": true})));
        let mut d = Document::new(400.0, 400.0);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, clip_group(2, clip.clone())).unwrap();
        let baked = baked_clip(&d);
        let canvas = crate::reshape(None, &clip.clip_paint().stroke.unwrap(), None).and_then(|n| n.geometric_bounds()).unwrap();
        let exported = baked.clip_paint().stroke.and_then(|n| n.geometric_bounds()).unwrap();
        assert!(same_box(canvas, exported), "{what}: {canvas:?} {exported:?}");
        let region = bounds(&clip);
        assert!(same_box(region, bounds(&baked)) && same_box(region, canvas), "{what}: the region {region:?}, the stroke {canvas:?}");
    }
}

/// An export draws the pieces that a live-effect plug-in paints on a clipping path when the canvas
/// does, which is when a Transform effect scales its strokes.
#[test]
fn an_export_draws_a_clipping_paths_plug_in_paints_as_the_canvas_does() {
    fn paints_green(n: &Node, green: &Paint) -> bool {
        n.appearance.items.iter().any(|i| matches!(i, vectorcraft_doc::AppearanceItem::Fill(f) if f.paint == *green))
            || n.children().into_iter().flatten().any(|c| paints_green(c, green))
    }
    let id = "test.effects.clip.painted";
    let green = Paint::solid(Color::rgb(0.0, 1.0, 0.0));
    let piece = shapes::rectangle(Rect::new(80.0, 80.0, 120.0, 120.0));
    super::painted::install_painting(id, &json!({"objects": [{"path": piece, "fills": [green.clone()]}]}));
    for strokes in [true, false] {
        let mut clip = clipping_path(3, vec![fx(&format!("plugin.{id}"), json!({}))]);
        clip.appearance.items = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 2.0).items;
        let scale = fx("distort.transform", json!({"scaleH": 200, "scaleV": 200, "strokes": strokes}));
        clip.appearance.stroke_mut().unwrap().effects.push(scale);
        let mut d = Document::new(400.0, 400.0);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, clip_group(2, clip.clone())).unwrap();
        let paint = clip.clip_paint();
        for (what, part) in [("fill", paint.fill), ("stroke", paint.stroke)] {
            assert_eq!(crate::has_painted_effects(&part.unwrap()), strokes, "the canvas's {what}");
        }
        assert_eq!(bake_document(&d).unwrap().layers.iter().any(|l| paints_green(l, &green)), strokes, "the export");
    }
    vectorcraft_plugins::registry::remove(id);
}

/// A live-effect plug-in that takes its shape from a stroke or a fill of the clipping path gives its fill
/// and its stroke the shape of the region: each part holds the row the plug-in reads.
#[test]
fn a_plug_in_on_a_clipping_path_shapes_its_parts_as_its_region() {
    use vectorcraft_plugins::{registry, wat as tpl};
    let object = |b: Rect| json!({"objects": [{"path": shapes::rectangle(b)}]}).to_string();
    let (reads, misses) = (Rect::new(60.0, 60.0, 180.0, 140.0), Rect::new(10.0, 10.0, 20.0, 20.0));
    // The width of the stroke, and the red component of the fill.
    for (id, row, needle) in [("test.effects.clip.width", "the stroke", "7.25"), ("test.effects.clip.color", "the fill", "0.375")] {
        let module = tpl::when_given_else(&tpl::manifest(id, "effect", "{}"), tpl::Given::Input, needle, &object(reads), &object(misses));
        registry::install_bytes(&wat::parse_str(module).unwrap()).unwrap();
        let mut clip = clipping_path(3, vec![fx(&format!("plugin.{id}"), json!({}))]);
        clip.appearance.items = Appearance::basic(Paint::solid(Color::rgb(0.375, 0.0, 0.0)), Paint::solid(Color::BLACK), 7.25).items;
        let region = bounds(&clip);
        assert!(same_box(region, reads), "given {row}: the region {region:?}");
        let paint = clip.clip_paint();
        for (what, part) in [("fill", paint.fill), ("stroke", paint.stroke)] {
            let part = part.unwrap();
            let (path, _) = crate::bake::apply(&part.appearance.effects, part.path_data().unwrap(), &crate::GeomContext::of(&part));
            let shape = path.bounds().unwrap();
            assert!(same_box(region, shape), "given {row}: the {what} {shape:?}, the region {region:?}");
        }
        registry::remove(id);
    }
}

/// A live-effect plug-in that takes its shape from the color of the characters' fill or stroke gives the
/// fill and the stroke of clipping type the shape of the region, and the outlines that print clips by
/// hold both paints for it, hidden.
#[test]
fn a_plug_in_on_clipping_type_is_given_the_paints_of_the_characters_in_each_part() {
    use vectorcraft_plugins::{registry, wat as tpl};
    let object = |b: Rect| json!({"objects": [{"path": shapes::rectangle(b)}]}).to_string();
    let (reads, misses) = (Rect::new(60.0, 60.0, 180.0, 140.0), Rect::new(10.0, 10.0, 20.0, 20.0));
    let (filled, stroked) = (Paint::solid(Color::rgb(0.375, 0.0, 0.0)), Paint::solid(Color::rgb(0.625, 0.0, 0.0)));
    for (id, row, needle) in [("test.effects.type.fill", "the fill", "0.375"), ("test.effects.type.stroke", "the stroke", "0.625")] {
        let module = tpl::when_given_else(&tpl::manifest(id, "effect", "{}"), tpl::Given::Input, needle, &object(reads), &object(misses));
        registry::install_bytes(&wat::parse_str(module).unwrap()).unwrap();
        let mut clip = text(3, vec![fx(&format!("plugin.{id}"), json!({}))]);
        let NodeKind::Text(t) = &mut clip.kind else { panic!("not type") };
        for run in &mut t.runs {
            (run.style.fill, run.style.stroke, run.style.stroke_width) = (filled.clone(), stroked.clone(), 2.0);
        }
        let region = bounds(&clip);
        let paint = clip.clip_paint();
        let parts = [("fill", paint.fill), ("stroke", paint.stroke)].map(|(what, part)| {
            let art = crate::reshape::as_art(None, &part.unwrap(), None).unwrap();
            (what, art.geometric_bounds().unwrap())
        });
        // The type as an envelope takes it, with its fill and stroke beside it.
        let separated = crate::reshape::separate_clipping_text_paint(&clip_group(2, clip.clone()), true).unwrap();
        let beside: Vec<Rect> = clips_in([&separated]).iter().map(|clip| bounds(clip)).collect();
        registry::remove(id);
        assert!(same_box(region, reads), "given {row}: the region {region:?}");
        assert!(matches!(beside[..], [b] if same_box(b, reads)), "given {row}: the region beside its paint {beside:?}");
        for (what, shape) in parts {
            assert!(same_box(region, shape), "given {row}: the {what} {shape:?}, the region {region:?}");
        }

        let doc = Document::new(400.0, 400.0);
        let print = crate::clipping_type_art(&clip, &doc.inline_bounds(), |_| Ok::<_, ()>(())).unwrap().unwrap();
        let outlined = crate::reshape::unpainted_clipping_text_runs(&clip, false).unwrap();
        let live = crate::reshape::clipping_glyph_region(&clip).unwrap();
        for (what, art) in [("print", print), ("Create Outlines", outlined), ("live art", live)] {
            let rows: Vec<_> = art.children().unwrap()[0].appearance.items.iter().map(|i| (i.visible(), i.paint().clone())).collect();
            assert_eq!(rows, [(false, filled.clone()), (false, stroked.clone())], "{what}");
        }
    }
}

/// The fill that a plug-in on a clipping path is given with the stroke adds no outline to the region
/// where Transform effects on the fill and on the stroke move both.
#[test]
fn the_hidden_fill_beside_a_moved_stroke_is_no_part_of_the_region() {
    use vectorcraft_plugins::{registry, wat as tpl};
    let id = "test.effects.clip.moved";
    let piece = shapes::rectangle(Rect::new(60.0, 60.0, 140.0, 140.0));
    let object = json!({"objects": [{"path": piece}]}).to_string();
    let module = tpl::when_given_else(&tpl::manifest(id, "effect", "{}"), tpl::Given::Input, "objects", &object, &object);
    registry::install_bytes(&wat::parse_str(module).unwrap()).unwrap();
    let mut clip = clipping_path(3, vec![fx(&format!("plugin.{id}"), json!({}))]);
    clip.appearance.items = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::BLACK), 2.0).items;
    clip.appearance.items[0].effects_mut().push(fx("distort.transform", json!({"moveH": 100, "patterns": true})));
    clip.appearance.items[1].effects_mut().push(fx("distort.transform", json!({"moveH": 100})));
    let region = bounds(&clip);
    registry::remove(id);
    assert!(same_box(region, Rect::new(160.0, 60.0, 240.0, 140.0)), "{region:?}");
}

/// A thousand overlapping copies, which are too many to unite, still clip by where they lie.
#[test]
fn a_clipping_paths_copies_past_the_limit_still_clip() {
    let points: Vec<_> = (0..20)
        .map(|k| {
            let (radius, angle) = (if k % 2 == 0 { 50.0 } else { 30.0 }, f64::from(k) * std::f64::consts::TAU / 20.0);
            craft_geom::Point::new(100.0 + radius * angle.cos(), 100.0 + radius * angle.sin())
        })
        .collect();
    let mut clip = clipping_path(3, vec![fx("distort.transform", json!({"moveH": 0.1, "copies": 1000, "strokes": true}))]);
    if let NodeKind::Path { path, .. } = &mut clip.kind {
        *path = PathData::single(craft_geom::SubPath::polyline(&points, true));
    }
    clip.appearance.items = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 2.0).items;
    let b = bounds(&clip);
    assert!((b.x0 - 50.0).abs() < 2.0 && (b.x1 - 250.0).abs() < 2.0, "{b:?}");
}

/// The Offset Path of a clipping path's fill still grows the region when the path's own Transform
/// effect scales its strokes, and an export clips by the same region.
#[test]
fn a_fills_offset_grows_the_clip_that_a_stroke_scaling_transform_scales() {
    for (what, mut clip) in painted_clips() {
        clip.appearance.effects.push(fx("distort.transform", json!({"scaleH": 200, "scaleV": 200, "strokes": true})));
        for item in clip.appearance.items.iter_mut().filter(|i| i.is_fill()) {
            item.effects_mut().push(fx("path.offsetPath", json!({"offset": 10})));
        }
        let mut d = Document::new(400.0, 400.0);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, clip_group(2, clip.clone())).unwrap();
        let (canvas, exported) = (bounds(&clip), bounds(&baked_clip(&d)));
        assert!(canvas.x0 < -9.0 && canvas.x1 > 209.0, "{what}: the scaled square is 200 pt across without the offset: {canvas:?}");
        assert!(same_box(canvas, exported), "{what}: {canvas:?} {exported:?}");
    }
}

#[test]
fn a_painted_clipping_paths_stroke_keeps_the_width_its_transform_scales_it_to() {
    // A compound clipping path with a 2 pt stroke whose Transform scales strokes to 200 % without
    // transforming the object: the export paints the stroke at 4 pt.
    let square = Node::path(NodeId(4), shapes::rectangle(Rect::new(50.0, 50.0, 150.0, 150.0)), Appearance::default());
    let mut clip = Node::new(NodeId(3), NodeKind::Compound { children: vec![Arc::new(square)], rule: craft_geom::FillRule::NonZero });
    clip.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 2.0).into();
    let scale = json!({"scaleH": 200, "scaleV": 200, "objects": false, "strokes": true});
    for item in &mut clip.appearance.items {
        if let vectorcraft_doc::AppearanceItem::Stroke(s) = item {
            s.effects.push(fx("distort.transform", scale.clone()));
        }
    }
    let mut d = Document::new(400.0, 400.0);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, clip_group(2, clip)).unwrap();
    let baked = baked_clip(&d);
    let stroke = baked.clip_paint().stroke.unwrap();
    let found = stroke_widths(&stroke);
    assert!(!found.is_empty() && found.iter().all(|w| (w - 4.0).abs() < 1e-6), "{found:?} {stroke:?}");
    // The stroke is still drawn where the path lies, as the Transform does not move the object.
    let bounds = stroke.geometric_bounds().unwrap();
    assert!((bounds.x0 - 50.0).abs() < 0.5 && (bounds.width() - 100.0).abs() < 0.5, "{bounds:?}");
}

#[test]
fn a_baked_clipping_path_gives_its_pieces_ids_of_their_own() {
    // An unpainted clipping path whose fill and stroke have Transform effects, in a clip group
    // without effects: the export bakes it into a piece for each, every object with its own id.
    let mut d = Document::new(400.0, 400.0);
    let (group, path) = (d.alloc_id(), d.alloc_id());
    let mut clip = clipping_path(path.0, vec![]);
    clip.appearance = Appearance::basic(Paint::None, Paint::None, 1.0).into();
    for item in &mut clip.appearance.items {
        match item {
            vectorcraft_doc::AppearanceItem::Fill(f) => f.effects.push(fx("distort.transform", json!({"moveH": 60}))),
            vectorcraft_doc::AppearanceItem::Stroke(s) => s.effects.push(fx("distort.transform", json!({"moveV": 60}))),
        }
    }
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, clip_group(group.0, clip)).unwrap();
    let baked = bake_document(&d).unwrap();
    let clip = baked_clip(&d);
    assert_eq!(clip.children().map(|c| c.len()), Some(2), "{clip:?}");
    fn ids(n: &Node, out: &mut Vec<NodeId>) {
        out.push(n.id);
        for c in n.children().into_iter().flatten() {
            ids(c, out);
        }
    }
    let mut all = vec![];
    for l in &baked.layers {
        ids(l, &mut all);
    }
    let unique: std::collections::HashSet<_> = all.iter().collect();
    assert_eq!(unique.len(), all.len(), "{all:?}");
}

#[test]
fn a_hidden_member_with_an_effect_adds_nothing() {
    let shown = Node::path(NodeId(3), shapes::rectangle(Rect::new(50.0, 50.0, 100.0, 100.0)), Appearance::default());
    let mut hidden = clipping_path(4, vec![fx("distort.transform", json!({"moveH": 200}))]);
    hidden.visible = false;
    let group = Node::group(NodeId(2), vec![Arc::new(shown), Arc::new(hidden)]);
    assert_eq!(bounds(&group), Rect::new(50.0, 50.0, 100.0, 100.0));
}

#[test]
fn raster_and_hidden_effects_leave_the_clip_as_it_is() {
    let mut hidden = fx("distort.transform", json!({"moveH": 60}));
    hidden.visible = false;
    for effects in [vec![], vec![fx("blur.gaussian", json!({"radius": 10}))], vec![hidden]] {
        assert_eq!(bounds(&clipping_path(1, effects)), Rect::new(50.0, 50.0, 150.0, 150.0));
    }
}

/// A clipping path on top of its art whose fill has a geometry effect: an export
/// bakes it into the group of its pieces, which stays the clip's clipping path, so the art is still
/// clipped by the region the canvas clips by and not by the art.
#[test]
fn a_clipping_path_on_top_stays_the_clipping_path_when_an_export_bakes_its_fill_effect() {
    let mut d = Document::new(400.0, 400.0);
    let layer = d.layers[0].id;
    let mut clip = clipping_path(2, vec![]);
    clip.appearance = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 0.0)), Paint::None, 0.0).into();
    for item in &mut clip.appearance.items {
        if let vectorcraft_doc::AppearanceItem::Fill(f) = item {
            f.effects.push(fx("distort.transform", json!({"moveH": 60})));
        }
    }
    let live = bounds(&clip);
    assert_eq!(live.x1, 210.0, "the moved fill reaches 210");
    let mut group = clip_group(1, clip);
    if let NodeKind::Group { children, .. } = &mut group.kind {
        children.reverse();
    }
    assert_eq!(group.clipping_path_index(), Some(1), "on top");
    d.insert(Some(layer), 0, group).unwrap();
    let baked = bake_document(&d).unwrap();
    fn clip_of(n: &Arc<Node>) -> Option<Arc<Node>> {
        if n.clips() && matches!(n.kind, NodeKind::Group { .. }) {
            return Some(n.clone());
        }
        n.children()?.iter().find_map(clip_of)
    }
    let g = baked.layers.iter().find_map(clip_of).unwrap();
    assert_eq!(g.clipping_path_index(), Some(1), "the baked pieces clip, on top");
    assert_eq!(bounds(g.clipping_path().unwrap()), live, "the region the canvas clips by, not the art's");
}

fn blue() -> Paint {
    Paint::solid(Color::rgb(0.0, 0.0, 1.0))
}

fn green() -> Paint {
    Paint::solid(Color::rgb(0.0, 1.0, 0.0))
}

/// A contour gradient that reaches `distance` past its object.
fn contour_fill(distance: f64) -> Paint {
    use vectorcraft_color::{ContourDirection, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    Paint::Gradient(Box::new(GradientPaint {
        contour: Some(ContourGradient { distance, direction: ContourDirection::Outward, ..Default::default() }),
        ..GradientPaint::new(Gradient::new(GradientKind::Contour, stops))
    }))
}

/// "IIII" at 40 pt from (5, 60) in a test font built from the bundled Source Sans 3
/// ([`vectorcraft_text::test_fonts::height_font`]), its characters filled blue when `fill` and
/// stroked green 2 pt wide when `stroke`.
fn painted_type(id: u64, fill: bool, stroke: bool) -> Node {
    use vectorcraft_doc::text::{CharStyle, TextObject};
    use vectorcraft_text::test_fonts::{HEIGHT_FAMILY, height_font};
    static FONT: std::sync::Once = std::sync::Once::new();
    FONT.call_once(|| {
        vectorcraft_text::FontDb::global().add_font(height_font(true).expect("the test font builds"));
    });
    let style = CharStyle {
        font_family: HEIGHT_FAMILY.into(),
        size: 40.0,
        fill: if fill { blue() } else { Paint::None },
        stroke: if stroke { green() } else { Paint::None },
        stroke_width: 2.0,
        ..Default::default()
    };
    Node::new(NodeId(id), NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(5.0, 60.0), "IIII", style))))
}

/// Does `n` or an object in it have a blue fill (`fill`) or a green stroke?
fn paints(n: &Node, fill: bool) -> bool {
    use vectorcraft_doc::AppearanceItem;
    let own = n.appearance.items.iter().any(|i| match i {
        AppearanceItem::Fill(f) => fill && f.paint == blue(),
        AppearanceItem::Stroke(s) => !fill && s.visible && s.paint == green() && s.width > 0.0,
    });
    own || n.children().into_iter().flatten().any(|c| paints(c, fill))
}

/// What the first clip group in `n` paints: the bounds of the region it clips to, the bounds of
/// the blue fill art right after its clipping path (behind the clipped art), the bounds of the
/// green stroke art right after the clip group (over it, outside the clip), and whether a green
/// stroke paints inside the clip group.
type Painted = (Rect, Option<Rect>, Option<Rect>, bool);

fn painted_clip(n: &Node) -> Option<Painted> {
    let ch = n.children()?;
    for (i, c) in ch.iter().enumerate() {
        if let NodeKind::Group { children, clip: true } = &c.kind {
            let region = clip_outline(children.first()?)?.0.bounding_box();
            let fill = children.get(1).filter(|f| paints(f, true)).and_then(|f| f.geometric_bounds());
            let stroke = ch.get(i + 1).filter(|s| paints(s, false)).and_then(|s| s.geometric_bounds());
            let inside = children.iter().skip(1).any(|m| paints(m, false));
            return Some((region, fill, stroke, inside));
        }
        if let Some(found) = painted_clip(c) {
            return Some(found);
        }
    }
    None
}

fn near_rect(a: Rect, b: Rect) -> bool {
    (a.x0 - b.x0).abs() < 0.5 && (a.y0 - b.y0).abs() < 0.5 && (a.x1 - b.x1).abs() < 0.5 && (a.y1 - b.y1).abs() < 0.5
}

#[test]
fn perspective_type_clips_where_its_glyphs_paint() {
    for effects in [vec![], vec![fx("distort.transform", json!({"moveH": 30}))]] {
        let mut text = painted_type(3, true, false);
        text.appearance.effects = effects;
        let flat = bounds(&text);
        assert!(flat.width() > 0.0 && flat.height() > 0.0, "the test text has glyph contours");
        let mut attachment = vectorcraft_doc::PerspectiveAttachment::new("left", 0.0);
        attachment.projection = Some([1.0, 0.2, 40.0, 0.1, 1.0, 12.0, 0.002, 0.001, 1.0]);
        text.extras_mut().perspective = Some(Box::new(attachment));
        let painted = crate::reshape::reshape(None, &text, None).unwrap().geometric_bounds().unwrap();
        assert!(!near_rect(painted, flat), "the projection must visibly move the glyphs");
        let live = bounds(&text);
        assert!(near_rect(live, painted), "clipped area {live:?}, painted glyphs {painted:?}");
        let outlined = crate::reshape::clipping_text_outline(&text).unwrap();
        assert!(near_rect(bounds(&outlined), painted), "the outlined clipping path must keep the visible projection");
        let nested = Node::group(NodeId(4), vec![Arc::new(text.clone())]);
        assert!(near_rect(bounds(&nested), painted), "nested clipping text must project once");

        let mut editing = text.clone();
        editing.extras_mut().perspective.as_mut().unwrap().editing = true;
        assert!(near_rect(bounds(&editing), flat), "editing text displays and clips by the flat glyphs");

        let mut doc = Document::new(400.0, 400.0);
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), 0, clip_group(2, text)).unwrap();
        let exported = bounds(&baked_clip(&doc));
        assert!(near_rect(exported, painted), "exported clip {exported:?}, painted glyphs {painted:?}");
    }
}

#[test]
fn a_perspective_type_stroke_does_not_widen_the_outer_clip_in_an_export() {
    let region = |stroke| {
        let mut text = painted_type(3, true, stroke);
        let NodeKind::Text(t) = &mut text.kind else { panic!("type") };
        // Stretch the type so the stroke bakes to a filled outline.
        t.xf = craft_geom::Affine::scale_non_uniform(1.0, 1.5) * t.xf;
        t.runs[0].style.stroke_width = 20.0;
        let mut attachment = vectorcraft_doc::PerspectiveAttachment::new("left", 0.0);
        attachment.projection = Some([1.0, 0.2, 40.0, 0.1, 1.0, 12.0, 0.002, 0.001, 1.0]);
        text.extras_mut().perspective = Some(Box::new(attachment));

        let mut doc = Document::new(400.0, 400.0);
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), 0, clip_group(1, clip_group(2, text))).unwrap();
        clip_outline(&baked_clip(&doc)).expect("the outer clip has a region")
    };
    assert_eq!(region(true), region(false));
}

#[test]
fn painted_clipping_type_survives_enclosing_geometry_effect() {
    // Type that paints a fill, a stroke, both or neither clips a red square, in a group whose
    // Transform (moving everything 10 pt down, beside other type that stays type in the export) or
    // Offset Path reshapes its members: the canvas and the export keep the type's fill as art
    // behind the square inside the clip and its stroke as art over the clip group, both reshaped
    // with the clip.
    let plain = clip_outline(&painted_type(3, false, false)).expect("the type clips").0.bounding_box();
    assert!(plain.width() > 10.0 && plain.height() > 10.0, "the type has glyph outlines: {plain:?}");
    let effects = [fx("distort.transform", json!({"moveV": 10})), fx("path.offsetPath", json!({"offset": 1}))];
    for effect in effects {
        for (fill, stroke) in [(true, false), (false, true), (true, true), (false, false)] {
            let clipped = clip_group(2, painted_type(3, fill, stroke));
            let mut outer = Node::group(NodeId(1), vec![Arc::new(clipped), Arc::new(painted_type(5, true, false))]);
            outer.appearance.effects.push(effect.clone());
            let canvas = crate::evaluate_container(None, &outer).unwrap();
            let mut d = Document::new(400.0, 400.0);
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, outer).unwrap();
            let baked = bake_document(&d).unwrap();
            let exported = baked.layers.iter().find_map(|l| painted_clip(l));
            for (what, found) in [("canvas", painted_clip(&canvas)), ("export", exported)] {
                let case = format!("{what}, {}, fill {fill}, stroke {stroke}", effect.id);
                let (region, fills, strokes, inside) = found.unwrap_or_else(|| panic!("{case}: no clip group"));
                if effect.id == "distort.transform" {
                    assert!((region.y0 - plain.y0 - 10.0).abs() < 0.5 && (region.x0 - plain.x0).abs() < 0.5, "{case}: {region:?} from {plain:?}");
                } else {
                    let grown = Rect::new(plain.x0 - 1.0, plain.y0 - 1.0, plain.x1 + 1.0, plain.y1 + 1.0);
                    assert!(near_rect(region, grown), "{case}: {region:?} is {plain:?} offset by 1 pt");
                }
                assert_eq!(fills.is_some(), fill, "{case}: fill art {fills:?}");
                assert_eq!(strokes.is_some(), stroke, "{case}: stroke art {strokes:?}");
                assert!(!inside, "{case}: the stroke paints outside the clip");
                for art in fills.into_iter().chain(strokes) {
                    assert!(near_rect(art, region), "{case}: the paint {art:?} follows the clip {region:?}");
                }
            }
        }
    }
}

/// The group in `n` that holds a clip group and then the green stroke art of its clipping type,
/// with that clip group.
fn stroke_wrapper(n: &Node) -> Option<(&Node, &Node)> {
    let ch = n.children()?;
    if let [inner, stroke, ..] = ch.as_slice()
        && matches!(inner.kind, NodeKind::Group { clip: true, .. })
        && !n.clips()
        && paints(stroke, false)
    {
        return Some((n, inner));
    }
    ch.iter().find_map(|c| stroke_wrapper(c))
}

#[test]
fn clipping_type_strokes_paint_over_a_knockout_clip_group() {
    // A clip group set to Knockout Group On, Off or neutral, clipped by type that strokes: its
    // clipped art knocks out as the clip group says, and the type's stroke paints over it without
    // knocking it out, as the canvas draws the live clip group. The type is reshaped by a group's
    // Transform around it, or by its own Offset Path.
    use vectorcraft_doc::Knockout;
    for (knockout, around) in [(Knockout::On, Knockout::Off), (Knockout::Off, Knockout::Off), (Knockout::Neutral, Knockout::Neutral)] {
        for own in [false, true] {
            let mut ty = painted_type(3, true, true);
            if own {
                ty.appearance.effects.push(fx("path.offsetPath", json!({"offset": 1})));
            }
            let mut clipped = clip_group(2, ty);
            clipped.knockout = knockout;
            let mut outer = Node::group(NodeId(1), vec![Arc::new(clipped)]);
            if !own {
                outer.appearance.effects.push(fx("distort.transform", json!({"moveV": 10})));
            }
            let mut d = Document::new(400.0, 400.0);
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, outer.clone()).unwrap();
            let baked = bake_document(&d).unwrap();
            let canvas = if own { None } else { crate::evaluate_container(None, &outer) };
            let exported = baked.layers.iter().find_map(|l| stroke_wrapper(l));
            for (what, found) in [("canvas", canvas.as_ref().and_then(stroke_wrapper)), ("export", exported)] {
                if own && what == "canvas" {
                    continue;
                }
                let case = format!("{what}, own effect {own}, knockout {knockout:?}");
                let (wrapper, inner) = found.unwrap_or_else(|| panic!("{case}: no group around the clip"));
                assert_eq!(inner.knockout, knockout, "{case}: the clipped art knocks out as before");
                assert_eq!(wrapper.knockout, around, "{case}: the stroke does not knock out the clipped art");
            }
        }
    }
}

#[test]
fn a_clip_groups_own_fill_stays_in_the_clip_when_its_clipping_type_strokes() {
    // A clip group with a yellow fill of its own and an Offset Path effect, clipped by type that
    // strokes: the group's fill still paints inside the clip, and the type's stroke over it.
    let yellow = Paint::solid(Color::rgb(1.0, 1.0, 0.0));
    let mut group = clip_group(2, painted_type(3, false, true));
    group.appearance =
        Appearance { effects: vec![fx("path.offsetPath", json!({"offset": 0}))], ..Appearance::basic(yellow.clone(), Paint::None, 0.0) }.into();
    let canvas = crate::evaluate_container(None, &group).unwrap();
    let (_, _, strokes, inside) = painted_clip(&Node::group(NodeId(9), vec![Arc::new(canvas.clone())])).unwrap();
    assert!(strokes.is_some() && !inside, "{canvas:?}");
    let NodeKind::Group { children, clip: false } = &canvas.kind else { panic!("not a group around the clip: {canvas:?}") };
    let NodeKind::Group { children: clipped, clip: true } = &children[0].kind else { panic!("no clip group first: {children:?}") };
    let yellow_in = |n: &Node| n.appearance.items.iter().any(|i| matches!(i, vectorcraft_doc::AppearanceItem::Fill(f) if f.paint == yellow));
    assert!(clipped.iter().skip(1).any(|c| yellow_in(c)), "the group's fill paints inside the clip: {clipped:?}");
    assert!(!children.iter().skip(1).any(|c| yellow_in(c)), "{children:?}");
}

#[test]
fn a_clip_groups_own_fill_goes_through_the_effects_of_the_group_when_its_clipping_type_strokes() {
    // A clip group with a yellow fill of its own, clipped by type that strokes, evaluated with copies
    // that carry a shadow, evaluated again once its clipping type is taken apart, and as the shape
    // that an operation combines. The group's geometry effects apply to its fill, which is art inside
    // the clip, or still a fill of the whole group for the shape.
    let yellow = Paint::solid(Color::rgb(1.0, 1.0, 0.0));
    let filled = |effects: Vec<Effect>| {
        let mut group = clip_group(2, painted_type(3, false, true));
        group.appearance = Appearance { effects, ..Appearance::basic(yellow.clone(), Paint::None, 0.0) }.into();
        group
    };
    let offset = || filled(vec![fx("path.offsetPath", json!({"offset": 0}))]);
    let shadowed = vec![fx("stylize.dropShadow", json!({"x": 5, "y": 5, "blur": 2})), fx("distort.transform", json!({"moveH": 300, "copies": 1}))];
    let apart = crate::reshape::outlined_members(None, &offset());
    assert!(crate::reshape::painted_clip_inner(&apart).is_some(), "the type's stroke is beside the clip: {apart:?}");
    for (case, group) in [("copied", filled(shadowed)), ("taken apart", apart)] {
        let canvas = crate::evaluate_container(None, &group).unwrap();
        let (_, inner) = stroke_wrapper(&canvas).unwrap_or_else(|| panic!("no stroke beside the clip, {case}: {canvas:?}"));
        assert!(inner.appearance.items.is_empty(), "{case}: {:?}", inner.appearance.items);
        let painted = |n: &Node| n.appearance.items.iter().any(|i| matches!(i, vectorcraft_doc::AppearanceItem::Fill(f) if f.paint == yellow));
        let clipped = inner.children().unwrap();
        assert_eq!(clipped.iter().skip(1).filter(|c| painted(c)).count(), 1, "{case}: {clipped:?}");
    }
    let shape = crate::shape_art(None, &offset(), None).unwrap();
    let (wrapper, inner) = stroke_wrapper(&shape).unwrap_or_else(|| panic!("no stroke beside the clip: {shape:?}"));
    assert_eq!(wrapper.appearance.items, offset().appearance.items);
    assert!(inner.appearance.items.is_empty(), "{:?}", inner.appearance.items);
}

/// The shadow of a clip group's own fill, which paints inside the clip beside the strokes of its clipping type,
/// is scaled with each copy of the group. The shadow of such a clip group in a group, around copies of its own,
/// stays as it is in the copies of the group. Both are so with the id 0 on every object too.
#[test]
fn the_shadow_of_a_clip_groups_own_fill_follows_the_copies_with_the_id_zero() {
    fn as_step(mut n: Node) -> Node {
        n.id = NodeId(0);
        for c in n.children_mut().into_iter().flatten() {
            *c = Arc::new(as_step(Node::clone(c)));
        }
        n
    }
    let shadow = || fx("stylize.dropShadow", json!({"x": 5, "y": 5, "blur": 2}));
    let feather = || fx("stylize.feather", json!({"radius": 5}));
    let clipped = || clip_group(2, painted_type(3, false, true));
    let mut copied = clipped();
    copied.appearance.effects = vec![feather(), fx("distort.transform", json!({"moveH": 300, "copies": 1})), shadow()];
    for (what, mut group) in [("the clip group", clipped()), ("a group around it", Node::group(NodeId(1), vec![Arc::new(copied)]))] {
        group.appearance = Appearance::basic(Paint::solid(Color::rgb(1.0, 1.0, 0.0)), Paint::None, 0.0).into();
        group.appearance.items[0].effects_mut().push(shadow());
        group.appearance.effects = vec![feather(), fx("distort.transform", json!({"scaleH": 200, "scaleV": 200, "copies": 1}))];
        let [named, step] = [group.clone(), as_step(group)].map(|group| {
            let mut shadows = vec![];
            crate::evaluate_container(None, &group).unwrap().walk(&mut |n| {
                let effects = n.appearance.effects.iter().chain(n.appearance.items.iter().flat_map(|i| i.effects()));
                shadows.extend(effects.filter(|e| e.id == "stylize.dropShadow").map(|e| e.params.clone()));
            });
            shadows
        });
        assert!(named.iter().any(|s| *s != named[0]), "{what}: the shadow of the fill is larger in the copy: {named:?}");
        assert_eq!(step, named, "{what}");
    }
}

#[test]
fn a_clip_groups_own_gradient_spans_the_clip_when_its_clipping_type_strokes() {
    // A clip group with an unplaced linear gradient fill of its own and an Offset Path effect,
    // clipped by type with a stroke whose Transform effect moves it 60 pt right: the gradient
    // spans the region the clipping path clips to.
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let unplaced = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let mut ty = painted_type(3, false, false);
    ty.appearance = Appearance::basic(Paint::None, green(), 2.0).into();
    for item in &mut ty.appearance.items {
        if let vectorcraft_doc::AppearanceItem::Stroke(s) = item {
            s.effects.push(fx("distort.transform", json!({"moveH": 60})));
        }
    }
    let mut group = clip_group(2, ty);
    group.appearance =
        Appearance { effects: vec![fx("path.offsetPath", json!({"offset": 0}))], ..Appearance::basic(unplaced, Paint::None, 0.0) }.into();
    let canvas = crate::evaluate_container(None, &group).unwrap();
    let NodeKind::Group { children, clip: false } = &canvas.kind else { panic!("not a group around the clip: {canvas:?}") };
    let NodeKind::Group { children: clipped, clip: true } = &children[0].kind else { panic!("no clip group first: {children:?}") };
    let region = clip_outline(&clipped[0]).expect("the type clips").0.bounding_box();
    let fill = clipped.iter().skip(1).find_map(|c| match c.appearance.fill_paint() {
        Paint::Gradient(g) => g.geom,
        _ => None,
    });
    let geom = fill.unwrap_or_else(|| panic!("no gradient fill inside the clip: {clipped:?}"));
    let (left, right) = (geom.start.x.min(geom.end.x), geom.start.x.max(geom.end.x));
    assert!((left - region.x0).abs() < 0.5 && (right - region.x1).abs() < 0.5, "the gradient {geom:?} spans the clip {region:?}");
}

#[test]
fn a_groups_own_fill_paints_only_the_clip_of_clipping_type_whose_stroke_moves() {
    // A group with a fill of its own (solid, or an unplaced linear gradient) and a Transform effect
    // (moving everything 10 pt down, or scaling it to half its width around its middle) holds a
    // clip group clipped by type whose stroke has a Transform effect moving it 60 pt right,
    // outside the clip. On the canvas and in the export, the clip region is the type's glyphs
    // reshaped by the group's effect, and the group's fill paints that region alone, its gradient
    // spanning it: the moved stroke adds nothing to the region, the fill or the box the group's
    // effect scales around.
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let yellow = Paint::solid(Color::rgb(1.0, 1.0, 0.0));
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let unplaced = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let mut ty = painted_type(3, false, false);
    ty.appearance = Appearance::basic(Paint::None, green(), 2.0).into();
    for item in &mut ty.appearance.items {
        if let vectorcraft_doc::AppearanceItem::Stroke(s) = item {
            s.effects.push(fx("distort.transform", json!({"moveH": 60})));
        }
    }
    let live = clip_outline(&ty).expect("the type clips").0.bounding_box();
    let moved = Rect::new(live.x0, live.y0 + 10.0, live.x1, live.y1 + 10.0);
    // Scaled to half its width around the middle of the clip, which the stroke does not move.
    let (mid, quarter) = ((live.x0 + live.x1) / 2.0, live.width() / 4.0);
    let narrowed = Rect::new(mid - quarter, live.y0, mid + quarter, live.y1);
    // The group's own fill art: every object outside the clip groups whose own fill is `paint`.
    fn own_fills<'a>(n: &'a Node, paint: &Paint, out: &mut Vec<&'a Node>) {
        let mine = n.appearance.items.iter().any(|i| match (i, paint) {
            (vectorcraft_doc::AppearanceItem::Fill(f), Paint::Gradient(_)) => matches!(f.paint, Paint::Gradient(_)),
            (vectorcraft_doc::AppearanceItem::Fill(f), p) => f.paint == *p,
            _ => false,
        });
        if mine {
            out.push(n);
        }
        for c in n.children().into_iter().flatten().filter(|c| !c.clips()) {
            own_fills(c, paint, out);
        }
    }
    let cases = [(json!({"moveV": 10}), moved), (json!({"scaleH": 50, "scaleV": 100}), narrowed)];
    for ((params, region), paint) in cases.iter().flat_map(|c| [yellow.clone(), unplaced.clone()].map(|p| (c.clone(), p))) {
        let mut outer = Node::group(NodeId(1), vec![Arc::new(clip_group(2, ty.clone()))]);
        outer.appearance =
            Appearance { effects: vec![fx("distort.transform", params.clone())], ..Appearance::basic(paint.clone(), Paint::None, 0.0) }.into();
        let canvas = crate::evaluate_container(None, &outer).unwrap();
        let mut d = Document::new(400.0, 400.0);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, outer).unwrap();
        let baked = bake_document(&d).unwrap();
        let exported = baked.layers[0].children().and_then(|ch| ch.first()).cloned().expect("the export holds the group");
        for (what, art) in [("canvas", &canvas), ("export", &*exported)] {
            let case = format!("{what}, {params}, {}", if matches!(paint, Paint::Gradient(_)) { "gradient" } else { "solid" });
            let (clip, _, strokes, _) = painted_clip(art).unwrap_or_else(|| panic!("{case}: no clip group in {art:?}"));
            assert!(near_rect(clip, region), "{case}: the clip {clip:?} is the type's glyphs reshaped {region:?}");
            let strokes = strokes.unwrap_or_else(|| panic!("{case}: no stroke art"));
            assert!(strokes.x1 > region.x1 + 25.0, "{case}: the stroke {strokes:?} moves outside the clip {region:?}");
            let mut fills = vec![];
            own_fills(art, &paint, &mut fills);
            assert!(!fills.is_empty(), "{case}: no fill art of the group in {art:?}");
            let painted = fills.iter().filter_map(|f| f.geometric_bounds()).reduce(|a, b| a.union(b)).unwrap();
            assert!(near_rect(painted, region), "{case}: the group's fill {painted:?} paints the clip {region:?}");
            if let Paint::Gradient(_) = paint {
                for fill in fills {
                    let geom = match fill.appearance.fill_paint() {
                        Paint::Gradient(g) => g.geom,
                        _ => None,
                    };
                    let geom = geom.unwrap_or_else(|| panic!("{case}: the gradient is not placed: {fill:?}"));
                    let (left, right) = (geom.start.x.min(geom.end.x), geom.start.x.max(geom.end.x));
                    assert!(
                        (left - region.x0).abs() < 0.5 && (right - region.x1).abs() < 0.5,
                        "{case}: the gradient {geom:?} spans the clip {region:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_clip_groups_placed_gradient_follows_free_distort_by_the_clip_when_its_clipping_type_strokes() {
    // A clip group with a placed linear gradient fill of its own, in a group with Free Distort,
    // clipped by type whose stroke has a Transform effect moving it 60 pt right, outside the clip:
    // the gradient moves and scales from the clip's bounds, as for the same clip group whose type
    // does not stroke. The moved stroke adds nothing to those bounds.
    use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let ramp = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    let geom = GradientGeom { start: (10.0, 45.0).into(), end: (30.0, 45.0).into(), aspect: 1.0, focal: None };
    let placed = Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..ramp }));
    fn placed_geom(n: &Node) -> Option<vectorcraft_color::GradientGeom> {
        if let Paint::Gradient(g) = n.appearance.fill_paint()
            && g.geom.is_some()
        {
            return g.geom;
        }
        n.children().into_iter().flatten().find_map(|c| placed_geom(c))
    }
    let ends = |stroke: bool| {
        let mut ty = painted_type(3, false, false);
        if stroke {
            ty.appearance = Appearance::basic(Paint::None, green(), 2.0).into();
            for item in &mut ty.appearance.items {
                if let vectorcraft_doc::AppearanceItem::Stroke(s) = item {
                    s.effects.push(fx("distort.transform", json!({"moveH": 60})));
                }
            }
        }
        let mut group = clip_group(2, ty);
        group.appearance = Appearance::basic(placed.clone(), Paint::None, 0.0).into();
        let mut outer = Node::group(NodeId(1), vec![Arc::new(group)]);
        let corners = json!({"corners": [[1.0 / 3.0, 0.0], [4.0 / 3.0, 0.0], [1.0, 1.0], [0.0, 1.0]]});
        outer.appearance.effects.push(fx("distort.freeDistort", corners));
        let canvas = crate::evaluate_container(None, &outer).unwrap();
        if stroke {
            assert!(stroke_wrapper(&canvas).is_some(), "the type's stroke paints around the clip: {canvas:?}");
        }
        placed_geom(&canvas).unwrap_or_else(|| panic!("no placed gradient: {canvas:?}"))
    };
    let (plain, stroked) = (ends(false), ends(true));
    assert!(
        plain.start.distance(stroked.start) < 0.5 && plain.end.distance(stroked.end) < 0.5,
        "the gradient {stroked:?} follows the clip as {plain:?} does"
    );
}

/// A linked opacity mask on a clipping path in an envelope bends as it does on other art: Distort
/// Appearance outlines its stroke, and Distort Pattern Fills lays its tiles.
#[test]
fn an_envelope_bends_the_linked_mask_of_a_clipping_path_as_painted_art() {
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
    use vectorcraft_doc::{OpacityMask, PatternDef, pattern::pattern_paint};

    let white = || Paint::solid(Color::WHITE);
    let square = |id, inset: f64, appearance| {
        let r = Rect::new(50.0 + inset, 50.0 + inset, 150.0 - inset, 150.0 - inset);
        Node::path(NodeId(id), shapes::rectangle(r), appearance)
    };
    let mut doc = Document::new(400.0, 400.0);
    let tile = Node::path(NodeId(90), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(white(), Paint::None, 0.0));
    doc.patterns.push(PatternDef::new("Tiles", vec![Arc::new(tile)]));

    let stroked = Appearance::basic(Paint::None, white(), 5.0);
    let tiled = Appearance::basic(pattern_paint("Tiles"), Paint::None, 0.0);
    for (case, appearance) in [("stroke", stroked), ("pattern", tiled)] {
        let mut masked = square(3, 0.0, Appearance::basic(white(), Paint::None, 0.0));
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(square(5, 10.0, appearance), true)));
        let [plain, clipped] = [false, true].map(|clip| {
            let mut masked = masked.clone();
            masked.set_clipping_path(clip);
            let shown = square(4, 20.0, Appearance::basic(white(), Paint::None, 0.0));
            let group = Node::new(NodeId(2), NodeKind::Group { children: vec![Arc::new(masked), Arc::new(shown)], clip });
            let envelope = Node::new(
                NodeId(1),
                NodeKind::Envelope {
                    content: vec![Arc::new(group)],
                    kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                    frame: Box::new(craft_geom::Affine::IDENTITY),
                    options: EnvelopeOptions { distort_appearance: true, distort_pattern_fills: true, ..Default::default() },
                    fidelity: 50.0,
                    editing: false,
                },
            );
            let bent = crate::expand_live(Some(&doc), &envelope);
            bent[0].children().unwrap()[0].extras().mask.as_ref().expect("the path keeps its mask").art.clone()
        });
        assert!(matches!(plain.kind, NodeKind::Group { .. }), "{case}: the mask expands into painted art: {plain:?}");
        assert_eq!(clipped, plain, "{case}: the mask of a clipping path bends as other masks do");
    }
}

/// The box and the area of the region `clip` clips to.
fn extent(clip: &Node) -> (Rect, f64) {
    let (bp, _) = clip_outline(clip).expect("a region");
    (bp.bounding_box(), bp.area().abs())
}

fn assert_extent(got: (Rect, f64), want: (Rect, f64), what: &str) {
    let near = |a: f64, b: f64| (a - b).abs() < 0.05;
    let ((g, area), (w, want_area)) = (got, want);
    assert!(near(g.x0, w.x0) && near(g.y0, w.y0) && near(g.x1, w.x1) && near(g.y1, w.y1), "{what}: {g:?}, want {w:?}");
    assert!((area - want_area).abs() < 5.0, "{what}: an area of {area}, want {want_area}");
}

/// A clip group of `clip` in a document, and the clipping path an export of it writes.
fn exported_clip(clip: &Node) -> (Document, Arc<Node>) {
    let mut d = Document::new(400.0, 400.0);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, clip_group(1, clip.clone())).unwrap();
    let baked = bake_document(&d).expect("the clipping path bakes");
    (baked, baked_clip(&d))
}

/// The letter `H` crossed by a bar that runs against it, filled and stroked, with `effects`.
fn crossed_clip(effects: Vec<Effect>) -> Node {
    use vectorcraft_doc::text::CharStyle;
    let style = CharStyle { size: 100.0, fill: blue(), stroke: green(), stroke_width: 4.0, ..Default::default() };
    let t = vectorcraft_text::test_fonts::crossed_type(craft_geom::Point::new(20.0, 100.0), false, style).expect("the test font builds");
    let mut n = Node::new(NodeId(2), NodeKind::Text(Box::new(t)));
    n.appearance.effects = effects;
    n
}

/// Stroked type clips by the contours of its fonts with geometry effects as without: where two
/// contours of the letter lie under the bar the region is filled, and where one does it is open.
#[test]
fn stroked_clipping_type_under_an_effect_clips_by_the_contours_of_its_fonts() {
    for (what, effects, dx) in [
        ("no effect", vec![], 0.0),
        ("a move", vec![fx("distort.transform", json!({"moveH": 60}))], 60.0),
        ("an outline of the object", vec![fx("path.outlineObject", json!({}))], 0.0),
    ] {
        let (region, _) = clip_outline(&crossed_clip(effects)).expect("a region");
        assert_ne!(region.winding((39.0 + dx, 65.0).into()), 0, "{what}: the crossbar's end in the stem");
        assert_eq!(region.winding((47.0 + dx, 65.0).into()), 0, "{what}: the crossbar beside the stem");
    }
}

/// An Outline Stroke effect takes the outside of the letters of clipping type, its own as on an
/// object around the type, with a group that clips by the overlap of its members between them. Other
/// effects take the contours of the fonts, as do those of the overlap group, which reshape the overlap
/// as one path and give the objects around the group that path.
#[test]
fn clipping_type_gives_an_outline_stroke_the_outside_of_its_letters() {
    let contours = |runs: Option<Node>| {
        let mut parts = vec![];
        runs.expect("the type has outlines").walk(&mut |n| parts.extend(n.path_data().map(|p| p.subpaths.len())));
        parts
    };
    let outline_stroke = || vec![fx("path.outlineStroke", json!({}))];
    let moved = || vec![fx("distort.transform", json!({"moveH": 60}))];
    assert_eq!(contours(crate::clipping_text_runs(&crossed_clip(moved()))), [4], "its own move");
    assert_eq!(contours(crate::clipping_text_runs(&crossed_clip(outline_stroke()))), [2], "its own Outline Stroke");
    let clip = crossed_clip(vec![]);
    for (what, effects, want) in [("a move", moved(), 4), ("Outline Stroke", outline_stroke(), 2)] {
        let mut group = clip_group(10, clip.clone());
        group.appearance.effects = effects;
        let mut d = Document::new(400.0, 400.0);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, group).unwrap();
        let runs = crate::outlining_clip_in(&d, d.parent_of(clip.id), || crate::clipping_text_outline(&clip));
        assert_eq!(contours(runs), [want], "{what} on the clip group");
    }

    for (what, on_overlap, on_clip, on_outer, want) in [
        ("the overlap group", true, false, false, 4),
        ("the clip group", false, true, false, 2),
        ("a group around the clip group", false, false, true, 2),
        ("the overlap group and those around it", true, true, true, 4),
    ] {
        let effects = |on: bool| if on { outline_stroke() } else { vec![] };
        let square = Node::path(NodeId(12), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), Appearance::default());
        let mut overlap = Node::group(NodeId(11), vec![Arc::new(clip.clone()), Arc::new(square)]);
        overlap.extras_mut().clip_intersect = true;
        overlap.appearance.effects = effects(on_overlap);
        for (place, mut group) in [("under", clip_group(10, overlap.clone())), ("over", clip_group_on_top(10, overlap))] {
            group.appearance.effects = effects(on_clip);
            let mut outer = Node::group(NodeId(13), vec![Arc::new(group)]);
            outer.appearance.effects = effects(on_outer);
            let mut d = Document::new(400.0, 400.0);
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, outer).unwrap();
            let runs = crate::outlining_clip_in(&d, d.parent_of(clip.id), || crate::clipping_text_outline(&clip));
            assert_eq!(contours(runs), [want], "Outline Stroke on {what}, the clipping path {place} the art");
        }
    }

    // The stroke follows the outside of the moved letters and skips the crossbar's end inside the stem.
    let mut group = Node::group(NodeId(10), vec![Arc::new(crossed_clip(moved()))]);
    group.appearance.effects = outline_stroke();
    let (region, _) = clip_outline(&group).expect("a region");
    assert_ne!(region.winding((101.0, 90.0).into()), 0, "the right side of the stem");
    assert_eq!(region.winding((98.0, 65.0).into()), 0, "the crossbar's end inside the stem");
}

/// The type in an overlap group takes the outside of its letters for an Outline Stroke effect on the
/// clip group around it, also where that clip group is a clipping path itself.
#[test]
fn clipping_type_in_a_clip_group_that_clips_gives_an_outline_stroke_the_outside_of_its_letters() {
    let clip = crossed_clip(vec![]);
    let mut overlap = Node::group(NodeId(11), vec![Arc::new(clip.clone())]);
    overlap.extras_mut().clip_intersect = true;
    let mut inner = clip_group(10, overlap);
    inner.appearance.effects = vec![fx("path.outlineStroke", json!({}))];
    let mut d = Document::new(400.0, 400.0);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, clip_group(14, inner)).unwrap();
    let runs = crate::outlining_clip_in(&d, d.parent_of(clip.id), || crate::clipping_text_outline(&clip)).expect("the type has outlines");
    let mut contours = vec![];
    runs.walk(&mut |n| contours.extend(n.path_data().map(|p| p.subpaths.len())));
    assert_eq!(contours, [2]);
}

/// A group that clips by the overlap of a square with a 6 pt stroke, whose fill an effect of its own
/// makes larger, and a line. The members overlap only once an Outline Stroke effect has outlined the
/// line, which encloses nothing.
fn stroked_overlap() -> Node {
    let mut square = clipping_path(3, vec![]);
    square.set_clipping_path(false);
    square.appearance = Appearance::basic(blue(), green(), 6.0).into();
    square.appearance.fill_mut().unwrap().effects.push(fx("path.offsetPath", json!({"offset": 10})));
    // The outline of this line's stroke covers the square and the space around it.
    let mut line = craft_geom::BezPath::new();
    line.move_to((0.0, 100.0));
    line.line_to((200.0, 100.0));
    let wide = Node::path(NodeId(4), PathData::from_bezpath(&line), Appearance::basic(Paint::None, green(), 200.0));
    let mut overlap = Node::group(NodeId(2), vec![Arc::new(square), Arc::new(wide)]);
    overlap.extras_mut().clip_intersect = true;
    overlap
}

/// The region that clip group `n` shows its art in once its own effects ran, as the canvas draws it.
fn drawn_region(n: &Node) -> Option<(craft_geom::BezPath, craft_geom::FillRule)> {
    let art = crate::evaluate_container(None, n).expect("the effects reshape the clip group");
    clip_outline(art.clipping_path().expect("a clipping path"))
}

/// An Outline Stroke effect on a clip group takes the 6 pt stroke of a path in a group that clips by
/// the overlap of its members, also around the path's fill, which an effect of its own makes larger,
/// where the clip group is drawn and where it is the clipping path of another one, on the canvas, in
/// an export and expanded. So it does after a Transform effect that copies the members.
#[test]
fn a_clip_groups_outline_stroke_takes_the_strokes_of_paths_in_an_overlap_group() {
    // The overlap is then measured by its region, as in the app, and not by the boxes of the members.
    vectorcraft_doc::hit::set_clip_region(crate::reshaped_clip_outline);
    let outline = || fx("path.outlineStroke", json!({}));
    let copied = vec![fx("distort.transform", json!({"moveH": 200, "copies": 1})), outline()];
    for (what, effects, dx) in [("Outline Stroke", vec![outline()], 0.0), ("Outline Stroke of a copy", copied, 200.0)] {
        let mut group = clip_group(10, stroked_overlap());
        group.appearance.effects = effects;
        let regions = [
            ("drawn", drawn_region(&group)),
            ("as a clipping path", clip_outline(&group)),
            ("as an exported clipping path", clip_outline(&exported_clip(&group).1)),
            ("as an expanded clipping path", clip_outline(&expanded_clip(&group).expect("it has an effect"))),
        ];
        for (place, region) in regions {
            let (region, _) = region.expect("a region");
            // The larger fill's left edge is at 40, so a stroke 6 pt wide covers 37 to 43.
            let inside = [36.0, 38.0, 42.0, 44.0].map(|x| region.winding((x + dx, 100.0).into()) != 0);
            assert_eq!(inside, [false, true, true, false], "{what}, {place}");
        }
    }
}

/// A clip group that clips by the overlap of its members adds that overlap, not each of them, to the
/// region of a group or layer it is a member of, and to the overlap of a group that clips by one.
#[test]
fn a_member_that_clips_by_an_overlap_adds_its_overlap() {
    vectorcraft_doc::hit::set_clip_region(crate::reshaped_clip_outline);
    let mut overlap = overlapping_squares();
    overlap.extras_mut().clip_intersect = true;
    let member = Arc::new(clip_group(10, overlap));
    // The squares overlap from 100 to 150, and this square lies right of both.
    let part = |x: f64| Arc::new(Node::path(NodeId(21), shapes::rectangle(Rect::new(x, 50.0, x + 100.0, 150.0)), Appearance::default()));
    let union = Node::group(NodeId(20), vec![member.clone(), part(250.0)]);
    let want = Rect::new(100.0, 50.0, 350.0, 150.0);
    assert_extent(extent(&union), (want, 15_000.0), "with a square beside it");
    assert_eq!(union.clip_box(None).map(|b| b.round()), Some(want), "its box");
    // Its plain shapes, which Outline mode clicks by, and what text wraps around.
    let area = union.clip_area(None);
    let shown = |x: f64| area.holds(&|shapes| shapes.iter().any(|(shape, _)| shape.contains((x, 100.0).into())));
    assert_eq!([75.0, 125.0, 175.0, 300.0].map(shown), [false, true, false, true], "the plain shapes");
    let wrapping = Node::new(NodeId(30), NodeKind::Group { children: vec![Arc::new(union.clone()), part(0.0)], clip: true });
    let boxes = |members: Vec<PathData>| members.iter().filter_map(|m| m.bounds()).map(|b| b.round()).collect::<Vec<_>>();
    let around = [Rect::new(100.0, 50.0, 150.0, 150.0), Rect::new(250.0, 50.0, 350.0, 150.0)];
    assert_eq!(boxes(vectorcraft_doc::text::wrap_members(&wrapping)), around, "text around the clip group");
    assert_eq!(boxes(vectorcraft_doc::text::clipping_wrap_members(&Arc::new(union.clone()))), around, "text around the clipping path");
    let mut both = Node::group(NodeId(20), vec![member, part(120.0)]);
    both.extras_mut().clip_intersect = true;
    assert_extent(extent(&both), (Rect::new(120.0, 50.0, 150.0, 150.0), 3_000.0), "in the overlap with a square");
    let members = vectorcraft_doc::text::clipping_wrap_members(&Arc::new(both));
    assert_eq!(members.len(), 1, "one text wrap member for the overlap");
    assert_eq!(boxes(members), [Rect::new(120.0, 50.0, 150.0, 150.0)], "text around the overlap");
}

/// The copies that a Transform effect makes of a clip group show where the members of its clipping
/// path overlapped, and a copy of one member does not clip the other member: where the clip group is
/// drawn, where it or a group around it is a clipping path, and where each copy carries a feather.
#[test]
fn copies_of_a_clip_group_that_clips_by_an_overlap_do_not_clip_each_other() {
    vectorcraft_doc::hit::set_clip_region(crate::reshaped_clip_outline);
    let copies = |by: f64| fx("distort.transform", json!({"moveH": by, "copies": 1}));
    let mut overlap = overlapping_squares();
    overlap.extras_mut().clip_intersect = true;
    let mut group = clip_group(10, overlap);
    let mut around = Node::group(NodeId(20), vec![Arc::new(group.clone())]);
    around.appearance.effects = vec![copies(80.0)];
    let mut feathered = group.clone();
    feathered.appearance.effects = vec![fx("stylize.feather", json!({"radius": 5})), copies(80.0)];
    group.appearance.effects = vec![copies(80.0)];
    // The squares overlap from 100 to 150, and the copy of the overlap runs from 180 to 230.
    let want = (Rect::new(100.0, 50.0, 230.0, 150.0), 10_000.0);
    let (drawn, _) = drawn_region(&group).expect("a region");
    assert_extent((drawn.bounding_box(), drawn.area().abs()), want, "drawn");
    for (what, clip) in [("the clip group", &group), ("a group around it", &around), ("with a feather", &feathered)] {
        assert_extent(extent(clip), want, &format!("{what} as a clipping path"));
    }
    assert_extent(extent(&exported_clip(&group).1), want, "as an exported clipping path");

    // Squares that lie apart show nothing, although the copy of the first one lands on the second.
    let part = |id, x: f64| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 50.0, x + 20.0, 70.0)), Appearance::default()));
    let mut apart = Node::group(NodeId(2), vec![part(3, 50.0), part(4, 100.0)]);
    apart.extras_mut().clip_intersect = true;
    let mut group = clip_group(10, apart);
    group.appearance.effects = vec![copies(50.0)];
    assert!(drawn_region(&group).is_none(), "drawn");
    assert!(clip_outline(&group).is_none(), "as a clipping path");
}

/// A Transform effect of a clip group copies a clip group in the overlap group that clips it, also when that one
/// clips by members that do not overlap yet.
#[test]
fn a_clip_group_whose_clipping_members_do_not_overlap_yet_is_copied() {
    vectorcraft_doc::hit::set_clip_region(crate::reshaped_clip_outline);
    // Without an effect of its own on a member, the overlap is measured by its region and not by the boxes of
    // the members.
    let mut clip = stroked_overlap();
    let square = Arc::make_mut(&mut clip.children_mut().unwrap()[0]);
    square.appearance.fill_mut().unwrap().effects.clear();
    let mut overlap = Node::group(NodeId(5), vec![Arc::new(clip_group(10, clip))]);
    overlap.extras_mut().clip_intersect = true;
    assert!(overlap.geometric_bounds().is_none(), "the members of the inner clipping path have no overlap");
    let mut group = clip_group(12, overlap);
    group.appearance.effects.push(fx("distort.transform", json!({"moveH": 200, "copies": 1})));
    let art = crate::evaluate_container(None, &group).expect("the effect copies the clip group");
    // The square of the overlap is from 50 to 150, and that of its copy from 250 to 350.
    let mut squares: Option<Rect> = None;
    art.clipping_path().expect("a clipping path").walk(&mut |n| {
        if n.id == NodeId(3) {
            squares = craft_geom::union_opt(squares, n.geometric_bounds());
        }
    });
    let squares = squares.expect("the square");
    assert!(squares.width() > 250.0, "{squares:?}");
}

/// Two overlapping squares, (50, 50) to (150, 150) and (100, 50) to (200, 150), as a group.
fn overlapping_squares() -> Node {
    let square = |id: u64, x: f64, color: Color| {
        Arc::new(Node::path(
            NodeId(id),
            shapes::rectangle(Rect::new(x, 50.0, x + 100.0, 150.0)),
            Appearance::basic(Paint::solid(color), Paint::None, 0.0),
        ))
    };
    Node::group(NodeId(2), vec![square(3, 50.0, Color::BLACK), square(4, 100.0, Color::rgb(1.0, 1.0, 0.0))])
}

/// A clipping path that is a group with a Pathfinder effect, or a compound shape, clips by the shapes
/// the operation leaves, on the canvas and in an export, whatever the group clips by without it.
#[test]
fn a_pathfinder_result_is_the_region_a_clipping_path_clips_to() {
    let left = (Rect::new(50.0, 50.0, 100.0, 150.0), 5000.0);
    let mut effect = overlapping_squares();
    effect.appearance.effects.push(fx("pathfinder.subtract", json!({})));
    let mut overlap = effect.clone();
    overlap.extras_mut().clip_intersect = true;
    let mut compound = overlapping_squares();
    compound.extras_mut().compound_shape = true;
    if let Some(ch) = compound.children_mut() {
        Arc::make_mut(&mut ch[1]).extras_mut().shape_mode = vectorcraft_doc::ShapeMode::Subtract;
    }
    let nested = Node::group(NodeId(5), vec![Arc::new(effect.clone())]);
    // The geometry effect of the group reshapes the result.
    let mut moved = effect.clone();
    moved.appearance.effects.push(fx("distort.transform", json!({"moveV": 10})));
    let down = (Rect::new(50.0, 60.0, 100.0, 160.0), 5000.0);
    // A member's own geometry effect applies before the operation.
    let mut member = effect.clone();
    if let Some(ch) = member.children_mut() {
        Arc::make_mut(&mut ch[1]).appearance.effects.push(fx("distort.transform", json!({"moveH": 20})));
    }
    let wider = (Rect::new(50.0, 50.0, 120.0, 150.0), 7000.0);
    // A Shaper group's first member holds its original shapes, which take no part.
    let mut shaper = effect.clone();
    if let Some(ch) = shaper.children_mut() {
        ch.insert(0, Arc::new(Node::path(NodeId(6), shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 300.0)), Appearance::default())));
    }
    shaper.extras_mut().shaper = Some(Box::default());
    for (what, clip, want) in [
        ("effect on a Shaper group", shaper, left),
        ("effect", effect, left),
        ("effect on a group that clips by its overlap", overlap, left),
        ("compound shape", compound, left),
        ("effect on a nested group", nested, left),
        ("effect before a Transform effect", moved, down),
        ("effect after a member's Transform effect", member, wider),
    ] {
        assert_extent(extent(&clip), want, &format!("{what}, on the canvas"));
        assert_extent(extent(&exported_clip(&clip).1), want, &format!("{what}, exported"));
        let expanded = expanded_clip(&clip).unwrap_or_else(|| clip.clone());
        assert_extent(extent(&expanded), want, &format!("{what}, expanded"));
    }
    // A hidden effect leaves the members' union.
    let mut hidden = overlapping_squares();
    hidden.appearance.effects.push(Effect { visible: false, ..fx("pathfinder.subtract", json!({})) });
    assert_extent(extent(&hidden), (Rect::new(50.0, 50.0, 200.0, 150.0), 15000.0), "a hidden effect");
}

/// A Pathfinder effect and a compound shape in the source of a repeat shape the region the repeat
/// clips to, on the canvas and in an export.
#[test]
fn a_pathfinder_operation_in_a_clipping_repeat_shapes_its_region() {
    use vectorcraft_doc::{RepeatKind, RepeatSpec};

    let mut effect = overlapping_squares();
    effect.appearance.effects.push(fx("pathfinder.subtract", json!({})));
    let mut compound = overlapping_squares();
    compound.extras_mut().compound_shape = true;
    if let Some(ch) = compound.children_mut() {
        Arc::make_mut(&mut ch[1]).extras_mut().shape_mode = vectorcraft_doc::ShapeMode::Subtract;
    }
    for (what, source) in [("effect", effect), ("compound shape", compound)] {
        let mut spec = RepeatSpec::grid(vec![Arc::new(source)], 20.0, 20.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut spec.kind else { panic!("a grid") };
        (*rows, *cols) = (1, 1);
        let clip = Node::new(NodeId(7), NodeKind::Repeat(spec));
        let want = (Rect::new(50.0, 50.0, 100.0, 150.0), 5000.0);
        assert_extent(extent(&clip), want, &format!("{what}, on the canvas"));
        assert_extent(extent(&exported_clip(&clip).1), want, &format!("{what}, exported"));
    }
}

/// A symbol instance in a clipping path adds nothing to the region, so it takes no part in a
/// Pathfinder effect there: the square stays whole on the canvas and in an export.
#[test]
fn a_symbol_instance_takes_no_part_in_a_clipping_groups_pathfinder_effect() {
    let [square, front] = <[Arc<Node>; 2]>::try_from(overlapping_squares().children().unwrap().clone()).unwrap();
    let instance = Node::new(NodeId(5), NodeKind::SymbolInstance { symbol: "Front".into(), xf: craft_geom::Affine::IDENTITY });
    let mut clip = Node::group(NodeId(2), vec![square, Arc::new(instance)]);
    clip.appearance.effects.push(fx("pathfinder.subtract", json!({})));
    let mut d = Document::new(400.0, 400.0);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Front".into(), art: front });
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, clip_group(1, clip.clone())).unwrap();
    let whole = (Rect::new(50.0, 50.0, 150.0, 150.0), 10000.0);
    assert_extent(extent(&clip), whole, "on the canvas");
    assert_extent(extent(&baked_clip(&d)), whole, "exported");
}

/// A Pathfinder effect on a clipping group takes only the glyphs of area type, even with a geometry effect.
#[test]
fn a_painted_type_frame_takes_no_part_in_a_clipping_groups_pathfinder_effect() {
    let (frame, around) = (Rect::new(0.0, 0.0, 300.0, 100.0), Rect::new(-20.0, -20.0, 320.0, 120.0));
    for offset in [false, true] {
        let mut area = painted_type(4, true, false);
        if let NodeKind::Text(t) = &mut area.kind {
            t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(frame) };
            t.type_path_paint = Some(Box::new(Appearance::basic(blue(), Paint::None, 0.0)));
        }
        if offset {
            area.appearance.effects.push(fx("path.offsetPath", json!({"offset": 1})));
        }
        let glyph_area = extent(&area).1;
        assert!(glyph_area > 0.0 && glyph_area < 15000.0, "the glyphs cover {glyph_area}");
        let back = Node::path(NodeId(3), shapes::rectangle(around), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let mut clip = Node::group(NodeId(2), vec![Arc::new(back), Arc::new(area)]);
        clip.appearance.effects.push(fx("pathfinder.subtract", json!({})));
        let want = (around, 47600.0 - glyph_area);
        assert_extent(extent(&clip), want, "on the canvas");
        assert_extent(extent(&exported_clip(&clip).1), want, "exported");
    }
}

/// The painted frame of hidden clipping type becomes hidden art when the clipping path expands, whether
/// its characters paint or not.
#[test]
fn expanding_a_clip_group_keeps_the_frame_of_hidden_type_hidden() {
    let red = Paint::solid(Color::rgb8(210, 30, 40));
    for characters in [false, true] {
        let mut area = painted_type(4, characters, false);
        if let NodeKind::Text(t) = &mut area.kind {
            t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 100.0)) };
            t.type_path_paint = Some(Box::new(Appearance::basic(red.clone(), Paint::None, 0.0)));
        }
        area.visible = false;
        let expanded = crate::expand_clipping(&clip_group(1, area)).expect("the clipping path expands");
        let mut frames = vec![];
        expanded.walk(&mut |n| {
            if n.path_data().is_some() && n.appearance.items.iter().any(|i| i.paint() == &red) {
                frames.push(n.visible);
            }
        });
        assert_eq!(frames, [false], "characters that paint: {characters}");
    }
}

/// The character strokes of stretched type, which are outlined as filled paths beside the glyphs, take
/// no part in a Pathfinder effect on a clipping group, even with a geometry effect on the type and
/// with the type in a group inside.
#[test]
fn the_strokes_of_stretched_type_take_no_part_in_a_clipping_groups_pathfinder_effect() {
    for (offset, nested) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut stretched = painted_type(4, true, true);
        if let NodeKind::Text(t) = &mut stretched.kind {
            t.xf = craft_geom::Affine::scale_non_uniform(2.0, 1.0) * t.xf;
        }
        if offset {
            stretched.appearance.effects.push(fx("path.offsetPath", json!({"offset": 1})));
        }
        let (glyphs, glyph_area) = extent(&stretched);
        assert!(glyph_area > 0.0, "the glyphs cover {glyph_area}");
        let around = glyphs.inflate(20.0, 20.0);
        let back = Node::path(NodeId(3), shapes::rectangle(around), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let front = if nested { Node::group(NodeId(5), vec![Arc::new(stretched)]) } else { stretched };
        let mut clip = Node::group(NodeId(2), vec![Arc::new(back), Arc::new(front)]);
        clip.appearance.effects.push(fx("pathfinder.subtract", json!({})));
        let want = (around, around.area() - glyph_area);
        let case = format!("offset {offset}, nested {nested}");
        assert_extent(extent(&clip), want, &format!("on the canvas, {case}"));
        assert_extent(extent(&exported_clip(&clip).1), want, &format!("exported, {case}"));
    }
}

/// Type without geometry effects takes part in a Pathfinder effect on a clipping group as the shapes
/// it clips by alone: without its underline and its color glyphs, and projected onto its plane.
#[test]
fn type_takes_part_in_a_clipping_groups_pathfinder_effect_by_the_glyphs_it_clips_by() {
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colr_family, colr_font};
    vectorcraft_text::FontDb::global().add_font(colr_font(false).expect("the test font builds"));
    let with_runs = |change: &dyn Fn(&mut vectorcraft_doc::TextRun)| {
        let mut n = painted_type(4, true, true);
        if let NodeKind::Text(t) = &mut n.kind {
            t.runs.iter_mut().for_each(change);
        }
        n
    };
    let underlined = with_runs(&|r| r.style.underline = true);
    let color = with_runs(&|r| {
        r.text = format!("{COLOUR_CHAR}I");
        (r.style.font_family, r.style.font_style) = (colr_family(false).into(), "Regular".into());
    });
    let mut projected = painted_type(4, true, true);
    let mut attachment = vectorcraft_doc::PerspectiveAttachment::new("left", 0.0);
    attachment.projection = Some([1.0, 0.2, 40.0, 0.1, 1.0, 12.0, 0.002, 0.001, 1.0]);
    projected.extras_mut().perspective = Some(Box::new(attachment));
    for (case, front) in [("underlined", underlined), ("a color glyph", color), ("projected", projected)] {
        let (glyphs, glyph_area) = extent(&front);
        assert!(glyph_area > 0.0, "{case}: the glyphs cover {glyph_area}");
        let around = glyphs.inflate(20.0, 20.0);
        let back = Node::path(NodeId(3), shapes::rectangle(around), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let mut clip = Node::group(NodeId(2), vec![Arc::new(back), Arc::new(front)]);
        clip.appearance.effects.push(fx("pathfinder.subtract", json!({})));
        let want = (around, around.area() - glyph_area);
        assert_extent(extent(&clip), want, &format!("on the canvas, {case}"));
        assert_extent(extent(&exported_clip(&clip).1), want, &format!("exported, {case}"));
    }
}

/// A Pathfinder effect on clipping type does nothing: the type clips by the letters of all its runs,
/// as its geometry effect reshapes them, where Subtract would leave the first run alone.
#[test]
fn a_pathfinder_effect_on_clipping_type_leaves_its_letters_apart() {
    let mut clip = painted_type(4, true, false);
    if let NodeKind::Text(t) = &mut clip.kind {
        let first = t.runs[0].style.clone();
        t.runs = vec![vectorcraft_doc::TextRun::new("II", first.clone()), vectorcraft_doc::TextRun::new("II", first)];
    }
    clip.appearance.effects.push(fx("path.offsetPath", json!({"offset": 1})));
    let want = extent(&clip);
    clip.appearance.effects.push(fx("pathfinder.subtract", json!({})));
    assert_extent(extent(&clip), want, "clipping type");
}

/// Type with a geometry effect clips to the region of its glyph outlines, as it does without the
/// effect: the art of its color glyphs is no part of it.
#[test]
fn color_glyph_art_adds_nothing_to_the_region_of_type_with_a_geometry_effect() {
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colr_family, colr_font};
    vectorcraft_text::FontDb::global().add_font(colr_font(false).expect("the test font builds"));
    let mut plain = painted_type(4, true, false);
    if let NodeKind::Text(t) = &mut plain.kind {
        for r in &mut t.runs {
            r.text = format!("{COLOUR_CHAR}I");
            (r.style.font_family, r.style.font_style) = (colr_family(false).into(), "Regular".into());
        }
    }
    let mut moved = plain.clone();
    moved.appearance.effects.push(fx("distort.transform", json!({"moveH": 30.0})));
    let paths = |n: &Node| n.children().unwrap().iter().filter(|c| matches!(c.kind, NodeKind::Path { .. })).count();
    let runs = crate::clipping_text_runs(&moved).unwrap();
    assert_eq!((paths(&runs), runs.children().unwrap().len()), (1, 1), "the outlines of the run alone");
    let doc = Document::new(400.0, 400.0);
    let art = crate::clipping_type_art(&moved, &doc.inline_bounds(), |_| Ok::<_, ()>(())).unwrap().unwrap();
    assert_eq!((paths(&art), art.children().unwrap().len()), (1, 1), "the outlines of the run alone");
    let (region, area) = extent(&plain);
    assert_extent(extent(&moved), (region + craft_geom::Vec2::new(30.0, 0.0), area), "with the effect");
}

/// Clipping type clips by its glyphs alone: its underline, its strikethrough and the art of its color
/// glyphs widen the region neither in an envelope that bends nothing nor under an offset of 0.1 pt,
/// on the canvas and in an export.
#[test]
fn clipping_type_has_one_region_flat_in_an_envelope_and_under_an_effect() {
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colr_family, colr_font};
    vectorcraft_text::FontDb::global().add_font(colr_font(false).expect("the test font builds"));
    let enveloped = |text: &Node| {
        Node::new(
            NodeId(10),
            NodeKind::Envelope {
                content: vec![Arc::new(clip_group(2, text.clone()))],
                kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                frame: Box::new(craft_geom::Affine::IDENTITY),
                options: EnvelopeOptions::default(),
                fidelity: 50.0,
                editing: false,
            },
        )
    };
    let offset = |text: &Node| {
        let mut n = text.clone();
        n.appearance.effects.push(fx("path.offsetPath", json!({"offset": 0.1})));
        n
    };
    let with_runs = |change: &dyn Fn(&mut vectorcraft_doc::TextRun)| {
        let mut n = painted_type(3, false, false);
        if let NodeKind::Text(t) = &mut n.kind {
            t.runs.iter_mut().for_each(change);
        }
        n
    };
    let plain = with_runs(&|_| {});
    let barred = with_runs(&|r| (r.style.underline, r.style.strikethrough) = (true, true));
    let color = with_runs(&|r| {
        r.text = format!("{COLOUR_CHAR}I");
        (r.style.font_family, r.style.font_style) = (colr_family(false).into(), "Regular".into());
    });
    let letters = extent(&plain);
    assert_extent(extent(&barred), letters, "underlined and struck through, flat");
    assert_extent(extent(&offset(&barred)), extent(&offset(&plain)), "underlined and struck through, offset");
    for (what, text, want) in [("underlined and struck through", &barred, letters), ("a color glyph", &color, extent(&color))] {
        let mut d = Document::new(400.0, 400.0);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, enveloped(text)).unwrap();
        // An export expands the envelope that its bake leaves live.
        let exported = bake_document(&d).unwrap_or_else(|| d.clone());
        let exported = crate::expand_live_deep(Some(&exported), &exported.layers[0].children().unwrap()[0]);
        let canvas = crate::expanded_live_group(Some(&d), &enveloped(text));
        for (output, art) in [("on the canvas", canvas), ("in an export", exported)] {
            let clip = &art.children().unwrap()[0];
            assert!(clip.clips(), "{what} {output}: the envelope's art is the clip group");
            assert_extent(extent(&clip.children().unwrap()[0]), want, &format!("{what}, in an envelope {output}"));
        }

        // The region grows by the offset on each side, and no farther.
        let grown = want.0.inflate(0.1, 0.1);
        let text = offset(text);
        for (output, (got, _)) in [("on the canvas", extent(&text)), ("in an export", extent(&exported_clip(&text).1))] {
            let past = [(got.x0, grown.x0), (got.y0, grown.y0), (got.x1, grown.x1), (got.y1, grown.y1)].map(|(a, b)| (a - b).abs());
            assert!(past.into_iter().fold(0.0, f64::max) < 0.05, "{what}, with an offset {output}: {got:?}, want {grown:?}");
        }
    }
}

/// An Outline Stroke effect without a width gives clipping type the region of its characters'
/// strokes, 2 pt wide here, in print artwork as on the canvas, and the print outlines paint nothing.
#[test]
fn print_outlines_of_clipping_type_keep_the_stroke_that_outline_stroke_takes() {
    let doc = Document::new(400.0, 400.0);
    let mut even = painted_type(4, true, true);
    even.appearance.effects.push(fx("path.outlineStroke", json!({})));
    let mut uneven = even.clone();
    if let NodeKind::Text(t) = &mut uneven.kind {
        t.xf = craft_geom::Affine::scale_non_uniform(1.0, 1.5) * t.xf;
    }
    // On type placed unevenly the effect takes its own 1 pt, on the canvas as well.
    for (case, text, strokes) in [("even", even, 1), ("uneven", uneven, 0)] {
        let art = crate::clipping_type_art(&text, &doc.inline_bounds(), |_| Ok::<_, ()>(())).unwrap().unwrap();
        let mut kept = 0;
        art.walk(&mut |n| {
            assert!(!n.appearance.items.iter().any(crate::paints), "{case}: {n:?}");
            kept += n.appearance.items.iter().filter(|i| matches!(i, vectorcraft_doc::AppearanceItem::Stroke(s) if !s.paint.is_none())).count();
        });
        assert_eq!(kept, strokes, "{case}");
        let runs = crate::clipping_text_runs(&text).unwrap();
        let [art, runs] = [art, runs].map(|mut n| {
            n.appearance.effects = text.appearance.effects.clone();
            extent(&n)
        });
        assert_extent(art, runs, case);
    }
}

/// The fill of clipping type with an Outline Stroke effect without a width covers the region the
/// type clips to, 6 pt strokes here, or 1 pt for type placed unevenly, on the canvas and in an export.
#[test]
fn the_fill_of_clipping_type_covers_the_region_that_outline_stroke_gives() {
    let mut even = painted_type(4, true, true);
    if let NodeKind::Text(t) = &mut even.kind {
        t.runs[0].style.stroke_width = 6.0;
    }
    let letters = bounds(&even);
    even.appearance.effects.push(fx("path.outlineStroke", json!({})));
    assert!(bounds(&even).width() > letters.width() + 5.0, "the region takes the 6 pt strokes");
    let mut uneven = even.clone();
    if let NodeKind::Text(t) = &mut uneven.kind {
        t.xf = craft_geom::Affine::scale_non_uniform(1.0, 1.5) * t.xf;
    }
    for (case, text) in [("even", even), ("uneven", uneven)] {
        let region = bounds(&text);
        let fill = text.clip_paint().fill.unwrap();
        let drawn = crate::reshape::reshape(None, &fill, None).unwrap();
        assert!(paints(&drawn, true) && !paints(&drawn, false), "{case}: only the fill paints: {drawn:?}");
        let drawn = drawn.geometric_bounds().unwrap();
        assert!(near_rect(drawn, region), "{case}: the fill covers {drawn:?}, the region is {region:?}");

        let mut doc = Document::new(400.0, 400.0);
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), 0, clip_group(2, text)).unwrap();
        let baked = bake_document(&doc).unwrap();
        let (exported, fill, ..) = painted_clip(&baked.layers[0]).unwrap();
        assert!(near_rect(exported, region), "{case}: the exported region is {exported:?}, want {region:?}");
        assert!(near_rect(fill.unwrap(), region), "{case}: the exported fill covers {fill:?}, the region is {region:?}");
    }
}

/// The fill of clipping type with a Warp measured with its strokes, 20 pt wide here on the characters or
/// on the type itself, covers the region the type clips to, on the canvas, in print artwork and in an
/// export. Type placed unevenly is measured without strokes in both.
#[test]
fn the_fill_of_clipping_type_covers_the_region_of_a_stroke_measured_warp() {
    let warp = |measured: bool| fx("warp.arc", json!({"bend": 50, "version": 1, "strokeBounds": measured}));
    let mut characters = painted_type(4, true, true);
    if let NodeKind::Text(t) = &mut characters.kind {
        t.runs[0].style.stroke_width = 20.0;
    }
    let mut object = painted_type(4, true, false);
    object.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(green(), 20.0)));
    let doc = Document::new(400.0, 400.0);
    for (case, plain, uneven) in [
        ("characters", &characters, false),
        ("the type", &object, false),
        ("characters placed unevenly", &characters, true),
        ("type placed unevenly", &object, true),
    ] {
        let [text, outline] = [true, false].map(|measured| {
            let mut n = plain.clone();
            n.appearance.effects.push(warp(measured));
            if let NodeKind::Text(t) = &mut n.kind
                && uneven
            {
                t.xf = craft_geom::Affine::scale_non_uniform(1.0, 1.5) * t.xf;
            }
            n
        });
        let region = bounds(&text);
        assert_eq!(near_rect(region, bounds(&outline)), uneven, "{case}: strokes count only on type placed evenly");
        let fill = text.clip_paint().fill.unwrap();
        let drawn = crate::reshape::reshape(None, &fill, None).unwrap().geometric_bounds().unwrap();
        assert!(near_rect(drawn, region), "{case}: the fill covers {drawn:?}, the region is {region:?}");
        let print = crate::clipping_type_art(&text, &doc.inline_bounds(), |_| Ok::<_, ()>(())).unwrap().unwrap();
        let glyphs = crate::reshape::clipping_glyph_region(&text).unwrap();
        for (what, mut art) in [("print", print), ("live art", glyphs)] {
            art.appearance.effects = text.appearance.effects.clone();
            let got = bounds(&art);
            assert!(near_rect(got, region), "{case}: the region in {what} is {got:?}, want {region:?}");
        }

        let mut doc = Document::new(400.0, 400.0);
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), 0, clip_group(2, text)).unwrap();
        let baked = bake_document(&doc).unwrap();
        let (exported, fill, ..) = painted_clip(&baked.layers[0]).unwrap();
        assert!(near_rect(exported, region), "{case}: the exported region is {exported:?}, want {region:?}");
        assert!(near_rect(fill.unwrap(), region), "{case}: the exported fill covers {fill:?}, the region is {region:?}");
    }
}

/// A Pathfinder effect past its evaluation limit leaves a clipping group as it is: the group still
/// clips by its members' overlap.
#[test]
fn a_pathfinder_effect_past_its_limit_leaves_the_clipping_group_as_it_is() {
    // Squares one inside another: every two of the 200 overlap, more pairs than the limit.
    let count = 200;
    assert!(count * (count - 1) / 2 > crate::group::PATHFINDER_MAX_OVERLAPS);
    let squares = (0..count)
        .map(|i| {
            let inset = 0.1 * i as f64;
            let square = shapes::rectangle(Rect::new(50.0 + inset, 50.0 + inset, 150.0 - inset, 150.0 - inset));
            Arc::new(Node::path(NodeId(1000 + i as u64), square, Appearance::default()))
        })
        .collect();
    let mut clip = Node::group(NodeId(2), squares);
    clip.extras_mut().clip_intersect = true;
    clip.appearance.effects.push(fx("pathfinder.add", json!({})));
    let innermost = (Rect::new(69.9, 69.9, 130.1, 130.1), 60.2 * 60.2);
    assert_extent(extent(&clip), innermost, "on the canvas");
    assert_extent(extent(&exported_clip(&clip).1), innermost, "exported");
}

/// The own fill of a group in a clipping path with a Pathfinder effect adds nothing to the region,
/// where an effect moves the member that the fill paints: at any depth of groups.
#[test]
fn a_nested_groups_own_fill_adds_nothing_to_a_pathfinder_clip_region() {
    let NodeKind::Group { children, .. } = overlapping_squares().kind else { panic!("a group") };
    let [back, front] = children.as_slice() else { panic!("two squares") };
    let mut moved = (**front).clone();
    moved.appearance.effects.push(fx("distort.transform", json!({"moveV": 100})));
    let mut filled = Node::group(NodeId(5), vec![Arc::new(moved)]);
    filled.appearance = Appearance::basic(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), Paint::None, 0.0).into();
    let deeper = Node::group(NodeId(6), vec![Arc::new(filled.clone())]);
    for n in [filled, deeper] {
        let mut clip = Node::group(NodeId(2), vec![back.clone(), Arc::new(n)]);
        clip.appearance.effects.push(fx("pathfinder.add", json!({})));
        // The squares from (50, 50) to (150, 150) and from (100, 150) to (200, 250), without the one
        // from (100, 50) to (200, 150) that the fill paints.
        let want = (Rect::new(50.0, 50.0, 200.0, 250.0), 20_000.0);
        assert_extent(extent(&clip), want, "on the canvas");
        assert_extent(extent(&exported_clip(&clip).1), want, "exported");
    }
}

/// Divide with Remove Unpainted Artwork on a nested group in such a clipping path keeps the piece of a
/// member without a fill when the group has a fill of its own, at any depth of groups. Without a fill
/// of the group, the piece adds nothing to the region.
#[test]
fn a_nested_divide_keeps_the_pieces_its_groups_own_fill_paints_in_a_clip_region() {
    let NodeKind::Group { children, .. } = overlapping_squares().kind else { panic!("a group") };
    let [back, front] = children.as_slice() else { panic!("two squares") };
    let mut unfilled = (**front).clone();
    unfilled.appearance.items.clear();
    for own_fill in [true, false] {
        let mut divided = Node::group(NodeId(5), vec![Arc::new(unfilled.clone())]);
        if own_fill {
            divided.appearance = Appearance::basic(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), Paint::None, 0.0).into();
        }
        divided.appearance.effects.push(fx("pathfinder.divide", json!({"removeUnpainted": true})));
        let deeper = Node::group(NodeId(6), vec![Arc::new(divided.clone())]);
        for n in [divided, deeper] {
            let mut clip = Node::group(NodeId(2), vec![back.clone(), Arc::new(n)]);
            clip.appearance.effects.push(fx("pathfinder.add", json!({})));
            // The squares from (50, 50) to (150, 150) and from (100, 50) to (200, 150), or the first one.
            let right = if own_fill { 200.0 } else { 150.0 };
            let want = (Rect::new(50.0, 50.0, right, 150.0), (right - 50.0) * 100.0);
            assert_extent(extent(&clip), want, &format!("on the canvas, own fill {own_fill}"));
            assert_extent(extent(&exported_clip(&clip).1), want, &format!("exported, own fill {own_fill}"));
        }
    }
}

/// Divide with Remove Unpainted Artwork in such a clipping path keeps the pieces of the members that
/// the own fill of a plain group in it paints, and still leaves out the pieces beside them that nothing
/// paints. A member that an effect gives another shape is not what the fill paints.
#[test]
fn a_divide_around_a_filled_group_keeps_the_pieces_its_fill_paints_in_a_clip_region() {
    let NodeKind::Group { children, .. } = overlapping_squares().kind else { panic!("a group") };
    let [back, front] = children.as_slice() else { panic!("two squares") };
    let mut unfilled = (**front).clone();
    unfilled.appearance.items.clear();
    let group = |id: u64, members: Vec<Node>| Node::group(NodeId(id), members.into_iter().map(Arc::new).collect());
    let with = |mut n: Node, e: Effect| {
        n.appearance.effects.push(e);
        n
    };
    let filled = |mut n: Node| {
        n.appearance = Appearance::basic(green(), Paint::None, 0.0).into();
        n
    };
    let divide = || fx("pathfinder.divide", json!({"removeUnpainted": true}));
    let outline = || fx("pathfinder.outline", json!({"removeUnpainted": true}));
    let bare_at = |id: u64, x: f64| Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 50.0, x + 100.0, 150.0)), Appearance::default());
    let bare = |id: u64| bare_at(id, 300.0);
    // `n` beside a square that nothing paints in a group with Divide, behind it the black square.
    let around = |n: Node| with(group(2, vec![(**back).clone(), with(group(20, vec![n, bare(21)]), divide())]), fx("pathfinder.add", json!({})));

    let mut compound = Node::new(NodeId(6), NodeKind::Compound { children: vec![Arc::new(unfilled.clone())], rule: craft_geom::FillRule::NonZero });
    compound.appearance = Appearance::default().into();
    let mut compound_shape = group(6, vec![unfilled.clone()]);
    compound_shape.extras_mut().compound_shape = true;
    // The clipped square covers part of the clipping path.
    let clips = Node::new(NodeId(6), NodeKind::Group { children: vec![Arc::new(unfilled.clone()), Arc::new(bare_at(7, 150.0))], clip: true });
    let moved_over = with(bare_at(7, 300.0), fx("distort.transform", json!({"moveH": -150})));
    let mut shaper = group(6, vec![bare_at(7, 200.0), unfilled.clone()]);
    shaper.extras_mut().shaper = Some(Box::default());
    let mut moved_fill = filled(group(5, vec![unfilled.clone()]));
    for i in &mut moved_fill.appearance.items {
        if let vectorcraft_doc::AppearanceItem::Fill(f) = i {
            f.effects.push(fx("distort.transform", json!({"moveV": 100})));
        }
    }
    let mut two_fills = moved_fill.clone();
    two_fills.appearance.items.extend(filled(group(5, vec![])).appearance.items.clone());
    let member = |n: Node| filled(group(5, vec![n]));
    for (what, n, kept) in [
        ("a path", member(unfilled.clone()), true),
        ("a path in a group without a fill", group(5, vec![unfilled.clone()]), false),
        ("a path one group deeper", member(group(6, vec![unfilled.clone()])), true),
        ("a compound path", member(compound), true),
        ("a compound shape", member(compound_shape), true),
        ("a clip group, whose clipping path the fill paints", member(clips.clone()), true),
        ("a clip group with an effect that does not run on it", member(with(clips, divide())), true),
        ("a path under a moved one without a fill", filled(group(5, vec![unfilled.clone(), moved_over])), true),
        ("a Shaper group, without its original shapes", member(shaper), true),
        ("a moved path", member(with(unfilled.clone(), fx("distort.transform", json!({"moveV": 100})))), false),
        ("a group that leaves unpainted pieces out", member(with(group(6, vec![unfilled.clone()]), divide())), false),
        ("a group that leaves unpainted outlines out", member(with(group(6, vec![unfilled.clone()]), outline())), false),
        ("the filled group leaves unpainted outlines out", with(member(unfilled.clone()), outline()), false),
        ("a fill with an effect", moved_fill, false),
        ("a fill with an effect under a plain one", two_fills, true),
    ] {
        let clip = around(n);
        let right = if kept { 200.0 } else { 150.0 };
        let want = (Rect::new(50.0, 50.0, right, 150.0), (right - 50.0) * 100.0);
        assert_extent(extent(&clip), want, &format!("on the canvas, {what}"));
        assert_extent(extent(&exported_clip(&clip).1), want, &format!("exported, {what}"));
    }

    // With Add alone, the group's fill leaves the region as it is without the fill: that of the members'
    // own fills, which effects move off their paths.
    let with_moved_fills = |visible: bool| {
        let mut n = (**front).clone();
        let own = n.appearance.items.clone();
        n.appearance.items.extend(own);
        for (i, moved) in n.appearance.items.iter_mut().zip([100, 200]) {
            if let vectorcraft_doc::AppearanceItem::Fill(f) = i {
                f.visible = visible;
                f.effects.push(fx("distort.transform", json!({"moveV": moved})));
            }
        }
        n
    };
    for (what, members) in [
        ("two moved fills", vec![with_moved_fills(true)]),
        ("two hidden moved fills", vec![with_moved_fills(false)]),
        ("two moved fills over a path without a fill", vec![bare_at(7, 120.0), with_moved_fills(true)]),
    ] {
        let clip = |inner: Node| with(group(2, vec![(**back).clone(), inner]), fx("pathfinder.add", json!({})));
        let want = extent(&clip(group(5, members.clone())));
        let clip = clip(filled(group(5, members)));
        assert_extent(extent(&clip), want, &format!("on the canvas, {what}"));
        assert_extent(extent(&exported_clip(&clip).1), want, &format!("exported, {what}"));
    }

    // Type, against the same clipping path without Divide.
    let plain = with(group(2, vec![(**back).clone(), painted_type(6, true, false)]), fx("pathfinder.add", json!({})));
    let want = extent(&plain);
    assert!(want.0.x0 < 50.0, "the type reaches past the square: {:?}", want.0);
    for own_stroke in [false, true] {
        let mut bare_type = painted_type(6, false, false);
        if own_stroke {
            bare_type.appearance = Appearance::basic(Paint::None, blue(), 1.0).into();
        }
        let clip = around(member(bare_type));
        assert_extent(extent(&clip), want, &format!("on the canvas, type, own stroke {own_stroke}"));
        assert_extent(extent(&exported_clip(&clip).1), want, &format!("exported, type, own stroke {own_stroke}"));
    }

    // The clipping path's own Divide.
    let clip = with(group(2, vec![(**back).clone(), member(unfilled), bare(21)]), divide());
    let want = (Rect::new(50.0, 50.0, 200.0, 150.0), 15_000.0);
    assert_extent(extent(&clip), want, "on the canvas, the clipping path's Divide");
    assert_extent(extent(&exported_clip(&clip).1), want, "exported, the clipping path's Divide");
}

/// A Pathfinder operation that leaves nothing leaves nothing to clip by.
#[test]
fn an_empty_pathfinder_result_clips_everything_away() {
    let mut clip = overlapping_squares();
    if let Some(ch) = clip.children_mut() {
        Arc::make_mut(&mut ch[1]).appearance.effects.push(fx("distort.transform", json!({"moveH": 100})));
    }
    clip.appearance.effects.push(fx("pathfinder.intersect", json!({})));
    let nothing = |clip: &Node| clip_outline(clip).is_none_or(|(bp, _)| bp.elements().is_empty());
    assert!(nothing(&clip), "on the canvas");
    assert!(nothing(&exported_clip(&clip).1), "exported");
}

/// Crop Marks and 3D effects draw art in place of a clipping path or beside it: an export clips by
/// the clipping path's own region, as the canvas does, and still draws what the clipping path
/// paints, its fill inside the clip and its stroke outside.
#[test]
fn effects_that_draw_other_art_leave_the_exported_region_as_it_is() {
    let square = (Rect::new(50.0, 50.0, 150.0, 150.0), 10000.0);
    let (blue, green) = (Color::rgb(0.0, 0.0, 1.0), Color::rgb(0.0, 1.0, 0.0));
    let marks = || fx("cropMarks", json!({"style": "japanese"}));
    for (what, effect) in [
        ("Crop Marks", marks()),
        ("Extrude & Bevel", fx("threeD.extrude", json!({"depth": 60, "position": "isometricTop"}))),
        ("Revolve", fx("threeD.revolve", json!({}))),
    ] {
        for painted in [false, true] {
            let mut clip = clipping_path(2, vec![effect.clone()]);
            if painted {
                let items = Appearance::basic(Paint::solid(blue), Paint::solid(green), 4.0).items;
                clip.appearance.items = items;
            }
            for nested in [false, true] {
                // In a group, the clipping path paints nothing.
                let clip = if nested { Node::group(NodeId(5), vec![Arc::new(clip.clone())]) } else { clip.clone() };
                let what = format!("{what}, painted {painted}, nested {nested}");
                assert_extent(extent(&clip), square, &format!("{what}, on the canvas"));
                assert_extent(extent(&exported_clip(&clip).1), square, &format!("{what}, exported"));
            }
        }
    }
    // What a clipping path with Crop Marks paints.
    let mut clip = clipping_path(2, vec![marks()]);
    clip.appearance.items = Appearance::basic(Paint::solid(blue), Paint::solid(green), 4.0).items;
    fn painted(n: &Node, inside: bool, out: &mut Vec<(Option<Color>, Option<Color>, bool)>) {
        out.push((n.appearance.fill_paint().color(), n.appearance.stroke_paint().color(), inside));
        for c in n.children().into_iter().flatten() {
            painted(c, inside || n.clips(), out);
        }
    }
    let (baked, _) = exported_clip(&clip);
    let mut out = vec![];
    for l in &baked.layers {
        painted(l, false, &mut out);
    }
    assert!(out.iter().any(|(fill, _, inside)| *fill == Some(blue) && *inside), "the fill paints inside the clip: {out:?}");
    assert!(out.iter().any(|(_, stroke, inside)| *stroke == Some(green) && !*inside), "the stroke paints over it: {out:?}");
}

/// Art that the members of a clipping group, or the objects a live object holds, draw beside their
/// own shapes is not part of the exported region: the shape an image's fill paints, the outlines a
/// fill of type paints with a geometry effect, the frame of area type with one, and the solids of a
/// blend's key objects.
#[test]
fn art_that_members_draw_beside_their_shapes_leaves_the_exported_region_as_it_is() {
    let offset = || fx("path.offsetPath", json!({"offset": 10}));
    let filled = |effect: Effect| {
        let mut appearance = Appearance::basic(blue(), Paint::None, 0.0);
        appearance.items[0].effects_mut().push(effect);
        appearance
    };

    let frame = vectorcraft_doc::ImageObject {
        key: "k".into(),
        width: 10,
        height: 10,
        xf: craft_geom::Affine::IDENTITY,
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut image = Node::new(NodeId(3), NodeKind::Image(Box::new(frame)));
    image.appearance = filled(fx("convertToShape.rectangle", json!({"relative": true, "extraW": 20, "extraH": 20}))).into();
    assert_extent(extent(&image), (Rect::new(0.0, 0.0, 10.0, 10.0), 100.0), "the image's own frame");

    let mut text = painted_type(3, true, false);
    text.appearance = filled(offset()).into();

    let mut area = painted_type(3, true, false);
    if let NodeKind::Text(t) = &mut area.kind {
        t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 100.0)) };
        let mut paint = Appearance::basic(blue(), Paint::None, 0.0);
        paint.effects.push(offset());
        t.type_path_paint = Some(Box::new(paint));
    }

    let mut keys = overlapping_squares().children().unwrap().clone();
    for key in &mut keys {
        let key = Arc::make_mut(key);
        key.appearance = Appearance::basic(blue(), Paint::None, 0.0).into();
        key.appearance.effects.push(fx("threeD.extrude", json!({"depth": 60, "position": "isometricTop"})));
    }
    let blend = Node::new(NodeId(5), NodeKind::Blend { children: keys, spec: Default::default() });
    assert_extent(extent(&blend), (Rect::new(50.0, 50.0, 200.0, 150.0), 15000.0), "the blend's own shapes");

    for (what, member) in [("an image", image), ("type", text), ("area type", area), ("a blend", blend)] {
        let clip = Node::group(NodeId(2), vec![Arc::new(member)]);
        assert_extent(extent(&exported_clip(&clip).1), extent(&clip), what);
    }
}

/// The frame of [`area_type`].
const TYPE_FRAME: Rect = Rect::new(50.0, 50.0, 150.0, 150.0);

/// The letter H in [`TYPE_FRAME`], which has no paint and, when `marked`, visible Crop Marks.
fn area_type(marked: bool) -> Node {
    let mut text = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "H", vectorcraft_doc::CharStyle::default());
    text.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(TYPE_FRAME) };
    let mut look = Appearance::basic(Paint::None, Paint::None, 0.0);
    look.effects.push(Effect { visible: marked, ..fx(crate::marks::CROP_MARKS, json!({})) });
    text.type_path_paint = Some(Box::new(look));
    Node::new(NodeId(3), NodeKind::Text(Box::new(text)))
}

/// An envelope bends the letters of area type and draws no Crop Marks of an unpainted frame, for type
/// that clips and type that does not, on the canvas and in an export, also when an effect of another
/// object in it makes the export bake its contents. The marks do not move the letters.
#[test]
fn an_envelope_bends_type_without_the_crop_marks_of_its_unpainted_frame() {
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
    /// The bounds of the paths in what the canvas or, with `export`, an export draws for `envelope`.
    fn drawn(envelope: &Node, export: bool) -> Vec<Rect> {
        let mut d = Document::new(200.0, 200.0);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, envelope.clone()).unwrap();
        let art = if export {
            let d = bake_document(&d).unwrap_or(d);
            crate::expand_live_deep(Some(&d), &d.layers[0].children().unwrap()[0])
        } else {
            crate::expanded_live_group(Some(&d), envelope)
        };
        let mut boxes = vec![];
        // test-lint: allow unpainted-bounds the letters that clip have no paint, and their places count too
        art.walk(&mut |n| boxes.extend(n.path_data().and_then(|path| path.bounds())));
        boxes
    }
    let same = |got: &[Rect], want: &[Rect], what: &str| {
        assert_eq!(got.len(), want.len(), "{what}: {got:?}, want {want:?}");
        for (got, want) in got.iter().zip(want) {
            assert!(near_rect(*got, *want), "{what}: {got:?}, want {want:?}");
        }
    };
    for (clips, beside) in [(false, false), (true, false), (false, true), (true, true)] {
        let what = format!("clips: {clips}, beside an object with an effect: {beside}");
        let envelope = |marked: bool| {
            let text = area_type(marked);
            let mut content = vec![Arc::new(if clips { clip_group(2, text) } else { text })];
            if beside {
                let square = shapes::rectangle(Rect::new(100.0, 100.0, 130.0, 130.0));
                let mut square = Node::path(NodeId(20), square, Appearance::basic(blue(), Paint::None, 0.0));
                square.appearance.effects.push(fx("path.offsetPath", json!({"offset": 2})));
                content.push(Arc::new(square));
            }
            Node::new(
                NodeId(10),
                NodeKind::Envelope {
                    content,
                    kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 40.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                    frame: Box::new(craft_geom::Affine::IDENTITY),
                    options: EnvelopeOptions::default(),
                    fidelity: 50.0,
                    editing: false,
                },
            )
        };
        let marked = envelope(true);
        let plain = [false, true].map(|export| drawn(&envelope(false), export));
        assert!(!plain[0].is_empty(), "{what}: the envelope draws the letter");
        same(&drawn(&marked, false), &plain[0], &format!("{what}, canvas"));
        let exported = drawn(&marked, true);
        same(&exported, &plain[1], &format!("{what}, export"));
        if !beside {
            same(&exported, &plain[0], &format!("{what}, export and canvas"));
            assert!(!crate::needs_bake(&marked) && !crate::needs_reshaping(&marked), "{what}: the marks do not draw");
            assert!(!crate::clip::clip_draws_art(&marked), "{what}: the marks are not art of a clipping path");
        }
    }
}

/// The bounds of the paths in `art`, without the frames of type with Crop Marks ([`marked_frames`]).
fn unmarked_paths(art: &Node) -> Vec<Rect> {
    let mut boxes = vec![];
    art.walk(&mut |n| {
        if !crate::has_crop_marks(n) {
            // test-lint: allow unpainted-bounds a clipping path has no paint, and its place counts too
            boxes.extend(n.path_data().and_then(|path| path.bounds()));
        }
    });
    boxes
}

/// How many paths in `art` have Crop Marks to draw.
fn marked_frames(art: &Node) -> usize {
    let mut frames = 0;
    art.walk(&mut |n| frames += usize::from(n.path_data().is_some() && crate::has_crop_marks(n)));
    frames
}

/// The lines of crop marks beside the clip group of `clip` in an export, and the region it clips to.
fn exported_marks(clip: &Node) -> (Vec<Rect>, Rect) {
    let (doc, region) = exported_clip(clip);
    let art = &doc.layers[0].children().unwrap()[0];
    assert!(!art.clips(), "the marks are beside the clip group");
    let mut marks = vec![];
    for sibling in art.children().unwrap().iter().filter(|c| !c.clips()) {
        sibling.walk(&mut |n| {
            if !n.appearance.stroke_paint().is_none() {
                marks.extend(n.path_data().and_then(|path| path.bounds()));
            }
        });
    }
    (marks, bounds(&region))
}

/// Object-level Crop Marks on a clipping path or on clipping type without a stroke are drawn beside the
/// clip, where the object has them when it does not clip, and the region stays that of the object
/// without them.
#[test]
fn crop_marks_on_an_unstroked_clipping_object_draw_beside_the_clip() {
    let mut filled = clipping_path(3, vec![]);
    filled.appearance.items = Appearance::basic(blue(), Paint::None, 0.0).items;
    let mut moved = clipping_path(3, vec![]);
    moved.appearance.effects.push(fx("distort.transform", json!({"moveH": 20})));
    let cases = [
        ("an unpainted path", clipping_path(3, vec![])),
        ("a filled path", filled),
        ("a moved path", moved),
        ("unpainted type", painted_type(3, false, false)),
        ("filled type", painted_type(3, true, false)),
    ];
    for (what, plain) in cases {
        let mut marked = plain.clone();
        marked.appearance.effects.push(fx(crate::CROP_MARKS, json!({})));
        let (marks, region) = exported_marks(&marked);
        assert!(near_rect(region, bounds(&plain)), "{what}: {region:?}");
        // The marks around the object when it does not clip.
        marked.set_clipping_path(false);
        let art = crate::crop_marks_art(Some(&Document::new(800.0, 800.0)), &marked).expect("the object has marks");
        let want = unmarked_paths(&art.children().unwrap()[1]);
        assert!(!want.is_empty(), "{what}: the object draws marks");
        assert_eq!(marks.len(), want.len(), "{what}");
        for (mark, want) in marks.iter().zip(&want) {
            assert!(near_rect(*mark, *want), "{what}: {mark:?}, want {want:?}");
        }
    }

    let mut framed = area_type(false);
    let NodeKind::Text(t) = &mut framed.kind else { panic!("area type") };
    t.type_path_paint = Some(Box::new(Appearance::basic(Paint::None, green(), 4.0)));
    framed.appearance.effects.push(fx(crate::CROP_MARKS, json!({})));
    let mark_bounds = |n: &Node| {
        let art = crate::crop_marks_art(None, n).expect("the object has marks");
        art.children().unwrap()[1].visual_bounds().unwrap()
    };
    let want = mark_bounds(&framed);
    framed.set_clipping_path(true);
    let marks = framed.clip_paint().stroke.expect("the marks draw outside the clip");
    assert!(near_rect(mark_bounds(&marks), want), "the marks include the reach of the frame's stroke");

    let mut empty = area_type(false);
    let NodeKind::Text(t) = &mut empty.kind else { panic!("area type") };
    t.runs.clear();
    empty.appearance.effects.push(fx(crate::CROP_MARKS, json!({})));
    let want = mark_bounds(&empty);
    let path = Node::path(NodeId(4), shapes::rectangle(TYPE_FRAME), Appearance::default());
    let mut clip = Node::group(NodeId(5), vec![Arc::new(empty), Arc::new(path)]);
    clip.extras_mut().clip_pieces = true;
    clip.extras_mut().clip_intersect = true;
    clip.set_clipping_path(true);
    assert!(crate::reshape::clip_region_path(&clip).is_none(), "empty type has no region to intersect");
    let mut group = clip_group(2, clip);
    crate::reshape::paint_type_clip(None, &mut group);
    assert!(!group.clips(), "the empty clip reveals no art");
    let members = group.children().unwrap();
    assert_eq!(members.len(), 1, "only the marks member remains");
    assert!(!members[0].is_clipping_path(), "the marks draw as art");
    let pieces = members[0].children().unwrap();
    assert_eq!(pieces.len(), 1, "only the marked piece draws");
    assert!(near_rect(mark_bounds(&pieces[0]), want), "the marks draw around the empty frame");
}

/// Two pieces of a clipping path that have no region in common, one stroked green, as a group with
/// Crop Marks: squares, or with `typed` type with marks of its own beside a square.
fn pieces_apart(typed: bool) -> Node {
    let square = |id: u64, x: f64, stroke: Paint| {
        Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 50.0, x + 30.0, 80.0)), Appearance::basic(Paint::None, stroke, 4.0))
    };
    let mut first = if typed { painted_type(4, true, true) } else { square(4, 50.0, green()) };
    let mut clip_effects = vec![fx(crate::CROP_MARKS, json!({}))];
    if typed {
        first.appearance.effects.append(&mut clip_effects);
    }
    let mut clip = Node::group(NodeId(3), vec![Arc::new(first), Arc::new(square(5, 320.0, Paint::None))]);
    clip.extras_mut().clip_pieces = true;
    clip.extras_mut().clip_intersect = true;
    clip.appearance.effects = clip_effects;
    clip.set_clipping_path(true);
    assert!(crate::reshape::clip_region_path(&clip).is_none(), "typed: {typed}: the pieces do not overlap");
    clip
}

/// The fill of a group of clipping pieces with Crop Marks paints, over the clipped art, the stroked piece
/// alone of a nested group that a Transform effect turns: the other piece is there for the marks.
#[test]
fn group_paint_over_the_art_leaves_out_unstroked_pieces_of_a_turned_group() {
    for (second, painted) in [(Paint::None, 1), (blue(), 2)] {
        let square = |id: u64, x: f64, stroke: Paint| {
            let look = Appearance::basic(Paint::None, stroke, 4.0);
            Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 50.0, x + 30.0, 80.0)), look))
        };
        let mut nested = Node::group(NodeId(3), vec![square(4, 50.0, green()), square(5, 120.0, second)]);
        nested.appearance.effects.push(fx("distort.transform", json!({"rotate": 30})));
        let mut clip = Node::group(NodeId(6), vec![Arc::new(nested)]);
        clip.extras_mut().clip_pieces = true;
        clip.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
        clip.appearance.effects.push(fx(crate::CROP_MARKS, json!({})));
        let stroke = clip.clip_paint().stroke.unwrap();
        assert_eq!(crate::member_shapes(None, &stroke).len(), painted);
    }
}

/// Pieces of a clipping path without a region in common keep their Crop Marks, around what their strokes
/// paint and without those strokes: with the paint separated, in an export and expanded.
#[test]
fn crop_marks_of_clipping_pieces_without_a_region_stay() {
    let marked = |n: &Node| {
        let mut count = 0;
        n.walk(&mut |n| count += usize::from(crate::has_crop_marks(n)));
        count
    };
    for typed in [false, true] {
        let group = clip_group(2, pieces_apart(typed));
        let separated = crate::reshape::separate_clip(&group).unwrap();
        let mut painted = group.clone();
        crate::reshape::paint_type_clip(None, &mut painted);
        let expanded = crate::expand_clipping(&group).unwrap();
        for (what, art) in [("separated", &separated), ("painted", &painted), ("expanded", &expanded)] {
            if what == "painted" && !typed {
                assert_eq!(*art, group, "only what type paints is taken apart here");
                continue;
            }
            let what = format!("{what}, typed: {typed}");
            assert_eq!(marked(art), 1, "{what}: the marks are there once");
            assert!(!paints(art, false) && !paints(art, true), "{what}: the pieces paint nothing");
        }

        let mut d = Document::new(400.0, 400.0);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, group).unwrap();
        let baked = bake_document(&d).expect("the marks bake");
        let (mut lines, mut strokes) = (None, 0);
        baked.layers[0].walk(&mut |n| {
            if n.path_data().is_some() && !n.appearance.stroke_paint().is_none() {
                strokes += usize::from(n.appearance.stroke_paint() == green());
                lines = craft_geom::union_opt(lines, n.visual_bounds());
            }
        });
        let lines = lines.expect("an export has the marks");
        assert_eq!(strokes, 0, "typed: {typed}: an export leaves out the strokes");
        if !typed {
            // The stroke reaches 2 pt past the first square.
            let past = [48.0 - lines.x0, 48.0 - lines.y0, lines.x1 - 350.0, lines.y1 - 82.0];
            assert!(past.iter().all(|p| *p > 1.0), "{lines:?}: the marks go around both squares");
        }
    }
}

/// The Crop Marks of a stroked piece whose stroke is hidden, and those of a group of such pieces, listed
/// after a Transform effect that makes copies about a corner, go around the copies of the stroke as they
/// do on an object that does not clip. The art beside the marks holds no stroke.
#[test]
fn crop_marks_without_the_strokes_go_around_the_copies_of_the_strokes() {
    fn drop_strokes(n: &mut Node) {
        n.appearance.items.clear();
        for c in n.children_mut().into_iter().flatten() {
            drop_strokes(Arc::make_mut(c));
        }
    }
    let d = Document::new(800.0, 800.0);
    let marks_of = |n: &Node| {
        let art = crate::crop_marks_art(Some(&d), n).expect("the object has marks");
        let [object, marks] = art.children().unwrap().as_slice() else { panic!("the object and its marks") };
        let mut strokes = 0;
        object.walk(&mut |c| strokes += c.appearance.items.len());
        (marks.geometric_bounds().unwrap(), strokes)
    };
    let triangle = || {
        let mut path = craft_geom::BezPath::new();
        path.move_to((0.0, 100.0));
        path.line_to((30.0, 0.0));
        path.line_to((60.0, 100.0));
        path.close_path();
        PathData::from_bezpath(&path)
    };
    let mut line = craft_geom::BezPath::new();
    line.move_to((0.0, 0.0));
    line.line_to((100.0, 100.0));
    let square = || shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
    let line = PathData::from_bezpath(&line);
    let plain = Appearance::basic(Paint::None, green(), 20.0);
    let mut offset = plain.clone();
    offset.stroke_mut().unwrap().effects = vec![fx("path.offsetPath", json!({"offset": 30}))];
    let mut arrows = plain.clone();
    let stroke = arrows.stroke_mut().unwrap();
    (stroke.start_arrow, stroke.end_arrow) = (Some(Arrowhead::Triangle), Some(Arrowhead::Triangle));
    let cases = [
        ("square", square(), &plain),
        ("triangle", triangle(), &plain),
        ("line", line.clone(), &plain),
        ("square with an effect of the stroke", square(), &offset),
        ("line with arrowheads", line, &arrows),
    ];
    for (what, shape, look) in cases {
        for reference in [0, 4] {
            let what = format!("{what}, reference {reference}");
            let turned = fx("distort.transform", json!({"rotate": 90, "reference": reference, "moveH": 300, "copies": 1}));
            let effects = vec![turned, fx(crate::CROP_MARKS, json!({}))];
            let mut piece = Node::path(NodeId(4), shape.clone(), look.clone());
            let mut group = Node::group(NodeId(3), vec![Arc::new(piece.clone())]);
            piece.appearance.effects = effects.clone();
            group.appearance.effects = effects;
            for (kind, plain) in [("piece", piece), ("group", group)] {
                let mut clip = plain.clone();
                if kind == "group" {
                    clip.extras_mut().clip_pieces = true;
                }
                let mut bare = plain.clone();
                drop_strokes(&mut bare);
                let (want, (without, _)) = (marks_of(&plain).0, marks_of(&bare));
                assert!(!near_rect(want, without), "{what}, {kind}: the strokes reach past the copies");
                let (marks, strokes) = marks_of(&clip.clip_crop_marks().unwrap());
                assert!(near_rect(marks, want), "{what}, {kind}: {marks:?}, not {want:?}");
                assert_eq!(strokes, 0, "{what}, {kind}: the strokes are not in the art");
            }
        }
    }
}

/// The Crop Marks of clipping pieces go around their fills and strokes as effects of their own change
/// them, and around the strokes of the group of the pieces, as they do on objects that do not clip.
/// The test checks marks over the art and alone.
#[test]
fn crop_marks_of_clipping_pieces_go_around_reshaped_fills_and_group_strokes() {
    fn without_fills(n: &mut Node) {
        n.appearance.items.retain(|i| !i.is_fill());
        for c in n.children_mut().into_iter().flatten() {
            without_fills(Arc::make_mut(c));
        }
    }
    let d = Document::new(800.0, 800.0);
    let marks_of = |n: &Node| {
        let art = crate::crop_marks_art(Some(&d), n).expect("the object has marks");
        let [object, marks] = art.children().unwrap().as_slice() else { panic!("the object and its marks") };
        let mut items = 0;
        let held = |i: &&vectorcraft_doc::AppearanceItem| i.visible() && !i.paint().is_none() || i.measure_for_marks();
        object.walk(&mut |c| items += c.appearance.items.iter().filter(held).count());
        (marks.geometric_bounds().unwrap(), items)
    };
    let square = |id: u64, x: f64, look: Appearance| Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 100.0, 100.0)), look);
    let offset = |by: i32| vec![fx("path.offsetPath", json!({"offset": by}))];
    let wide_fill = |stroke: Paint| {
        let mut look = Appearance::basic(blue(), stroke, 4.0);
        look.items.iter_mut().filter(|i| i.is_fill()).for_each(|i| *i.effects_mut() = offset(30));
        look
    };
    let mut narrow_stroke = Appearance::basic(blue(), green(), 4.0);
    narrow_stroke.stroke_mut().unwrap().effects = offset(-20);
    let turned = |reference: i32| fx("distort.transform", json!({"rotate": 90, "reference": reference, "moveH": 300, "copies": 1}));
    let marked = |mut n: Node, before: Option<Effect>| {
        n.appearance.effects = before.into_iter().chain([fx(crate::CROP_MARKS, json!({}))]).collect();
        n
    };

    let mut cases = vec![];
    for (what, look) in [
        ("a wide fill beside a stroke", wide_fill(green())),
        ("a wide fill alone", wide_fill(Paint::None)),
        ("a fill beside a narrow stroke", narrow_stroke),
    ] {
        for reference in [0, 4] {
            let piece = square(4, 0.0, look.clone());
            let group = Node::group(NodeId(3), vec![Arc::new(piece.clone())]);
            cases.push((format!("{what}, reference {reference}"), marked(piece, Some(turned(reference)))));
            cases.push((format!("{what} in a group, reference {reference}"), marked(group, Some(turned(reference)))));
        }
    }
    let filled = Appearance::basic(blue(), Paint::None, 0.0);
    let stroked = Appearance::basic(Paint::None, green(), 4.0);
    for (what, second, nested) in [
        ("filled pieces", &filled, false),
        ("a filled and a stroked piece", &stroked, false),
        ("a moved group of a filled and a stroked piece", &stroked, true),
    ] {
        for before in [None, Some(turned(0))] {
            let mut pieces = vec![Arc::new(square(4, 0.0, filled.clone())), Arc::new(square(5, 120.0, second.clone()))];
            if nested {
                let mut inner = Node::group(NodeId(6), pieces);
                inner.appearance.effects.push(fx("distort.transform", json!({"moveH": 10})));
                pieces = vec![Arc::new(inner)];
            }
            let mut group = Node::group(NodeId(3), pieces);
            group.appearance = Appearance::basic(Paint::None, green(), 40.0).into();
            cases.push((format!("a stroke of a group of {what}, turned: {}", before.is_some()), marked(group, before)));
        }
    }
    // A contour fill reaches past its object without an effect.
    let contour = |stroke: Paint| Appearance::basic(contour_fill(20.0), stroke, 4.0);
    for (what, stroke) in [("beside a stroke", green()), ("alone", Paint::None)] {
        for before in [None, Some(turned(0))] {
            let piece = square(4, 0.0, contour(stroke.clone()));
            let group = Node::group(NodeId(3), vec![Arc::new(piece.clone())]);
            let mut own = Node::group(NodeId(3), vec![Arc::new(square(5, 0.0, Appearance::basic(Paint::None, stroke.clone(), 4.0)))]);
            own.appearance = contour(Paint::None).into();
            for (kind, n) in [("a piece", piece), ("a piece of a group", group), ("a group", own)] {
                cases.push((format!("a contour fill of {kind} {what}, turned: {}", before.is_some()), marked(n, before.clone())));
            }
        }
    }
    for (what, plain) in cases {
        let mut clip = plain.clone();
        let mut less = plain.clone();
        if plain.children().is_some() {
            clip.extras_mut().clip_pieces = true;
            less.appearance.items.clear();
        }
        without_fills(&mut less);
        let (want, (other, _)) = (marks_of(&plain).0, marks_of(&less));
        assert!(!near_rect(want, other), "{what}: the paint places the marks");
        let over = marks_of(&clip.clip_paint().stroke.unwrap()).0;
        assert!(near_rect(over, want), "{what}, over the art: {over:?}, not {want:?}");
        let (alone, items) = marks_of(&clip.clip_crop_marks().unwrap());
        assert!(near_rect(alone, want), "{what}, alone: {alone:?}, not {want:?}");
        assert_eq!(items, 0, "{what}: the marks alone have no paint beside them");
    }
}

/// Type with stroked characters keeps a fill that an effect of its own moves past them for the Crop Marks of
/// the group it is in, as it does for its own.
#[test]
fn crop_marks_around_stroked_type_measure_its_moved_fill() {
    use vectorcraft_doc::text::{CharStyle, TextObject};
    let style = CharStyle { fill: Paint::None, stroke: green(), stroke_width: 2.0, size: 60.0, ..CharStyle::default() };
    let mut text = Node::new(NodeId(4), NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(100.0, 200.0), "Ab", style))));
    text.appearance = Appearance::basic(blue(), Paint::None, 0.0).into();
    let moved = fx("distort.transform", json!({"moveH": 150}));
    text.appearance.items.iter_mut().filter(|i| i.is_fill()).for_each(|i| i.effects_mut().push(moved.clone()));
    let marks = fx(crate::CROP_MARKS, json!({}));
    let measured = |piece: Node, on_group: bool| {
        let mut group = Node::group(NodeId(3), vec![Arc::new(piece)]);
        group.extras_mut().clip_pieces = true;
        group.appearance.effects.extend(on_group.then(|| marks.clone()));
        let mut fills = vec![];
        group.clip_paint().stroke.expect("the characters have strokes").walk(&mut |n| {
            let items = n.appearance.items.iter().filter(|i| i.is_fill() && i.measure_for_marks());
            fills.extend(items.map(|i| (n.id, i.effects().to_vec())));
        });
        fills
    };
    let mut marked = text.clone();
    marked.appearance.effects.push(marks.clone());
    let kept = vec![(NodeId(4), vec![moved])];
    assert_eq!(measured(marked, false), kept, "its own marks");
    assert_eq!(measured(text.clone(), true), kept, "the marks of the group");
    assert_eq!(measured(text, false), [], "no marks");
}

/// The effects of a group of clipping pieces have one reference box, the bounds of all the pieces, for
/// the region, the fills and the strokes. Each is where a group that does not clip draws it, in a group
/// inside the clipping group too.
#[test]
fn effects_on_clipping_pieces_place_the_region_the_fills_and_the_strokes_alike() {
    let d = Document::new(800.0, 800.0);
    let square = |id: u64, x: f64, look: Appearance| Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 100.0, 100.0)), look);
    // Each piece has one row, as those that effects leave: the fills hold one square, the strokes the other.
    let mut wide = Appearance::basic(blue(), Paint::None, 0.0);
    wide.items.retain(|i| i.is_fill());
    wide.effects = vec![fx("path.offsetPath", json!({"offset": 30}))];
    let mut lined = Appearance::basic(Paint::None, green(), 4.0);
    lined.items.retain(|i| !i.is_fill());
    let pieces = Node::group(NodeId(3), vec![Arc::new(square(4, 0.0, wide)), Arc::new(square(5, 120.0, lined))]);
    let turned = || fx("distort.transform", json!({"rotate": 90, "reference": 4, "moveH": 300, "copies": 1}));
    let halved = fx("distort.transform", json!({"scaleH": 50, "reference": 0}));
    let marks = || fx(crate::CROP_MARKS, json!({}));
    let bent = fx("warp.arc", json!({"bend": 50, "version": 1}));
    // The bounds of the paths with `id` in the art of `n`.
    let drawn = |n: &Node, id: u64| {
        let art = crate::evaluate_container(Some(&d), n).expect("the effects change the group");
        let mut found = vec![];
        crate::without_carried_marks(&art).walk(&mut |c| {
            if c.id == NodeId(id) && matches!(c.kind, NodeKind::Path { .. }) {
                found.extend(c.geometric_bounds());
            }
        });
        // The copies of one path are listed after it, and those of a group before it.
        found.sort_by(|a, b| a.x0.total_cmp(&b.x0));
        found
    };
    let same = |a: &[Rect], b: &[Rect]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| near_rect(*a, *b));
    for (what, effects, copies) in [
        ("a turned copy", vec![turned()], 2),
        ("Trap and a turned copy", vec![fx(crate::trap::TRAP, json!({})), turned()], 2),
        ("a turned copy, then half the width", vec![turned(), halved.clone()], 2),
        ("a turned copy with crop marks", vec![marks(), turned()], 2),
        ("a turned copy with crop marks, then half the width", vec![marks(), turned(), halved], 2),
        ("an arc", vec![bent], 1),
    ] {
        for nested in [false, true] {
            let mut plain = pieces.clone();
            plain.appearance.effects = effects.clone();
            if nested {
                plain = Node::group(NodeId(6), vec![Arc::new(plain)]);
                plain.appearance.effects = vec![fx("distort.transform", json!({"moveV": 10}))];
            }
            let mut clip = plain.clone();
            clip.extras_mut().clip_pieces = true;
            let paint = clip.clip_paint();
            let (fills, strokes) = (drawn(&plain, 4), drawn(&plain, 5));
            assert_eq!((fills.len(), strokes.len()), (copies, copies), "{what}, nested: {nested}");
            let filled = drawn(&paint.fill.expect("a piece has a fill"), 4);
            assert!(same(&filled, &fills), "{what}, nested: {nested}, the fills: {filled:?}, not {fills:?}");
            let stroked = drawn(&paint.stroke.expect("a piece has a stroke"), 5);
            assert!(same(&stroked, &strokes), "{what}, nested: {nested}, the strokes: {stroked:?}, not {strokes:?}");
            let all = fills.into_iter().chain(strokes).reduce(|a, b| a.union(b)).unwrap();
            let region = bounds(&clip);
            assert!(near_rect(region, all), "{what}, nested: {nested}, the region: {region:?}, not {all:?}");
        }
    }
}

/// The effects after a Transform effect that makes copies use the bounds of all the clipping pieces while
/// a limit on copies leaves as many of the drawn pieces as of all of them, and otherwise the bounds of the
/// drawn pieces.
#[test]
fn effects_after_limited_copies_of_clipping_pieces_use_what_is_drawn() {
    let square = |id: u64, x: f64, fill: bool| {
        let mut look = Appearance::basic(blue(), green(), 4.0);
        look.items.retain(|i| i.is_fill() == fill);
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 100.0, 100.0)), look))
    };
    let effects = vec![
        fx("distort.transform", json!({"moveH": 300, "reference": 4, "copies": 2})),
        fx("distort.transform", json!({"scaleH": 50, "reference": 4})),
    ];
    let mut clip = Node::group(NodeId(3), vec![square(4, 0.0, true), square(5, 120.0, false)]);
    clip.extras_mut().clip_pieces = true;
    clip.appearance.effects = effects.clone();
    let strokes = clip.clip_paint().stroke.expect("a piece has a stroke");
    let listed: Vec<&Effect> = effects.iter().collect();
    // Room for all the copies, for none, and for one copy of the drawn square, which has 4 anchors: the
    // squares are half as wide about the center of 0..820, 0..220 and 120..520.
    for (room, expected) in [(1000, vec![265.0, 415.0, 565.0]), (0, vec![115.0]), (4, vec![220.0, 370.0])] {
        let mut art = strokes.clone();
        let of = crate::reshape::ArtOf::MEMBERS;
        vectorcraft_doc::live::with_copy_room(room, || crate::reshape::reshape_leaves(&mut art, &listed, &effects, of, None));
        // The copies of a painted path are the members of a compound path.
        let mut found: Vec<Rect> = vec![];
        art.walk(&mut |c| {
            if c.appearance.has_drawn_fill() || c.appearance.has_drawn_stroke() {
                let shape = crate::reshape::leaf_geometry(c).map(|(path, _)| path).unwrap_or_default();
                found.extend(shape.subpaths.into_iter().filter_map(|sp| PathData::single(sp).bounds()));
            }
        });
        found.sort_by(|a, b| a.x0.total_cmp(&b.x0));
        let wanted: Vec<Rect> = expected.into_iter().map(|x| Rect::new(x, 0.0, x + 50.0, 100.0)).collect();
        assert_eq!(found.len(), wanted.len(), "room for {room} anchors: {found:?}, not {wanted:?}");
        assert!(found.iter().zip(&wanted).all(|(a, b)| near_rect(*a, *b)), "room for {room} anchors: {found:?}, not {wanted:?}");
    }
}

/// A Transform places the overlap and the painted fill using the bounds of all the clipping pieces.
#[test]
fn effects_on_overlapping_clipping_pieces_place_the_region_and_fill_alike() {
    // Each piece has one row, so the fills hold the inner square alone.
    let piece = |id: u64, frame: Rect, fill: bool| {
        let mut look = Appearance::basic(blue(), green(), 4.0);
        look.items.retain(|i| i.is_fill() == fill);
        Arc::new(Node::path(NodeId(id), shapes::rectangle(frame), look))
    };
    let pieces = vec![piece(4, Rect::new(30.0, 40.0, 50.0, 60.0), true), piece(5, Rect::new(0.0, 0.0, 100.0, 100.0), false)];
    let mut clip = Node::group(NodeId(3), pieces);
    clip.extras_mut().clip_pieces = true;
    clip.extras_mut().clip_intersect = true;
    // Both effects are about the top left corner of the outer square, at 0, 0.
    for (params, expected) in [
        (json!({"scaleH": 50, "reference": 0}), Rect::new(15.0, 40.0, 25.0, 60.0)),
        (json!({"rotate": 90, "reference": 0, "moveH": 300, "copies": 1}), Rect::new(30.0, -50.0, 360.0, 60.0)),
    ] {
        clip.appearance.effects = vec![fx("distort.transform", params)];
        let fill = clip.clip_paint().fill.expect("the inner square paints a fill");
        let art = crate::evaluate_container(None, &fill).expect("the Transform changes the fill");
        let painted = art.geometric_bounds().expect("the transformed fill has bounds");
        let region = bounds(&clip);
        assert!(near_rect(region, expected), "region {region:?}, expected {expected:?}");
        assert!(near_rect(painted, expected), "fill {painted:?}, expected {expected:?}");
    }

    clip.appearance = Appearance::basic(Paint::None, green(), 20.0).into();
    clip.appearance.effects = vec![fx("path.outlineStroke", json!({}))];
    for (copy, expected) in [(false, Rect::new(20.0, 30.0, 60.0, 70.0)), (true, Rect::new(20.0, 30.0, 160.0, 70.0))] {
        if copy {
            clip.appearance.effects.push(fx("distort.transform", json!({"moveH": 100, "copies": 1, "strokes": true})));
        }
        let region = bounds(&clip);
        assert!(near_rect(region, expected), "region {region:?}, expected {expected:?}");
        let reshaped = crate::clip::with_clip_effects_applied(&clip).expect("the overlap has geometry effects");
        reshaped.walk(&mut |piece| assert!(piece.appearance.items.is_empty(), "the region has no paint"));
    }
}

/// Checks the bounds of the region and of the painted fill of `effected`, a group of clipping pieces with
/// effects, for the group alone, in another group and in a group with an Add effect.
fn check_region_and_fill(effected: &Node, name: &str, region: Rect, fill: Rect) {
    let nested = |effects: Vec<Effect>| {
        let mut n = Node::group(NodeId(2), vec![Arc::new(effected.clone())]);
        n.appearance.effects = effects;
        n
    };
    for (what, mut clip) in
        [("alone", effected.clone()), ("nested", nested(vec![])), ("in an operation", nested(vec![fx("pathfinder.add", json!({}))]))]
    {
        clip.extras_mut().clip_pieces = true;
        let painted = clip.clip_paint().fill.expect("the pieces paint a fill");
        // An effect that moves nothing draws the members of its group.
        let mut still = Node::group(NodeId(1), vec![Arc::new(painted)]);
        still.appearance.effects = vec![fx("distort.transform", json!({}))];
        let art = crate::evaluate_container(None, &still).expect("the Transform draws the fill");
        let drawn = art.geometric_bounds().expect("the fill has bounds");
        assert!(near_rect(bounds(&clip), region), "{name}, {what}: region {:?}, expected {region:?}", bounds(&clip));
        assert!(near_rect(drawn, fill), "{name}, {what}: fill {drawn:?}, expected {fill:?}");
    }
}

/// The own fill of a group of clipping pieces adds nothing to the region, but the Transform effects around
/// it are placed about what it paints, for the region as for the fills, also where an operation gives the
/// region its shapes.
#[test]
fn effects_around_an_own_fill_of_clipping_pieces_place_the_region_and_fills_alike() {
    let add = || fx("pathfinder.add", json!({}));
    let halved = || fx("distort.transform", json!({"scaleH": 50, "reference": 0}));
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
    let piece = Node::path(NodeId(5), square, Appearance::basic(blue(), Paint::None, 0.0));
    // The fill of this group reaches 10 pt past its piece.
    let mut filled = Node::group(NodeId(4), vec![Arc::new(piece)]);
    filled.appearance = Appearance::basic(blue(), Paint::None, 0.0).into();
    filled.appearance.items[0].effects_mut().push(fx("path.offsetPath", json!({"offset": 10})));

    let mut after = Node::group(NodeId(3), vec![Arc::new(filled.clone())]);
    after.appearance.effects = vec![add(), halved()];
    let mut added = Node::group(NodeId(6), vec![Arc::new(filled)]);
    added.appearance.effects = vec![add()];
    let mut around = Node::group(NodeId(3), vec![Arc::new(added)]);
    around.appearance.effects = vec![halved()];
    // The Transform is about the left edge of the fill, at -10.
    for (name, effected) in [("after the operation", after), ("around the group of the operation", around)] {
        check_region_and_fill(&effected, name, Rect::new(-5.0, 0.0, 45.0, 100.0), Rect::new(-10.0, -10.0, 50.0, 110.0));
    }
}

/// A Transform after a Pathfinder effect places the region and the painted fills of a group of clipping
/// pieces about what the operation makes of all the pieces, also in a nested group and in the operation of
/// the group around it.
#[test]
fn effects_after_an_operation_on_clipping_pieces_place_the_region_and_fills_alike() {
    // Each piece has one row, so the fills hold the blue pieces alone.
    let piece = |id: u64, x0: f64, x1: f64, fill: bool| {
        let mut look = Appearance::basic(blue(), green(), 4.0);
        look.items.retain(|i| i.is_fill() == fill);
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x0, 0.0, x1, 100.0)), look))
    };
    let across = |x0: f64, x1: f64| Rect::new(x0, 0.0, x1, 100.0);
    let halved = || fx("distort.transform", json!({"scaleH": 50, "reference": 0}));
    let copied = || fx("distort.transform", json!({"scaleH": 50, "reference": 0, "moveH": 100, "copies": 1}));
    let moved = || fx("distort.transform", json!({"reference": 0, "moveH": 100, "copies": 1}));
    let shadow = || fx("stylize.dropShadow", json!({}));
    // All the pieces unite to 0..100 across and share 40..60, so the effects are about 0 and about 40. An
    // operation runs first wherever it is listed, also after a Transform whose copies carry a shadow.
    for (operation, before, after, region, fill) in [
        ("pathfinder.add", vec![], halved(), across(0.0, 50.0), across(10.0, 40.0)),
        ("pathfinder.intersect", vec![], halved(), across(40.0, 50.0), across(30.0, 50.0)),
        ("pathfinder.intersect", vec![], copied(), across(40.0, 150.0), across(20.0, 150.0)),
        ("pathfinder.intersect", vec![shadow(), moved()], halved(), across(40.0, 100.0), across(30.0, 100.0)),
    ] {
        let pieces = if operation == "pathfinder.add" {
            vec![piece(4, 20.0, 60.0, true), piece(5, 40.0, 80.0, true), piece(6, 0.0, 100.0, false)]
        } else {
            vec![piece(4, 0.0, 60.0, true), piece(5, 20.0, 80.0, true), piece(6, 40.0, 100.0, false)]
        };
        let mut combined = Node::group(NodeId(3), pieces);
        combined.appearance.effects = before;
        combined.appearance.effects.extend([fx(operation, json!({})), after]);
        check_region_and_fill(&combined, operation, region, fill);
    }
}

/// The copies of groups to measure are removed from the art and from the opacity masks in it.
#[test]
fn copies_of_groups_to_measure_are_removed_from_masks_too() {
    let square = |id: u64| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(blue(), Paint::None, 0.0));
    let measured = |id: u64, member: Node| {
        let mut group = Node::group(NodeId(id), vec![Arc::new(member)]);
        let copy = Arc::new(group.clone());
        group.extras_mut().measured_as = Some(copy);
        group
    };
    let mut masked = square(5);
    masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(measured(3, square(4)), true)));
    let count = |n: &Node| {
        let mut held = 0;
        vectorcraft_doc::swatches::walk_with_masks(n, &mut |c| held += usize::from(c.extras().measured_as.is_some()));
        held
    };
    let mut art = measured(6, masked);
    let before = count(&art);
    crate::remove_measured_groups(&mut art);
    assert_eq!([before, count(&art)], [2, 0]);
}

/// The Crop Marks of clipping pieces listed before a Transform effect that makes copies are where an
/// object that does not clip has them: around each copy, with the reach of reshaped fills of the pieces
/// and of the group's stroke, or around the object alone when a fill of the path itself or the group's
/// stroke is reshaped. They are there with the drawn strokes and alone. The art that an export writes
/// holds none of the hidden fills and strokes that place them.
#[test]
fn crop_marks_carried_by_the_copies_of_clipping_pieces_go_around_hidden_paint() {
    fn without_paint(n: &mut Node, fills: bool) {
        n.appearance.items.retain(|i| i.is_fill() != fills);
        for c in n.children_mut().into_iter().flatten() {
            without_paint(Arc::make_mut(c), fills);
        }
    }
    // The marks in the exported art of an object, and how many hidden fills and strokes it holds.
    let baked_marks = |n: &Node| {
        let mut d = Document::new(800.0, 800.0);
        d.raise_next_id(10_000);
        d.insert(d.default_layer(), 0, n.clone()).unwrap();
        let (mut marks, mut hidden) = (vec![], 0);
        bake_document(&d).unwrap().walk(|c| {
            if c.name.as_deref() == Some(vectorcraft_doc::marks::TrimMarks::GROUP_NAME) {
                marks.extend(c.geometric_bounds());
            }
            hidden += c.appearance.items.iter().filter(|i| i.measure_for_marks()).count();
        });
        (marks, hidden)
    };
    let same = |a: &[Rect], b: &[Rect]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| near_rect(*a, *b));
    let square = |id: u64, look: &Appearance| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), look.clone());
    let filled = Appearance::basic(blue(), Paint::None, 0.0);
    let mut wide = filled.clone();
    wide.items.iter_mut().for_each(|i| *i.effects_mut() = vec![fx("path.offsetPath", json!({"offset": 30}))]);
    let stroked = Appearance::basic(Paint::None, green(), 40.0);
    let marks = || fx(crate::CROP_MARKS, json!({}));
    let moved = || fx("distort.transform", json!({"moveH": 10}));
    let turned = |reference: i32| fx("distort.transform", json!({"rotate": 90, "reference": reference, "moveH": 300, "copies": 1}));

    let mut path = square(300, &wide);
    path.appearance.effects = vec![marks(), turned(0)];
    let mut cases = vec![("a wide fill of a path".to_string(), path, 1, true)];
    let widened = fx("distort.transform", json!({"scaleH": 200}));
    for (what, effects) in [
        ("turned about a corner", vec![marks(), turned(0)]),
        ("turned about the center", vec![marks(), turned(4)]),
        ("widened first", vec![widened, marks(), turned(0)]),
    ] {
        let mut group = Node::group(NodeId(301), vec![Arc::new(square(302, &wide))]);
        group.appearance.effects = effects;
        cases.push((format!("a wide fill in a group, {what}"), group, 2, true));
    }
    for (what, before) in [("", vec![marks()]), (" after a move", vec![moved(), marks()])] {
        let mut group = Node::group(NodeId(303), vec![Arc::new(square(304, &filled))]);
        group.appearance = stroked.clone().into();
        group.appearance.effects = before.into_iter().chain([turned(0)]).collect();
        cases.push((format!("a stroke of a group{what}"), group, 2, false));
    }
    for reference in [0, 4] {
        let mut beside = square(306, &stroked);
        beside.transform(craft_geom::Affine::translate((160.0, 0.0)), false);
        let mut group = Node::group(NodeId(305), vec![Arc::new(square(307, &wide)), Arc::new(beside)]);
        group.appearance.effects = vec![marks(), turned(reference)];
        cases.push((format!("a wide fill beside a drawn stroke, reference {reference}"), group, 2, true));
    }
    // The marks go around the object alone when the group's stroke is reshaped.
    let mut group = Node::group(NodeId(308), vec![Arc::new(square(309, &stroked))]);
    group.appearance = stroked.clone().into();
    group.appearance.items.iter_mut().filter(|i| !i.is_fill()).for_each(|i| *i.effects_mut() = vec![fx("path.offsetPath", json!({"offset": 30}))]);
    group.appearance.effects = vec![marks(), turned(0)];
    cases.push(("a wide stroke of a group over a drawn stroke".to_string(), group, 1, false));
    for (what, plain, count, fills) in cases {
        let mut clip = plain.clone();
        clip.extras_mut().clip_pieces = plain.children().is_some();
        let mut less = plain.clone();
        without_paint(&mut less, fills);
        let (want, other) = (baked_marks(&plain).0, baked_marks(&less).0);
        assert_eq!(want.len(), count, "{what}: {want:?}");
        assert!(!same(&want, &other), "{what}: the paint places the marks");
        for (place, art) in [("alone", clip.clip_crop_marks()), ("over the art", clip.clip_paint().stroke)] {
            let (got, hidden) = baked_marks(&art.expect("the pieces have marks"));
            assert!(same(&got, &want), "{what}, {place}: {got:?}, not {want:?}");
            assert_eq!(hidden, 0, "{what}, {place}: the art holds no hidden paint of the marks");
        }
    }
}

/// A group of clipping pieces shows its fill and strokes while the pieces have a region in common. Apart,
/// it shows its Crop Marks alone, or nothing.
#[test]
fn clipping_pieces_apart_show_no_paint_but_their_crop_marks() {
    for (second, overlap) in [(60.0, true), (320.0, false)] {
        for marked in [false, true] {
            let square = |id: u64, x: f64| {
                let look = Appearance::basic(blue(), green(), 4.0);
                Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 50.0, x + 30.0, 80.0)), look))
            };
            let mut clip = Node::group(NodeId(3), vec![square(4, 50.0), square(5, second)]);
            clip.extras_mut().clip_pieces = true;
            clip.extras_mut().clip_intersect = true;
            clip.appearance.effects = vec![Effect { visible: marked, ..fx(crate::CROP_MARKS, json!({})) }];
            let paint = crate::shown_clip_paint(&clip);
            let stroke = paint.stroke.as_ref();
            let shown = (paint.fill.is_some(), stroke.is_some_and(|s| paints(s, false)), stroke.is_some_and(crate::has_crop_marks));
            assert_eq!(shown, (overlap, overlap, marked), "second from {second}, marked: {marked}");
        }
    }
}

/// The strokes of clipping pieces that hold type are drawn over the clip group while the pieces have a
/// region. Without one, only their Crop Marks are.
#[test]
fn live_clipping_type_pieces_without_a_region_draw_their_crop_marks_without_the_strokes() {
    let mut group = clip_group(2, pieces_apart(true));
    let over = |group: &Node| {
        let separated = crate::separate_clipping_text_paint(group, true).expect("the type paints");
        let over = separated.children().unwrap().last().unwrap().clone();
        assert!(!over.clips(), "what the strokes paint is beside the clip group");
        let mut letters = false;
        over.walk(&mut |n| letters |= matches!(n.kind, NodeKind::Text(_)));
        (letters, crate::has_crop_marks(&over.children().unwrap()[0]))
    };
    assert_eq!(over(&group), (false, true), "the pieces have no region in common");
    let clip = Arc::make_mut(&mut group.children_mut().unwrap()[0]);
    clip.extras_mut().clip_intersect = false;
    assert!(crate::reshape::clip_region_path(clip).is_some(), "the pieces clip together");
    assert_eq!(over(&group), (true, true), "the strokes are drawn with the marks");
}

/// A fill of a group around clipping type without a region does not fill the box of its Crop Marks.
#[test]
fn a_groups_own_fill_does_not_fill_the_crop_marks_of_clipping_type_without_a_region() {
    let mut group = Node::group(NodeId(1), vec![Arc::new(clip_group(2, pieces_apart(true)))]);
    group.appearance = Appearance::basic(blue(), Paint::None, 0.0).into();
    crate::reshape::outline_nested_text(None, &mut group, false);
    assert_eq!(marked_frames(&group), 1, "the group's art has the marks");
    assert!(unmarked_paths(&group).is_empty(), "the clip reveals no art");
    assert_eq!(marked_frames(&crate::without_carried_marks(&group)), 0, "the marks are no shape of the group");
}

/// Type in the art of a repeat keeps the Crop Marks of its unpainted frame when a group around the
/// repeat has a fill and a Transform effect, and the fill does not fill the frame.
#[test]
fn a_painted_groups_transform_keeps_the_crop_marks_of_a_repeats_type_frames() {
    use vectorcraft_doc::{RepeatKind, RepeatSpec};
    let drawn = |marked: bool| {
        let mut repeat = RepeatSpec::grid(vec![Arc::new(area_type(marked))], 0.0, 0.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut repeat.kind else { panic!("a grid") };
        (*rows, *cols) = (1, 2);
        let mut group = Node::group(NodeId(1), vec![Arc::new(Node::new(NodeId(8), NodeKind::Repeat(repeat)))]);
        group.appearance = Appearance::basic(blue(), Paint::None, 0.0).into();
        group.appearance.effects.push(fx("distort.transform", json!({"moveH": 5})));
        crate::evaluate_container(None, &group).expect("the group's art")
    };
    let (marked, plain) = (drawn(true), drawn(false));
    assert_eq!((marked_frames(&marked), marked_frames(&plain)), (2, 0), "each copy has its marks");
    let (paths, want) = (unmarked_paths(&marked), unmarked_paths(&plain));
    assert!(!want.is_empty(), "the letters are drawn");
    assert_eq!(paths.len(), want.len(), "the fill paints the letters alone: {paths:?}, want {want:?}");
}

/// The Crop Marks of clipping type go around what its inline graphics paint past the type's box, as they
/// do when the type does not clip.
#[test]
fn crop_marks_of_clipping_type_go_around_its_inline_graphics() {
    use vectorcraft_doc::text::{CharStyle, InlineArt, TextObject, TextRun};
    let mut d = Document::new(400.0, 400.0);
    let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 6.0);
    let square = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), look);
    d.symbols.push(vectorcraft_doc::Symbol { name: "Square".into(), art: Arc::new(square), dynamic: false });
    let style = CharStyle { size: 26.0, ..Default::default() };
    let mut t = TextObject::point(craft_geom::Point::ZERO, "", style.clone());
    t.runs = vec![TextRun::inline(InlineArt { bounds: d.symbol_art_bounds("Square"), ..InlineArt::new("Square") }, style)];
    t.xf = craft_geom::Affine::scale_non_uniform(4.0, 0.25);
    let mut text = Node::new(NodeId(3), NodeKind::Text(Box::new(t)));
    text.appearance.effects.push(fx(crate::CROP_MARKS, json!({})));
    let marks = |doc: Option<&Document>, n: &Node| {
        let art = crate::crop_marks_art(doc, n).expect("the object has marks");
        art.children().unwrap()[1].visual_bounds().unwrap()
    };
    let want = marks(Some(&d), &text);
    let over = text.clip_paint().stroke.expect("the marks draw over the clipped art");
    let (got, alone) = (marks(Some(&d), &over), marks(None, &over));
    assert!(near_rect(got, want), "{got:?}, want {want:?}");
    assert!(!near_rect(alone, want), "the graphic paints past the type's box: {alone:?}, want {want:?}");

    let mut copied = text.clone();
    let reflect = fx("distort.transform", json!({"reflectX": true, "reference": 5, "moveH": 40, "copies": 1}));
    copied.appearance.effects.insert(0, reflect);
    let copied_box = copied.clip_paint().stroke.expect("the copied type has marks");
    let type_bounds = text.visual_bounds_with(&d.symbol_boxes()).unwrap();
    let mut reference = Node::path(text.id, shapes::rectangle(type_bounds), Appearance::default());
    reference.appearance.effects.clone_from(&copied.appearance.effects);
    let (got, want_copied) = (marks(Some(&d), &copied_box), marks(Some(&d), &reference));
    assert!(near_rect(got, want_copied), "with a reflected copy: {got:?}, want {want_copied:?}");

    // The marks of a group of the type and a smaller square go around the graphic too.
    let mut piece = text;
    piece.appearance.effects.clear();
    let small = Node::path(NodeId(6), shapes::rectangle(Rect::new(1.0, -1.0, 2.0, 0.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    let mut pieces = Node::group(NodeId(5), vec![Arc::new(piece), Arc::new(small)]);
    pieces.extras_mut().clip_pieces = true;
    pieces.appearance.effects.push(fx(crate::CROP_MARKS, json!({})));
    let grouped = marks(Some(&d), &pieces.clip_paint().stroke.expect("the group's marks draw"));
    assert!(near_rect(grouped, want), "in a group: {grouped:?}, want {want:?}");

    let mut moved = over;
    let NodeKind::Path { path, .. } = &mut moved.kind else { panic!("a box") };
    *path = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
    let (own, plain) = (marks(Some(&d), &moved), marks(None, &moved));
    assert!(near_rect(own, plain), "a box with another shape has its own marks: {own:?}, want {plain:?}");
}

/// The Crop Marks of an unpainted type frame are in the art of a repeat that an effect reshapes, once
/// for each copy, and in the art of an opacity mask.
#[test]
fn reshaped_and_mask_art_keeps_the_crop_marks_of_an_unpainted_type_frame() {
    use vectorcraft_doc::{RepeatKind, RepeatSpec};
    let repeat = |marked: bool| {
        let mut repeat = RepeatSpec::grid(vec![Arc::new(area_type(marked))], 0.0, 0.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut repeat.kind else { panic!("a grid") };
        (*rows, *cols) = (1, 2);
        let mut repeat = Node::new(NodeId(8), NodeKind::Repeat(repeat));
        repeat.appearance.effects.push(fx("distort.transform", json!({"moveH": 5})));
        crate::reshape(None, &repeat, None).expect("the repeat is reshaped")
    };
    let mask = |marked: bool, grouped: bool, reserved: bool| {
        let text = area_type(marked);
        let art = if grouped { Node::group(NodeId(9), vec![Arc::new(text)]) } else { text };
        let room: &dyn Fn(usize) -> bool = &|_| true;
        crate::reshape::outlined_mask_art(None, &art, reserved.then_some(room))
    };
    let mut cases = vec![("a repeat".to_string(), repeat(true), repeat(false), 2)];
    for (grouped, reserved) in [(false, false), (false, true), (true, false), (true, true)] {
        let what = format!("a mask, grouped: {grouped}, reserved: {reserved}");
        cases.push((what, mask(true, grouped, reserved), mask(false, grouped, reserved), 1));
    }
    for (what, marked, plain, frames) in cases {
        assert_eq!((marked_frames(&marked), marked_frames(&plain)), (frames, 0), "{what}");
        assert!(!unmarked_paths(&marked).is_empty(), "{what}: the letters are drawn");
    }
}

/// Reshaped live objects draw Crop Marks on unpainted type frames on the canvas and in print.
/// A repeat makes copies of the type without IDs. In a filled group those copies carry their marks too,
/// and the group leaves their frames unpainted.
#[test]
fn print_draws_the_crop_marks_of_unpainted_type_frames_in_reshaped_live_objects() {
    use vectorcraft_doc::{RepeatKind, RepeatSpec, Symbol};

    fn check_case(what: &str, inside: Option<&Appearance>, around: Option<&Appearance>, frames: usize, make_kind: impl Fn(Node) -> NodeKind) {
        let group = |id: u64, look: &Appearance, member: Node| {
            let mut group = Node::group(NodeId(id), vec![Arc::new(member)]);
            group.appearance = look.clone().into();
            group
        };
        let mut instance = Node::new(NodeId(10), NodeKind::SymbolInstance { symbol: "S".into(), xf: craft_geom::Affine::IDENTITY });
        instance.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
        instance.appearance.fill_mut().unwrap().effects.push(fx("distort.transform", json!({"moveH": 3})));
        let mut letters = vec![];
        for marked in [true, false] {
            let what = format!("{what}, marked: {marked}");
            let mut member = area_type(marked);
            if let Some(look) = inside {
                member = group(9, look, member);
            }
            let mut live = Node::new(NodeId(8), make_kind(member));
            live.appearance.effects.push(fx("distort.transform", json!({"moveH": 5})));
            let source = around.map_or(live.clone(), |look| group(11, look, live));
            let mut doc = Document::new(200.0, 200.0);
            doc.symbols.push(Symbol { name: "S".into(), art: Arc::new(source.clone()), dynamic: false });

            let mut canvas = source.clone();
            crate::add_instance_row_effects(Some(&doc), &instance, &mut canvas);
            let symbols = doc.symbol_boxes().quick();
            let transfer = crate::InstanceEffectTransfer::new(&symbols);
            // Return the print art and the number of objects it uses.
            let print = |allowed: usize, drawn: bool| {
                let left = std::cell::Cell::new(allowed);
                let reserve = |nodes: usize| {
                    let rest = left.get().checked_sub(nodes);
                    left.set(rest.unwrap_or(left.get()));
                    rest.is_some()
                };
                let outline = |n: &Node, _: usize, _: usize, _: bool| if drawn { crate::outline_text(n) } else { None };
                let mut art = source.clone();
                let kept = transfer.transfer_instance(&instance, &mut art, &reserve, &outline, &std::collections::HashSet::new());
                (kept.map(|_| art), allowed - left.get())
            };
            let (printed, charged) = print(10_000, true);
            let printed = printed.unwrap_or_else(|| panic!("{what}: print takes the art"));
            let want = if marked { frames } else { 0 };
            assert_eq!((marked_frames(&canvas), marked_frames(&printed)), (want, want), "{what}");
            // Evaluate any enclosing group before comparing paths.
            let paths = |art: &Node| unmarked_paths(crate::evaluate_container(Some(&doc), art).as_ref().unwrap_or(art));
            let (drawn, on_canvas) = (paths(&printed), paths(&canvas));
            assert!(!drawn.is_empty(), "{what}: the letters are drawn");
            assert_eq!(drawn.len(), on_canvas.len(), "{what}: {drawn:?}, want {on_canvas:?}");
            for (path, want) in drawn.iter().zip(&on_canvas) {
                assert!(near_rect(*path, *want), "{what}: {path:?}, want {want:?}");
            }
            letters.push(drawn);
            assert!(print(charged, true).0.is_some(), "{what}: the art fits what it is charged");
            assert!(print(charged - 1, true).0.is_none(), "{what}: one object too few refuses the art");
            let deep = print(10_000, false).0.unwrap_or_else(|| panic!("{what}: print takes the art without the type"));
            assert_eq!(marked_frames(&deep), 0, "{what}: type past the drawing depth has no marks");
        }
        assert_eq!(letters[0].len(), letters[1].len(), "{what}: the marks add no shape");
        for (with, without) in letters[0].iter().zip(&letters[1]) {
            assert!(near_rect(*with, *without), "{what}: {with:?}, want {without:?}");
        }
    }

    let repeat = |member: Node| {
        let mut repeat = RepeatSpec::grid(vec![Arc::new(member)], 0.0, 0.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut repeat.kind else { panic!("expected a Repeat grid") };
        (*rows, *cols) = (1, 1);
        NodeKind::Repeat(repeat)
    };
    let blend = |member: Node| NodeKind::Blend { children: vec![Arc::new(member)], spec: Default::default() };
    let filled = || Appearance::basic(blue(), Paint::None, 0.0);
    let pathfinder = || Appearance { effects: vec![fx("pathfinder.add", json!({}))], ..Default::default() };
    let cases = [
        ("the type", None, None, (1, 1)),
        ("a filled group", Some(filled()), None, (1, 1)),
        ("a Pathfinder group", Some(pathfinder()), None, (0, 0)),
        ("in a filled group", None, Some(filled()), (1, 1)),
        ("in a Pathfinder group", None, Some(pathfinder()), (0, 0)),
    ];
    for (what, inside, around, (repeat_frames, blend_frames)) in cases {
        check_case(&format!("Repeat, {what}"), inside.as_ref(), around.as_ref(), repeat_frames, repeat);
        check_case(&format!("Blend, {what}"), inside.as_ref(), around.as_ref(), blend_frames, blend);
    }
    // The steps have no ids, and keep the marks of the type that they draw.
    let steps = |member: Node| {
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(3), ..Default::default() };
        NodeKind::Blend { children: vec![Arc::new(member.clone()), Arc::new(member)], spec: Box::new(spec) }
    };
    for (what, around) in [("the type", None), ("in a filled group", Some(filled()))] {
        check_case(&format!("Blend with steps, {what}"), None, around.as_ref(), 5, steps);
    }
}

/// Extrusion leaves out the marked type frame before the inner blend scales the letters.
#[test]
fn an_extruded_blend_leaves_crop_marks_out_of_its_scaled_members() {
    use vectorcraft_doc::Symbol;

    let mut instance = Node::new(NodeId(10), NodeKind::SymbolInstance { symbol: "S".into(), xf: craft_geom::Affine::IDENTITY });
    instance.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
    instance.appearance.fill_mut().unwrap().effects.push(fx("distort.transform", json!({"moveH": 3})));

    let blend = |id, member, effect| {
        let mut node = Node::new(NodeId(id), NodeKind::Blend { children: vec![Arc::new(member)], spec: Default::default() });
        node.appearance.effects.push(effect);
        node
    };
    let [with_marks, without_marks] = [true, false].map(|marked| {
        let inner = blend(8, area_type(marked), fx("distort.transform", json!({"scaleH": 200})));
        let source = blend(9, inner, fx("threeD.extrude", json!({"depth": 60, "position": "isometricTop"})));
        let mut doc = Document::new(200.0, 200.0);
        doc.symbols.push(Symbol { name: "S".into(), art: Arc::new(source.clone()), dynamic: false });

        let mut canvas = source.clone();
        crate::add_instance_row_effects(Some(&doc), &instance, &mut canvas);

        let mut printed = source;
        let symbols = doc.symbol_boxes().quick();
        let outline = |n: &Node, _: usize, _: usize, _: bool| crate::outline_text(n);
        crate::InstanceEffectTransfer::new(&symbols)
            .transfer_instance(&instance, &mut printed, &|_| true, &outline, &std::collections::HashSet::new())
            .expect("print takes the art");

        [("canvas", canvas), ("print", printed)].map(|(what, art)| {
            assert_eq!(marked_frames(&art), 0, "{what}, marked: {marked}");
            let paths = unmarked_paths(&art);
            assert!(!paths.is_empty(), "{what}, marked: {marked}: the letters have outlines");
            paths
        })
    });
    for ((what, with), without) in ["canvas", "print"].into_iter().zip(with_marks).zip(without_marks) {
        assert_eq!(with.len(), without.len(), "{what}: the marks add no shape");
        for (with, without) in with.into_iter().zip(without) {
            assert!(near_rect(with, without), "{what}: {with:?}, want {without:?}");
        }
    }
}

/// Clipping type in a transformed Blend draws the Crop Marks of its frame on the canvas and in print, and
/// no fill paints the frame, whether the clip group or the group around it has the fill. Type without
/// characters has no marks in a filled group, and its clip group's own fill paints nothing.
#[test]
fn a_blend_does_not_fill_the_crop_mark_frame_of_clipping_type() {
    use vectorcraft_doc::Symbol;

    /// `n` with the fills of the groups in it as art.
    fn painted(doc: &Document, n: &Node) -> Node {
        let mut art = crate::evaluate_container(Some(doc), n).unwrap_or_else(|| n.clone());
        for c in art.children_mut().into_iter().flatten() {
            *c = Arc::new(painted(doc, c));
        }
        art
    }

    let mut instance = Node::new(NodeId(10), NodeKind::SymbolInstance { symbol: "S".into(), xf: craft_geom::Affine::IDENTITY });
    instance.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
    instance.appearance.fill_mut().unwrap().effects.push(fx("distort.transform", json!({"moveH": 3})));

    // Has the group around the clip group a fill, has the clip group one, has the type no characters,
    // and how many marked frames are drawn.
    let cases = [
        (false, false, false, 1),
        (false, true, false, 1),
        (true, false, false, 1),
        (true, true, false, 1),
        (false, true, true, 1),
        (true, false, true, 0),
        (true, true, true, 0),
    ];
    for (around, own, empty, frames) in cases {
        let what = format!("filled group: {around}, filled clip group: {own}, no characters: {empty}");
        let [with_marks, without_marks] = [true, false].map(|marked| {
            let mut text = area_type(marked);
            if empty {
                let NodeKind::Text(t) = &mut text.kind else { panic!("area type") };
                t.runs.clear();
            }
            let mut clip = Node::new(NodeId(2), NodeKind::Group { children: vec![Arc::new(text)], clip: true });
            assert_eq!(crate::clip::clip_paints(clip.clipping_path().unwrap()), !empty || marked);
            if own {
                clip.appearance = Appearance::basic(blue(), Paint::None, 0.0).into();
            }
            let square = Node::path(NodeId(4), shapes::rectangle(Rect::new(160.0, 60.0, 180.0, 80.0)), Appearance::basic(green(), Paint::None, 0.0));
            let mut group = Node::group(NodeId(5), vec![Arc::new(clip), Arc::new(square)]);
            if around {
                group.appearance = Appearance::basic(blue(), Paint::None, 0.0).into();
            }
            let mut printed = Node::new(NodeId(8), NodeKind::Blend { children: vec![Arc::new(group)], spec: Default::default() });
            printed.appearance.effects.push(fx("distort.transform", json!({"moveH": 5})));
            let mut doc = Document::new(200.0, 200.0);
            doc.symbols.push(Symbol { name: "S".into(), art: Arc::new(printed.clone()), dynamic: false });

            let mut canvas = printed.clone();
            crate::add_instance_row_effects(Some(&doc), &instance, &mut canvas);

            let symbols = doc.symbol_boxes().quick();
            let outline = |n: &Node, _: usize, _: usize, _: bool| crate::outline_text(n);
            crate::InstanceEffectTransfer::new(&symbols)
                .transfer_instance(&instance, &mut printed, &|_| true, &outline, &std::collections::HashSet::new())
                .expect("print takes the art");
            let want = if marked { frames } else { 0 };
            [("canvas", canvas), ("print", printed)].map(|(place, art)| {
                let art = painted(&doc, &art);
                assert_eq!(marked_frames(&art), want, "{what}, {place}, marked: {marked}");
                let mut paths = unmarked_paths(&art);
                // The fill of a clip group can come before or after the path that clips.
                paths.sort_by(|a, b| a.x0.total_cmp(&b.x0));
                paths
            })
        });
        for ((place, with), without) in ["canvas", "print"].into_iter().zip(with_marks).zip(without_marks) {
            assert!(!without.is_empty(), "{what}, {place}: the group draws paths");
            assert_eq!(with.len(), without.len(), "{what}, {place}: {with:?}, want {without:?}");
            for (with, without) in with.into_iter().zip(without) {
                assert!(near_rect(with, without), "{what}, {place}: {with:?}, want {without:?}");
            }
        }
    }
}

/// A clip group inside a clipping path clips by the letters of its type alone when a geometry effect
/// around it reshapes the region: the frame and the strokes that the type paints are no part of it.
#[test]
fn what_nested_clipping_type_paints_adds_nothing_to_a_reshaped_region() {
    let framed = |look: Appearance| {
        let mut text = area_type(false);
        let NodeKind::Text(t) = &mut text.kind else { panic!("type") };
        t.type_path_paint = Some(Box::new(look));
        text
    };
    let cases = [
        ("a filled frame", framed(Appearance::basic(blue(), Paint::None, 0.0)), area_type(false)),
        ("a stroked frame", framed(Appearance::basic(Paint::None, green(), 4.0)), area_type(false)),
        ("Crop Marks on the frame", area_type(true), area_type(false)),
        ("stroked letters", painted_type(3, true, true), painted_type(3, true, false)),
    ];
    for (what, painted, plain) in cases {
        for nested in [false, true] {
            let clip = |text: &Node| {
                let mut clip = clip_group(2, text.clone());
                if nested {
                    clip = Node::group(NodeId(5), vec![Arc::new(clip)]);
                }
                clip.appearance.effects.push(fx("distort.transform", json!({"moveH": 60})));
                clip
            };
            let (painted, want) = (clip(&painted), extent(&clip(&plain)));
            assert!(want.1 > 0.0, "{what}: the letters clip");
            assert_extent(extent(&painted), want, &format!("{what}, nested: {nested}, on the canvas"));
            assert_extent(extent(&exported_clip(&painted).1), want, &format!("{what}, nested: {nested}, exported"));
        }
    }
}

/// A group with a Transform effect draws the Crop Marks of an unpainted type frame in it, also with a
/// fill of its own, which does not fill the frame. With a Pathfinder effect, which takes the shapes of
/// its members, it draws neither the marks nor the frame. The other paths are where they are without
/// the marks.
#[test]
fn the_unpainted_type_frame_of_crop_marks_is_no_shape_of_its_group() {
    let moved = |x: f64| fx("distort.transform", json!({"moveH": x}));
    let filled = Appearance { effects: vec![moved(5.0)], ..Appearance::basic(blue(), Paint::None, 0.0) };
    let effects = |effects: Vec<Effect>| Appearance { effects, ..Default::default() };
    let cases = [
        ("a Transform effect", effects(vec![moved(5.0)]), true),
        ("a fill and a Transform effect", filled, true),
        ("a Pathfinder effect", effects(vec![fx("pathfinder.add", json!({}))]), false),
    ];
    for (what, look, marks) in cases {
        for clips in [false, true] {
            let drawn = |marked: bool| {
                let square = |id: u64| {
                    let path = shapes::rectangle(Rect::new(60.0, 60.0, 90.0, 90.0));
                    Arc::new(Node::path(NodeId(id), path, Appearance::basic(green(), Paint::None, 0.0)))
                };
                let mut member = area_type(marked);
                if clips {
                    member = Node::new(NodeId(2), NodeKind::Group { children: vec![Arc::new(member), square(21)], clip: true });
                }
                member.appearance.effects.push(moved(3.0));
                let mut group = Node::group(NodeId(1), vec![Arc::new(member), square(20)]);
                group.appearance = look.clone().into();
                let art = crate::evaluate_container(None, &group).expect("the group's art");
                (art.geometric_bounds().expect("the art has bounds"), unmarked_paths(&art))
            };
            let ((plain, plain_paths), (got, paths)) = (drawn(false), drawn(true));
            assert!(!plain_paths.is_empty(), "{what}, clips: {clips}: the group draws its members");
            assert_eq!(paths.len(), plain_paths.len(), "{what}, clips: {clips}: {paths:?}, want {plain_paths:?}");
            for (path, want) in paths.iter().zip(&plain_paths) {
                assert!(near_rect(*path, *want), "{what}, clips: {clips}: {path:?}, want {want:?}");
            }
            assert!(plain.width() < TYPE_FRAME.width(), "{what}, clips: {clips}: {plain:?}");
            if marks {
                assert!(got.width() > TYPE_FRAME.width() - 1.0, "{what}, clips: {clips}: {got:?}");
            } else {
                assert!(near_rect(got, plain), "{what}, clips: {clips}: {got:?}, want {plain:?}");
            }
        }
    }

    let mut member = area_type(true);
    let NodeKind::Text(t) = &mut member.kind else { panic!("area type") };
    t.type_path_paint.as_mut().unwrap().effects.push(fx("rasterize", json!({"background": "white"})));
    let mut group = Node::group(NodeId(1), vec![Arc::new(member)]);
    group.appearance = Appearance::basic(blue(), Paint::None, 0.0).into();
    crate::reshape::outline_nested_text(None, &mut group, false);
    let art = crate::without_carried_marks(&group);
    let mut frame_draws = false;
    art.walk(&mut |n| frame_draws |= n.path_data().is_some() && crate::raster::paints_without_input(&n.appearance.effects));
    assert!(frame_draws, "the white frame draws as part of the group's art");
}

#[test]
fn crop_marks_on_an_unpainted_type_frame_leave_the_exported_region_as_it_is() {
    let (frame, text) = (TYPE_FRAME, area_type(true));
    let moved = |mut group: Node| {
        group.appearance.effects.push(fx("distort.transform", json!({"moveH": 5})));
        group
    };
    let (nested, plain) = (clip_group(2, text.clone()), Node::group(NodeId(2), vec![Arc::new(text)]));
    let clips =
        [("moved clip group", moved(nested.clone())), ("moved plain group", moved(plain.clone())), ("clip group", nested), ("plain group", plain)];
    for (what, clip) in clips {
        let canvas = bounds(&clip);
        let mut doc = Document::new(200.0, 200.0);
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), 0, clip_group(1, clip)).unwrap();
        let exported = bounds(&baked_clip(&doc));
        assert!(canvas.width() < frame.width(), "{what}: {canvas:?}");
        assert!(near_rect(exported, canvas), "{what}: baked bounds {exported:?}, canvas bounds {canvas:?}");
    }
}

#[test]
fn a_clip_groups_own_fill_keeps_type_frame_crop_marks_outside_the_glyph_clip() {
    let mut group = clip_group(2, area_type(true));
    group.appearance = Appearance::basic(blue(), Paint::None, 0.0).into();
    let mut doc = Document::new(200.0, 200.0);
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, group).unwrap();

    let baked = bake_document(&doc).unwrap();
    let art = &baked.layers[0].children().unwrap()[0];
    let children = art.children().unwrap();
    let clip = if art.clips() { art } else { children.iter().find(|c| c.clips()).unwrap() };
    let region = clip_outline(&clip.children().unwrap()[0]).unwrap().0.bounding_box();
    let letters = bounds(&area_type(false));
    assert!(near_rect(region, letters), "baked region {region:?}, letter bounds {letters:?}");

    assert!(!art.clips(), "the marks draw beside the glyph clip");
    let mut marks = vec![];
    for sibling in children.iter().filter(|c| !c.clips()) {
        sibling.walk(&mut |n| {
            if !n.appearance.stroke_paint().is_none() {
                marks.extend(n.path_data().and_then(|path| path.bounds()));
            }
        });
    }
    assert!(!marks.is_empty(), "the frame draws Crop Marks");
    for mark in marks {
        assert!(mark.x1 < TYPE_FRAME.x0 || mark.x0 > TYPE_FRAME.x1 || mark.y1 < TYPE_FRAME.y0 || mark.y0 > TYPE_FRAME.y1, "{mark:?}");
    }
}

/// The art a group used as a clipping path would draw for a fill of its own with a geometry effect,
/// or for a Trap effect, is not part of the region.
#[test]
fn a_clipping_groups_own_fill_and_traps_leave_the_exported_region_as_it_is() {
    let mut filled = overlapping_squares();
    filled.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    filled.appearance.items[0].effects_mut().push(fx("path.offsetPath", json!({"offset": 10})));
    let mut trapped = overlapping_squares();
    trapped.appearance.effects.push(fx("pathfinder.trap", json!({"thickness": 5})));
    let union = (Rect::new(50.0, 50.0, 200.0, 150.0), 15000.0);
    for (what, clip) in [("a fill with Offset Path", filled), ("Trap", trapped)] {
        assert_extent(extent(&clip), union, &format!("{what}, on the canvas"));
        assert_extent(extent(&exported_clip(&clip).1), union, &format!("{what}, exported"));
        // Clipping by the members' overlap.
        let mut overlap = clip;
        overlap.extras_mut().clip_intersect = true;
        let both = (Rect::new(100.0, 50.0, 150.0, 150.0), 5000.0);
        assert_extent(extent(&overlap), both, &format!("{what}, the overlap on the canvas"));
        assert_extent(extent(&exported_clip(&overlap).1), both, &format!("{what}, the overlap exported"));
    }
}

/// [`clip_group`] with its clipping path marked and on top of the art.
fn clip_group_on_top(id: u64, mut clip: Node) -> Node {
    clip.set_clipping_path(true);
    let mut g = clip_group(id, clip);
    if let Some(ch) = g.children_mut() {
        ch.reverse();
    }
    g
}

/// [`painted_clip`] of the first clip group in `n`, its clipping path found by its mark wherever it
/// sits: the blue fill art is its bottom member, behind all the art it clips.
fn painted_clip_by_mark(n: &Node) -> Option<Painted> {
    let ch = n.children()?;
    for (i, c) in ch.iter().enumerate() {
        if let NodeKind::Group { children, clip: true } = &c.kind {
            let (path, mut clipped) = vectorcraft_doc::split_clipping_path(children)?;
            let region = clip_outline(path)?.0.bounding_box();
            let fill = clipped.next().filter(|f| paints(f, true)).and_then(|f| f.geometric_bounds());
            let stroke = ch.get(i + 1).filter(|s| paints(s, false)).and_then(|s| s.geometric_bounds());
            let inside = children.iter().any(|m| !Arc::ptr_eq(m, path) && paints(m, false));
            return Some((region, fill, stroke, inside));
        }
        if let Some(found) = painted_clip_by_mark(c) {
            return Some(found);
        }
    }
    None
}

#[test]
fn painted_clipping_type_on_top_clips_with_its_fill_behind_the_art() {
    // Type that paints a fill, a stroke or both, marked and on top of the red square it clips, in a
    // group whose Transform moves everything 10 pt down: the canvas and the export keep it the
    // clipping path, its fill as art behind all the art it clips, and its stroke as art over the
    // clip group, outside the clip.
    let plain = clip_outline(&painted_type(3, false, false)).expect("the type clips").0.bounding_box();
    for (fill, stroke) in [(true, false), (false, true), (true, true)] {
        let clipped = clip_group_on_top(2, painted_type(3, fill, stroke));
        let mut outer = Node::group(NodeId(1), vec![Arc::new(clipped)]);
        outer.appearance.effects.push(fx("distort.transform", json!({"moveV": 10})));
        let canvas = crate::evaluate_container(None, &outer).unwrap();
        let mut d = Document::new(400.0, 400.0);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, outer).unwrap();
        let baked = bake_document(&d).unwrap();
        let exported = baked.layers.iter().find_map(|l| painted_clip_by_mark(l));
        for (what, found) in [("canvas", painted_clip_by_mark(&canvas)), ("export", exported)] {
            let case = format!("{what}, fill {fill}, stroke {stroke}");
            let (region, fills, strokes, inside) = found.unwrap_or_else(|| panic!("{case}: no clip group"));
            assert!((region.y0 - plain.y0 - 10.0).abs() < 0.5 && (region.x0 - plain.x0).abs() < 0.5, "{case}: {region:?} from {plain:?}");
            assert_eq!(fills.is_some(), fill, "{case}: fill art behind the clipped art {fills:?}");
            assert_eq!(strokes.is_some(), stroke, "{case}: stroke art {strokes:?}");
            assert!(!inside, "{case}: the stroke paints outside the clip");
            for art in fills.into_iter().chain(strokes) {
                assert!(near_rect(art, region), "{case}: the paint {art:?} follows the clip {region:?}");
            }
        }
    }
}

#[test]
fn a_clip_groups_own_fill_goes_behind_its_art_when_its_clipping_type_on_top_strokes() {
    // A clip group with a yellow fill of its own below its contents and an Offset Path effect,
    // clipped by type that strokes, marked and on top of the art: the group's fill paints inside the
    // clip, behind the art it clips, and the type's stroke over the clip group.
    let yellow = Paint::solid(Color::rgb(1.0, 1.0, 0.0));
    let mut group = clip_group_on_top(2, painted_type(3, false, true));
    let mut appearance =
        Appearance { effects: vec![fx("path.offsetPath", json!({"offset": 0}))], ..Appearance::basic(yellow.clone(), Paint::None, 0.0) };
    appearance.set_contents_at(1);
    group.appearance = appearance.into();
    let canvas = crate::evaluate_container(None, &group).unwrap();
    let NodeKind::Group { children, clip: false } = &canvas.kind else { panic!("not a group around the clip: {canvas:?}") };
    let NodeKind::Group { children: clipped, clip: true } = &children[0].kind else { panic!("no clip group first: {children:?}") };
    let yellow_in = |n: &Node| n.appearance.items.iter().any(|i| matches!(i, vectorcraft_doc::AppearanceItem::Fill(f) if f.paint == yellow));
    let (_, mut art) = vectorcraft_doc::split_clipping_path(clipped).expect("a clipping path");
    assert!(art.next().is_some_and(|c| yellow_in(c)), "the group's fill paints inside the clip, behind its art: {clipped:?}");
    assert!(!children.iter().skip(1).any(|c| yellow_in(c)), "{children:?}");
    assert!(children.get(1).is_some_and(|s| paints(s, false)), "the type's stroke paints over the clip group: {children:?}");
}

#[test]
fn a_clipping_path_on_top_copied_object_by_object_by_a_transform_effect_stays_the_clipping_path() {
    // A marked clipping path on top of its art that paints a gradient of its own, in a clip group
    // whose Transform effect makes one copy 60 pt right: each copy is an object of its own, in a
    // group in the clipping path's place, and that group clips, on the canvas and in an export, by
    // the square and its copy, not by the art.
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let unplaced = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let mut clip = clipping_path(3, vec![]);
    clip.appearance = Appearance::basic(unplaced, Paint::None, 0.0).into();
    let mut group = clip_group_on_top(2, clip);
    group.appearance.effects.push(fx("distort.transform", json!({"moveH": 60, "copies": 1})));
    let canvas = crate::evaluate_container(None, &group).unwrap();
    let mut d = Document::new(400.0, 400.0);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, group).unwrap();
    let baked = bake_document(&d).unwrap();
    fn clip_of(n: &Arc<Node>) -> Option<Arc<Node>> {
        if n.clips() && matches!(n.kind, NodeKind::Group { .. }) {
            return Some(n.clone());
        }
        n.children()?.iter().find_map(clip_of)
    }
    let exported = baked.layers.iter().find_map(clip_of).expect("a clip group in the export");
    let both = Rect::new(50.0, 50.0, 210.0, 150.0);
    for (what, g) in [("canvas", &canvas), ("export", &*exported)] {
        let path = g.clipping_path().unwrap_or_else(|| panic!("{what}: no clipping path"));
        assert!(matches!(path.kind, NodeKind::Group { .. }), "{what}: the copies are objects of their own: {:?}", path.kind);
        let b = path.geometric_bounds().unwrap();
        assert!(near_rect(b, both), "{what}: the square and its copy clip, not the art: {b:?}");
    }
}

#[test]
fn crop_mark_wrappers_keep_the_selected_clipping_path_when_baked() {
    for parent_effect in [false, true] {
        for marked in [false, true] {
            let mask = clipping_path(3, vec![fx("cropMarks", json!({}))]);
            let mut group = clip_group_on_top(2, mask);
            if !marked {
                group.set_clips(false);
                Arc::make_mut(&mut group.children_mut().unwrap()[1]).set_clipping_path(false);
            }
            if parent_effect {
                group.appearance.effects.push(fx("distort.transform", json!({"moveH": 10})));
            }
            let mut d = Document::new(400.0, 400.0);
            d.insert(d.default_layer(), 0, group).unwrap();
            let baked = bake_document(&d).unwrap();
            let mut clips = 0;
            baked.walk(|n| {
                if let Some(mask) = n.clipping_path() {
                    clips += 1;
                    assert!(mask.is_clipping_path(), "the clipping path keeps its mark");
                    let region = clip_outline(mask).unwrap().0.bounding_box();
                    assert!(region.width() < 150.0, "the square clips, not the art: {region:?}");
                }
            });
            assert_eq!(clips, usize::from(marked), "parent effect {parent_effect}");
        }
    }
}

#[test]
fn baked_text_paint_copies_have_no_clipping_marks() {
    for (fill, stroke) in [(true, false), (false, true), (true, true), (false, false)] {
        let mut text = painted_type(3, fill, stroke);
        text.appearance.effects.push(fx("path.offsetPath", json!({"offset": 2})));
        let group = clip_group_on_top(2, text);
        let mut d = Document::new(400.0, 400.0);
        d.insert(d.default_layer(), 0, group).unwrap();
        let baked = bake_document(&d).unwrap();
        let mut marks = 0;
        baked.walk(|n| {
            if n.is_clipping_path() {
                marks += 1;
                assert!(matches!(n.kind, NodeKind::Path { .. }), "only the region path is marked");
            }
        });
        assert_eq!(marks, 1, "fill={fill}, stroke={stroke}");
    }
}

/// Expanding a clip whose path is marked and on top of its art puts what it draws where an
/// unmarked clip with the path at the bottom does.
#[test]
fn expanding_a_clipping_path_on_top_keeps_the_art_it_clips() {
    let mut plain = clipping_path(3, vec![fx("distort.transform", json!({"moveH": 20}))]);
    let group = crate::expand_clipping(&clip_group_on_top(2, plain.clone())).expect("the effect expands");
    let [art, clip] = group.children().unwrap().as_slice() else { panic!("the clip keeps its two members: {group:?}") };
    assert_eq!(art.id, NodeId(102), "the art stays below");
    assert!(clip.is_clipping_path() && near_rect(bounds(clip), Rect::new(70.0, 50.0, 170.0, 150.0)), "{clip:?}");

    // A painted path clips from the bottom of its new group, its fill right above it.
    plain.appearance.items = Appearance::basic(blue(), Paint::None, 0.0).items;
    let group = crate::expand_clipping(&clip_group_on_top(2, plain)).expect("the fill becomes art");
    let (clip, mut clipped) = vectorcraft_doc::split_clipping_path(group.children().unwrap()).unwrap();
    assert!(near_rect(bounds(clip), Rect::new(70.0, 50.0, 170.0, 150.0)), "{clip:?}");
    assert!(clipped.next().is_some_and(|c| paints(c, true) && !c.is_clipping_path()), "the fill is behind the art");
    assert_eq!(clipped.next().map(|c| c.id), Some(NodeId(102)));
}
