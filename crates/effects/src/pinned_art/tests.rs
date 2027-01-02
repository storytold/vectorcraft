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

/// In a group with Merge, a gradient that would equal the placed one of another shape once it is pinned stays fitted,
/// because Merge would then join the two shapes.
#[test]
fn a_gradient_stays_fitted_where_merge_would_join_its_shape_to_another() {
    let doc = Document::new(400.0, 200.0);
    let grown_left = || with(left(), vec![offset(15.0)]);
    let pinned = pinned_as_drawn(&doc, &merged(vec![black(2, RIGHT), grown_left()])).unwrap();
    assert_eq!(vectors(&pinned), [GROWN], "beside a black shape");
    let placed = pinned.children().unwrap()[1].appearance.items[0].paint().clone();

    let art = merged(vec![filled(2, RIGHT, placed.clone()), grown_left()]);
    assert_eq!(drawn_rows(&doc, art.clone()).len(), 2);
    let both_placed = merged(vec![filled(2, RIGHT, placed.clone()), with(filled(1, LEFT, placed), vec![offset(15.0)])]);
    assert_eq!(drawn_rows(&doc, both_placed).len(), 1, "equal fills are joined");
    assert_eq!(pinned_as_drawn(&doc, &art), None);
}

/// A gradient in a linked opacity mask stays fitted when pinning it would join two shapes in the mask.
#[test]
fn a_mask_gradient_stays_fitted_where_merge_would_join_its_shape_to_another() {
    let doc = Document::new(400.0, 200.0);
    let in_mask = |art| masked(with(black(3, LEFT), vec![offset(15.0)]), art);
    let grown_left = || with(left(), vec![offset(15.0)]);
    let pinned = pinned_as_drawn(&doc, &in_mask(merged(vec![black(2, RIGHT), grown_left()]))).unwrap();
    assert_eq!(vectors(&pinned), [GROWN], "beside a black shape in the mask");
    let mask = pinned.extras().mask.as_deref().unwrap();
    let placed = mask.art.children().unwrap()[1].appearance.items[0].paint().clone();

    let art = in_mask(merged(vec![filled(2, RIGHT, placed.clone()), grown_left()]));
    assert_eq!(drawn_rows(&doc, art.clone()).len(), 2);
    let both_placed = in_mask(merged(vec![filled(2, RIGHT, placed.clone()), with(filled(1, LEFT, placed), vec![offset(15.0)])]));
    assert_eq!(drawn_rows(&doc, both_placed).len(), 1, "equal fills in the mask are joined");
    assert_eq!(pinned_as_drawn(&doc, &art), None);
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
    // The object at `index` has an effect on its fill, and the other one has none.
    let effect_on_one = |index: usize| {
        let mut art = pair(with(gradient.clone(), vec![offset(15.0)]));
        let object = Arc::make_mut(&mut art.children_mut().unwrap()[index]);
        object.appearance.items[0].effects_mut().push(offset(15.0));
        art
    };
    let cases = [
        ("an effect on the fill of the first object too", effect_on_one(0)),
        ("an effect on the fill of the second object too", effect_on_one(1)),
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

/// The gradients stay fitted in art with too many objects to look at. Here each of 40 levels has two objects with one
/// mask, whose art is the level below, so the objects count more than 2^40 and only 120 are stored.
#[test]
fn masks_that_share_their_art_at_each_level_end_the_search() {
    let mut art = left();
    for _ in 0..40 {
        let first = masked(left(), art);
        let second = Node { id: NodeId(2), ..first.clone() };
        art = group(vec![first, second]);
    }
    assert!(pinned_as_drawn(&Document::new(400.0, 200.0), &with(art, vec![offset(15.0)])).is_none());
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
