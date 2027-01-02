//! Where the gradients that effects fit to the shapes they make are pinned in the art they come from.

use craft_geom::{FillRule, shapes};
use serde_json::{Value, json};
use vectorcraft_doc::color::{Color, Gradient, GradientPaint};
use vectorcraft_doc::{Effect, ImageObject, NodeId, OpacityMask, ShapeMode, StrokeLayer};

use super::*;

/// 80 × 60 points, centered on (80, 80).
const LEFT: Rect = Rect::new(40.0, 50.0, 120.0, 110.0);
/// 60 × 60 points, over the right end of [`LEFT`].
const RIGHT: Rect = Rect::new(100.0, 50.0, 160.0, 110.0);
/// The vector of a gradient across [`LEFT`] grown by 15 points on each side.
const GROWN: Option<[f64; 4]> = Some([25.0, 80.0, 135.0, 80.0]);

/// Where each gradient starts and ends, as x, y, x, y to the hundredth of a point. `None` for one that is fitted.
type Vectors = Vec<Option<[f64; 4]>>;

fn hundredths(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// The vectors of the gradients in `art`, those of its opacity masks too.
fn vectors(art: &Node) -> Vectors {
    let mut out = vec![];
    vectorcraft_doc::swatches::walk_with_masks(art, &mut |n| {
        let gradients = n.appearance.items.iter().filter_map(gradient);
        out.extend(gradients.map(|g| g.geom.map(|v| [v.start.x, v.start.y, v.end.x, v.end.y].map(hundredths))));
    });
    out
}

/// A fitted gradient from white to black.
fn ramp(kind: GradientKind) -> Paint {
    Paint::Gradient(Box::new(GradientPaint::new(Gradient { kind, ..Gradient::default() })))
}

fn filled(id: u64, r: Rect, paint: Paint) -> Node {
    Node::path(NodeId(id), shapes::rectangle(r), Appearance::basic(paint, Paint::None, 0.0))
}

fn left() -> Node {
    filled(1, LEFT, ramp(GradientKind::Linear))
}

fn right() -> Node {
    filled(2, RIGHT, ramp(GradientKind::Linear))
}

fn black(id: u64, r: Rect) -> Node {
    filled(id, r, Paint::solid(Color::BLACK))
}

fn group(members: Vec<Node>) -> Node {
    Node::group(NodeId(10), members.into_iter().map(Arc::new).collect())
}

/// `n` with a gradient fill of its own.
fn with_fill(mut n: Node) -> Node {
    n.appearance = Appearance::basic(ramp(GradientKind::Linear), Paint::None, 0.0).into();
    n
}

fn with(mut n: Node, effects: Vec<Effect>) -> Node {
    n.appearance.effects = effects;
    n
}

fn fx(id: &str, params: Value) -> Effect {
    Effect { id: id.into(), params, visible: true }
}

fn offset(by: f64) -> Effect {
    fx("path.offsetPath", json!({ "offset": by }))
}

fn transform(params: Value) -> Effect {
    fx("distort.transform", params)
}

/// A group of `members` with Merge.
fn merged(members: Vec<Node>) -> Node {
    with(group(members), vec![fx("pathfinder.merge", json!({}))])
}

/// `n` with an opacity mask that shows `art`.
fn masked(mut n: Node, art: Node) -> Node {
    n.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
    n
}

/// The gradients that `art` draws, each at the place where it shows, by the left and then the top of their boxes.
fn shown(doc: &Document, art: &Node) -> Vec<Appearance> {
    let box_of = |row: &Row| row.fit.expect("a box that the gradient fits");
    let mut rows = drawn_rows(doc, art.clone());
    rows.sort_by(|a, b| box_of(a).x0.total_cmp(&box_of(b).x0).then(box_of(a).y0.total_cmp(&box_of(b).y0)));
    rows.iter().map(Row::shown).collect()
}

/// An object of each kind whose gradient shows on a shape that effects make, with the vectors its gradients get.
fn reshaped() -> Vec<(&'static str, Node, Vectors)> {
    let mut on_the_fill = left();
    on_the_fill.appearance.items[0].effects_mut().push(offset(15.0));
    let stroked = Node::path(NodeId(1), shapes::rectangle(LEFT), Appearance::basic(Paint::None, ramp(GradientKind::Linear), 14.0));
    let parts = [Rect::new(40.0, 50.0, 80.0, 110.0), Rect::new(100.0, 50.0, 120.0, 110.0)];
    let children = parts.iter().zip(3..).map(|(r, id)| Arc::new(filled(id, *r, Paint::None))).collect();
    let compound = with_fill(Node::new(NodeId(1), NodeKind::Compound { children, rule: FillRule::NonZero }));
    let picture = ImageObject {
        key: "picture".into(),
        width: 80,
        height: 60,
        xf: Affine::translate((40.0, 50.0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut image = Node::new(NodeId(1), NodeKind::Image(Box::new(picture)));
    let mut frame = AppearanceItem::Stroke(StrokeLayer::new(ramp(GradientKind::Linear), 14.0));
    frame.effects_mut().push(fx("convertToShape.rectangle", json!({"extraW": 30, "extraH": 30})));
    image.appearance.items = vec![frame];
    let ramped = |id: u64, r: Rect| filled(id, r, ramp(GradientKind::Linear));
    let inside = ramped(3, Rect::new(60.0, 70.0, 100.0, 90.0));
    let paler = Node { opacity: 0.5, ..ramped(3, Rect::new(60.0, 30.0, 100.0, 80.0)) };
    let moved = with(ramped(2, Rect::new(200.0, 50.0, 260.0, 110.0)), vec![transform(json!({"moveH": -100.3}))]);
    let hidden_solid = Node { visible: false, ..with(black(2, RIGHT), vec![fx(crate::solids::EXTRUDE, json!({}))]) };
    let mut radial = ramp(GradientKind::Radial);
    if let Paint::Gradient(g) = &mut radial {
        g.angle = 1e6;
        g.geom =
            Some(GradientGeom { start: Point::new(130.0, 80.0), end: Point::new(150.0, 80.0), aspect: 1.0, focal: Some(Point::new(134.0, 84.0)) });
    }
    // With the left shape, the bar makes an L that has the black and the last shape in its empty corner.
    let bar = ramped(3, Rect::new(40.0, 100.0, 260.0, 150.0));
    let corner = [black(4, Rect::new(130.0, 60.0, 150.0, 80.0)), ramped(5, Rect::new(200.0, 50.0, 260.0, 90.0))];
    vec![
        ("an effect on an object", with(left(), vec![offset(15.0)]), vec![GROWN]),
        ("an effect on a fill", on_the_fill, vec![GROWN]),
        ("a stroke", with(stroked, vec![offset(15.0)]), vec![Some([18.0, 80.0, 142.0, 80.0])]),
        ("a compound path", with(compound, vec![offset(15.0)]), vec![GROWN]),
        ("an image's stroke", image, vec![Some([18.0, 80.0, 142.0, 80.0])]),
        ("a hidden object", Node { visible: false, ..with(left(), vec![offset(15.0)]) }, vec![GROWN]),
        ("a move after it", with(left(), vec![offset(15.0), transform(json!({"moveH": 30}))]), vec![GROWN]),
        ("a turn after it", with(left(), vec![offset(15.0), transform(json!({"rotate": 30}))]), vec![GROWN]),
        ("a warp after it", with(left(), vec![offset(15.0), fx("warp.arc", json!({"bend": 50}))]), vec![GROWN]),
        ("copies of it", with(left(), vec![offset(15.0), transform(json!({"moveH": 200, "copies": 1}))]), vec![GROWN]),
        ("an uneven scale after it", with(left(), vec![offset(15.0), transform(json!({"scaleH": 200}))]), vec![GROWN]),
        ("the members of a group", with(group(vec![left(), right()]), vec![offset(15.0)]), vec![GROWN, Some([85.0, 80.0, 175.0, 80.0])]),
        (
            "a gradient beside one with a large angle",
            with(group(vec![left(), filled(2, RIGHT, radial)]), vec![offset(15.0)]),
            vec![GROWN, Some([130.0, 80.0, 150.0, 80.0])],
        ),
        ("a group with a hidden 3D object", with(group(vec![left(), hidden_solid]), vec![offset(15.0)]), vec![GROWN]),
        ("an effect in an effect", with(group(vec![with(left(), vec![offset(15.0)])]), vec![offset(10.0)]), vec![Some([15.0, 80.0, 145.0, 80.0])]),
        ("a group's fill", with(with_fill(group(vec![black(1, LEFT)])), vec![offset(15.0)]), vec![GROWN]),
        ("a fill in a group", with(Node::group(NodeId(11), vec![Arc::new(with_fill(group(vec![black(1, LEFT)])))]), vec![offset(15.0)]), vec![GROWN]),
        ("Add", with(group(vec![left(), right()]), vec![fx("pathfinder.add", json!({}))]), vec![None, Some([40.0, 80.0, 160.0, 80.0])]),
        ("Subtract", with(group(vec![left(), right()]), vec![fx("pathfinder.subtract", json!({}))]), vec![Some([40.0, 80.0, 100.0, 80.0]), None]),
        ("Merge", merged(vec![left(), right()]), vec![Some([40.0, 80.0, 160.0, 80.0]); 2]),
        (
            "Merge of a shape that an effect moves",
            merged(vec![left(), moved]),
            vec![Some([40.0, 80.0, 159.7, 80.0]), Some([140.3, 80.0, 260.0, 80.0])],
        ),
        // Merge joins equal fills, so the fill that has its place already is pinned with the other one.
        ("Merge of a shape and one inside it", merged(vec![left(), inside]), vec![Some([40.0, 80.0, 120.0, 80.0]); 2]),
        (
            "Merge with a shape apart",
            merged([left(), bar].into_iter().chain(corner).collect()),
            vec![Some([40.0, 100.0, 260.0, 100.0]), Some([40.0, 100.0, 260.0, 100.0]), Some([200.0, 70.0, 260.0, 70.0])],
        ),
        (
            "Merge under a paler shape",
            merged(vec![left(), right(), paler]),
            vec![Some([40.0, 80.0, 160.0, 80.0]), Some([40.0, 80.0, 160.0, 80.0]), Some([60.0, 55.0, 100.0, 55.0])],
        ),
        ("a compound shape", compound_shape(), vec![Some([40.0, 80.0, 100.0, 80.0])]),
        ("an opacity mask", masked(black(2, LEFT), with(left(), vec![offset(15.0)])), vec![GROWN]),
    ]
}

/// [`LEFT`] without [`RIGHT`], filled with a gradient.
fn compound_shape() -> Node {
    let mut front = black(2, RIGHT);
    front.extras_mut().shape_mode = ShapeMode::Subtract;
    let mut shape = with_fill(group(vec![black(1, LEFT), front]));
    shape.extras_mut().compound_shape = true;
    shape
}

/// A gradient gets the place that the effects carry to where it shows, and the art draws as before. One that the art
/// does not show stays fitted.
#[test]
fn a_gradient_is_pinned_where_the_effects_draw_it() {
    let doc = Document::new(400.0, 200.0);
    for (name, art, expected) in reshaped() {
        let pinned = pinned_as_drawn(&doc, &art).unwrap_or_else(|| panic!("{name}: no gradient was pinned"));
        assert_eq!(vectors(&pinned), expected, "{name}");
        let (before, after) = (shown(&doc, &art), shown(&doc, &pinned));
        assert_eq!(before.len(), after.len(), "{name}");
        for (before, after) in before.iter().zip(&after) {
            assert!(before.approx_eq(after), "{name}: {before:?} {after:?}");
        }
    }
}

/// In a large group with Merge each gradient gets the place of the shape that its own rectangle is joined to: here 144
/// pairs of rectangles that lie side by side, apart from the other pairs.
#[test]
fn the_gradients_of_many_merged_shapes_get_the_places_of_their_own_shapes() {
    let doc = Document::new(1200.0, 1080.0);
    let paint = left().appearance.items[0].paint().clone();
    let mut members = vec![];
    let mut expected = vec![];
    for col in 0..12 {
        for row in 0..12 {
            let (x, y) = (f64::from(col) * 100.0, f64::from(row) * 90.0);
            let id = 100 + members.len() as u64;
            members.push(filled(id, Rect::new(x, y, x + 40.0, y + 60.0), paint.clone()));
            members.push(filled(id + 1, Rect::new(x + 40.0, y, x + 80.0, y + 60.0), paint.clone()));
            expected.extend([Some([x, y + 30.0, x + 80.0, y + 30.0]); 2]);
        }
    }
    let art = merged(members);
    let pinned = pinned_as_drawn(&doc, &art).unwrap();
    assert_eq!(vectors(&pinned), expected);
    let (before, after) = (shown(&doc, &art), shown(&doc, &pinned));
    assert_eq!(before.len(), 144);
    assert_eq!(after.len(), before.len());
    for (before, after) in before.iter().zip(&after) {
        assert!(before.approx_eq(after), "{before:?} {after:?}");
    }
}

/// The fill of a group without effects of its own paints its members' shapes without their effects, so its gradient fits
/// the box of the group.
#[test]
fn the_fill_of_a_plain_group_stays_fitted_beside_a_reshaped_member() {
    let art = with_fill(group(vec![with(left(), vec![offset(15.0)])]));
    let pinned = pinned_as_drawn(&Document::new(400.0, 200.0), &art).unwrap();
    assert_eq!(vectors(&pinned), [None, GROWN]);
}

/// A radial gradient keeps the aspect ratio that it has on every box, and a freeform gradient gets the points that are
/// spread over the box it is drawn in.
#[test]
fn an_aspect_ratio_and_automatic_points_are_pinned_with_the_gradient() {
    let doc = Document::new(400.0, 200.0);
    let grown = |paint: Paint| {
        let pinned = pinned_as_drawn(&doc, &with(filled(1, LEFT, paint), vec![offset(15.0)])).unwrap();
        (vectors(&pinned), pinned.appearance.items.iter().find_map(gradient).unwrap().clone())
    };
    let mut oval = ramp(GradientKind::Radial);
    if let Paint::Gradient(g) = &mut oval {
        g.shape = Some(GradientGeom { start: Point::ORIGIN, end: Point::new(1.0, 0.0), aspect: 0.5, focal: None });
    }
    let (at, oval) = grown(oval);
    assert_eq!(at, [Some([80.0, 80.0, 135.0, 80.0])]);
    assert_eq!((oval.geom.unwrap().aspect, oval.shape), (0.5, None));

    let (_, freeform) = grown(ramp(GradientKind::Freeform));
    let points: Vec<[f64; 2]> = freeform.freeform.unwrap().points.iter().map(|p| [p.at.x, p.at.y].map(hundredths)).collect();
    assert_eq!(points, [[52.5, 57.5], [107.5, 57.5], [107.5, 102.5], [52.5, 102.5]]);
}

/// Two objects with one opacity mask have one mask afterward. Its art is made again only when a gradient in it is pinned.
#[test]
fn objects_go_on_sharing_an_opacity_mask() {
    let doc = Document::new(400.0, 200.0);
    let pair = |art: Node| {
        let first = masked(left(), art);
        let second = Node { id: NodeId(2), ..first.clone() };
        group(vec![first, second])
    };
    let mask_art = |art: &Node| -> Vec<Arc<Node>> {
        let masks = art.children().into_iter().flatten().filter_map(|n| n.extras().mask.as_deref());
        masks.map(|mask| mask.art.clone()).collect()
    };
    let gradient = filled(5, LEFT, ramp(GradientKind::Linear));
    let cases = [
        ("an effect on the art of the mask", pair(with(gradient.clone(), vec![offset(15.0)]))),
        ("an effect on the group", with(pair(gradient), vec![offset(15.0)])),
    ];
    for (name, art) in cases {
        let pinned = mask_art(&pinned_as_drawn(&doc, &art).unwrap());
        assert_eq!(pinned.len(), 2, "{name}");
        assert!(Arc::ptr_eq(&pinned[0], &pinned[1]), "{name}");
        assert_eq!(vectors(&pinned[0]), [GROWN], "{name}");
    }

    let art = with(pair(black(5, LEFT)), vec![offset(15.0)]);
    let pinned = pinned_as_drawn(&doc, &art).unwrap();
    assert_eq!(vectors(&pinned), [GROWN, GROWN]);
    let (before, after) = (mask_art(&art), mask_art(&pinned));
    assert_eq!(after.len(), 2);
    assert!(Arc::ptr_eq(&before[0], &after[0]) && Arc::ptr_eq(&before[0], &after[1]));
}

/// Two objects that share an opacity mask, whose art is two such objects again, `levels` deep.
fn nested_shared_masks(levels: u64) -> Node {
    (0..levels).fold(left(), |art, _| {
        let first = masked(left(), art);
        let second = Node { id: NodeId(2), ..first.clone() };
        group(vec![first, second])
    })
}

/// Each level of masks that two objects share doubles the objects to go through. Past the limit, an object keeps all its
/// gradients fitted and its effects are not drawn. The object beside it is still pinned.
#[test]
fn an_object_with_too_many_shared_mask_objects_keeps_its_gradients_fitted() {
    let repeated = [0, 1, 3, 16].map(|levels| repeated_mask_objects(&nested_shared_masks(levels)));
    assert_eq!(repeated, [0, 1, 19, 262_092]);

    let doc = Document::new(400.0, 200.0);
    let reshaped = |levels: u64| Arc::new(with(nested_shared_masks(levels), vec![offset(15.0)]));
    let pinned = pinned_as_drawn(&doc, &reshaped(2)).unwrap();
    assert_eq!(vectors(&pinned)[0], GROWN);

    // The first count is just past the limit. The last one is over four billion.
    for levels in [16, 30] {
        let members = [reshaped(levels), Arc::new(with(left(), vec![offset(15.0)]))];
        let (pinned, drawn) = pinned_counting(&doc, &members);
        let pinned = pinned.unwrap();
        let after = pinned.children().unwrap();
        assert!(Arc::ptr_eq(&members[0], &after[0]), "{levels} levels");
        assert_eq!(vectors(&after[1]), [GROWN], "{levels} levels");
        assert_eq!(drawn, 2, "{levels} levels: only the effects of the other object are drawn");
    }
}

/// What [`pinned_as_drawn`] gives for a group of `members`, and how many times it drew the effects of some art.
fn pinned_counting(doc: &Document, members: &[Arc<Node>]) -> (Option<Node>, usize) {
    let before = EFFECTS_DRAWN.get();
    let pinned = pinned_as_drawn(doc, &Node::group(NodeId(10), members.to_vec()));
    (pinned, EFFECTS_DRAWN.get() - before)
}

/// A copy of `n` in which no object is one of `n`.
fn apart(n: &Arc<Node>) -> Arc<Node> {
    let mut copy = Node::clone(n);
    for child in copy.children_mut().into_iter().flatten() {
        *child = apart(child);
    }
    Arc::new(copy)
}

/// After one of many objects changes, only its effects are drawn again, also when the change is undone or redone. The
/// result is the one of art that was never pinned before.
#[test]
fn only_the_effects_of_a_changed_object_are_drawn_again() {
    let doc = Document::new(400.0, 200.0);
    for count in [100_u64, 400] {
        let object = |i: u64| {
            let (x, y) = ((i % 20) as f64 * 100.0, (i / 20) as f64 * 90.0);
            Arc::new(with(filled(100 + i, Rect::new(x, y, x + 40.0, y + 60.0), ramp(GradientKind::Linear)), vec![offset(15.0)]))
        };
        let original: Vec<_> = (0..count).map(object).collect();
        let mut edited = original.clone();
        Arc::make_mut(&mut edited[40]).appearance.effects = vec![offset(20.0)];
        // The effects of each object are drawn as they are and with the probes.
        let (first, drawn) = pinned_counting(&doc, &original);
        assert_eq!(drawn as u64, 2 * count, "{count} objects");
        let steps = [("the same art", &original, 0), ("an edit", &edited, 2), ("undo", &original, 0), ("redo", &edited, 0)];
        for (name, members, expected) in steps {
            let (pinned, drawn) = pinned_counting(&doc, members);
            assert_eq!(drawn, expected, "{name} of {count} objects");
            let fresh: Vec<_> = members.iter().map(apart).collect();
            assert!(pinned.is_some() && pinned == pinned_counting(&doc, &fresh).0, "{name} of {count} objects");
        }
        let at = |pinned: Option<Node>| vectors(&pinned.unwrap())[40];
        assert_eq!(at(first), Some([-15.0, 210.0, 55.0, 210.0]), "{count} objects");
        assert_eq!(at(pinned_counting(&doc, &edited).0), Some([-20.0, 210.0, 60.0, 210.0]), "{count} objects");
    }
}

/// An object that is changed in place, with no other holder, gives its new result.
#[test]
fn an_object_that_changes_in_place_is_drawn_again() {
    let doc = Document::new(400.0, 200.0);
    let mut members = [Arc::new(with(left(), vec![offset(15.0)]))];
    for (by, x) in [(15.0, 25.0), (20.0, 20.0), (15.0, 25.0), (30.0, 10.0)] {
        Arc::make_mut(&mut members[0]).appearance.effects = vec![offset(by)];
        let pinned = pinned_counting(&doc, &members).0.unwrap();
        assert_eq!(vectors(&pinned), [Some([x, 80.0, 160.0 - x, 80.0])], "an offset of {by}");
    }
}

/// Each kind of object gives the same result when it is pinned again. The effects of one that reads nothing else are
/// not drawn again for it.
#[test]
fn objects_of_each_kind_are_pinned_alike_again() {
    let doc = Document::new(400.0, 200.0);
    let drawn_again = ["an image's stroke", "a group with a hidden 3D object", "an opacity mask"];
    for (name, art, expected) in reshaped() {
        // In a group without effects, the object is two levels deep.
        let inner = Arc::new(art);
        for members in [vec![inner.clone()], vec![Arc::new(Node::group(NodeId(20), vec![inner]))]] {
            let members: Vec<_> = members.iter().map(apart).collect();
            let (first, drawn) = pinned_counting(&doc, &members);
            assert!(drawn > 0, "{name}: the effects are drawn once");
            let (second, again) = pinned_counting(&doc, &members);
            assert_eq!(again > 0, drawn_again.contains(&name), "{name}: drawn {again} times again");
            assert_eq!(first, second, "{name}");
            assert_eq!(vectors(&second.unwrap()), expected, "{name}");
        }
    }
}

/// The effects around a symbol instance or a brushed stroke are drawn again each time: what they show can change while
/// the object stays the same.
#[test]
fn effects_around_art_of_the_document_are_drawn_again() {
    let doc = Document::new(400.0, 200.0);
    let instance = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
    let mut brushed = Node::path(NodeId(2), shapes::rectangle(RIGHT), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0));
    brushed.appearance.stroke_mut().unwrap().brush = Some("Dots".into());
    for (name, member) in [("an instance", instance), ("a brushed stroke", brushed)] {
        let members = [Arc::new(with(group(vec![left(), member]), vec![offset(15.0)]))];
        let (first, drawn) = pinned_counting(&doc, &members);
        let (second, again) = pinned_counting(&doc, &members);
        assert_eq!(vectors(&first.clone().unwrap())[0], GROWN, "{name}");
        assert_eq!((again, second), (drawn, first), "{name}");
        assert!(drawn > 0, "{name}");
    }
}

/// A result that was made while the work was cancelled, or without room for the steps of the effects, is not given
/// again.
#[test]
fn a_result_that_was_cut_short_is_not_kept() {
    use vectorcraft_doc::cancel::{CancelToken, scope};

    let doc = Document::new(400.0, 200.0);
    let member = || [Arc::new(with(left(), vec![offset(15.0)]))];
    let [cancelled, limited] = [member(), member()];
    let token = CancelToken::new();
    token.cancel();
    scope(&token, None, || pinned_counting(&doc, &cancelled));
    vectorcraft_three_d::within_geometry_work(0, || pinned_counting(&doc, &limited));
    for (name, members) in [("cancelled", cancelled), ("limited", limited)] {
        let (pinned, drawn) = pinned_counting(&doc, &members);
        assert_eq!((vectors(&pinned.unwrap()), drawn), (vec![GROWN], 2), "{name}");
    }
}

/// A gradient stays fitted where effects leave it on the box of its object, and in an object whose effects are drawn with
/// a 3D or a plug-in effect.
#[test]
fn other_art_is_left_alone() {
    let hidden = Effect { visible: false, ..offset(15.0) };
    let mut unlinked = masked(black(2, LEFT), with(left(), vec![offset(15.0)]));
    if let Some(mask) = unlinked.extras_mut().mask.as_mut() {
        mask.linked = false;
    }
    let cases = [
        ("no effect", left()),
        ("a hidden effect", with(left(), vec![hidden])),
        ("an effect that keeps the box", with(left(), vec![fx("stylize.roundCorners", json!({"radius": 10}))])),
        // A gradient is fixed to the shape that an uneven scale stretches.
        ("an uneven scale before another effect", with(left(), vec![transform(json!({"scaleH": 200})), offset(15.0)])),
        ("one color", with(black(1, LEFT), vec![offset(15.0)])),
        ("a contour gradient", with(filled(1, LEFT, ramp(GradientKind::Contour)), vec![offset(15.0)])),
        ("a 3D effect", with(left(), vec![offset(15.0), fx(crate::solids::EXTRUDE, json!({}))])),
        ("a plug-in effect", with(left(), vec![offset(15.0), fx("plugin.test.effects.none", json!({}))])),
        ("an unlinked mask", unlinked),
    ];
    for (name, art) in cases {
        assert_eq!(pinned_as_drawn(&Document::new(400.0, 200.0), &art), None, "{name}");
    }
}
