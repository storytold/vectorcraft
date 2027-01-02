//! Which strokes stay out of a halftone's dots, and where they are drawn.

use craft_geom::hit::fill_contains;
use craft_geom::{Affine, Point};
use serde_json::json;
use vectorcraft_doc::color::{ContourDirection, ContourGradient, Freeform, FreeformPoint, Gradient, GradientKind, GradientPaint, GradientStop};
use vectorcraft_doc::{BlendSpacing, BlendSpec, CharStyle, FillLayer, ImageObject, LayerColor, OpacityMask, Symbol, TextObject};

use super::*;

const BLACK: Color = Color::BLACK;
const WHITE: Color = Color::WHITE;

fn square(x: f64) -> PathData {
    shapes::rectangle(Rect::new(x, 0.0, x + 20.0, 20.0))
}

fn fill(c: Color) -> AppearanceItem {
    AppearanceItem::Fill(FillLayer::new(Paint::solid(c)))
}

fn stroke(c: Color) -> AppearanceItem {
    AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(c), 2.0))
}

fn leaf(id: u64, x: f64, items: Vec<AppearanceItem>) -> Node {
    Node::path(NodeId(id), square(x), Appearance { items, ..Default::default() })
}

fn group(id: u64, children: Vec<Node>) -> Node {
    Node::group(NodeId(id), children.into_iter().map(Arc::new).collect())
}

const RULES: Rules = Rules {
    below: true,
    fills_clips: false,
    dot_reach: 0.0,
    shadows: false,
    whole: &|_| true,
    brush_reach: &|_, _| 0.0,
    symbol_brush_reach: |_, _, _, _, _| 0.0,
    live_brush_reach: &|_, _| 0.0,
};

fn apart(nodes: Vec<Node>) -> Unstroked {
    without_white_strokes(&Document::new(100.0, 100.0), nodes, &RULES)
}

/// How many strokes were kept below and above the dots.
fn kept(nodes: Vec<Node>) -> (usize, usize) {
    let out = apart(nodes);
    (out.below.len(), out.above.len())
}

/// The stroke inside the clip groups around it.
fn stroke_of(n: &Node) -> &StrokeLayer {
    match n.children().and_then(|ch| ch.get(1)) {
        Some(inner) => stroke_of(inner),
        None => n.appearance.stroke().unwrap(),
    }
}

/// Whether clip group `n` shows point `p`.
fn shows(n: &Node, p: (f64, f64)) -> bool {
    let clip = &n.children().unwrap()[0];
    fill_contains(&clip.path_data().unwrap().to_bezpath(), FillRule::NonZero, Point::new(p.0, p.1))
}

fn assert_samples_through(out: &Unstroked) {
    let sampled = out.art[0].children().unwrap();
    assert_eq!(sampled.len(), 2);
    assert_eq!(sampled[0].appearance.items.first(), Some(&fill(BLACK)));
    assert!(sampled[0].appearance.stroke().is_none());
    assert_eq!(sampled[1].as_ref(), &out.below[0]);
}

#[test]
fn a_white_stroke_leaves_the_art_and_keeps_its_place() {
    // Above the fill.
    let out = apart(vec![leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE)])]);
    assert_eq!((out.below.len(), out.above.len()), (0, 1));
    assert_eq!(out.art[0].appearance.items, [fill(BLACK)]);
    assert_eq!(out.above[0].appearance.items, [stroke(WHITE)]);
    assert_eq!(out.above[0].path_data(), Some(&square(0.0)));
    // Below it.
    let out = apart(vec![leaf(5, 0.0, vec![stroke(WHITE), fill(BLACK)])]);
    assert_eq!((out.below.len(), out.above.len()), (1, 0));
    assert_eq!(out.below[0].appearance.items, [stroke(WHITE)]);
}

#[test]
fn screen_fill_samples_the_first_white_stroke_as_its_backdrop() {
    let under = leaf(5, 0.0, vec![stroke(WHITE)]);
    let mut screen = FillLayer::new(Paint::solid(BLACK));
    screen.blend = BlendMode::Screen;
    let out = apart(vec![under, leaf(6, 10.0, vec![AppearanceItem::Fill(screen)])]);
    assert_eq!(out.art[0], out.below[0]);
    assert_eq!((out.below.len(), out.above.len()), (1, 1));
    assert!(shows(&out.below[0], (15.0, 0.5)) && !shows(&out.below[0], (5.0, 0.5)));
    assert!(shows(&out.above[0], (5.0, 0.5)) && !shows(&out.above[0], (15.0, 0.5)));
}

#[test]
fn outline_stroke_on_a_fill_or_object_keeps_the_stroke_in_the_sample() {
    let fx = crate::new_effect("path.outlineStroke", &json!({})).unwrap();
    for on_fill in [true, false] {
        let mut n = leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE)]);
        if on_fill {
            n.appearance.items[0].effects_mut().push(fx.clone());
        } else {
            n.appearance.effects.push(fx.clone());
        }
        let out = apart(vec![n.clone()]);
        assert_eq!(out.art, [n]);
        assert!(out.below.is_empty() && out.above.is_empty());
    }
}

#[test]
fn earlier_paint_outside_its_clip_does_not_overlap_a_white_stroke() {
    for clip_x in [25.0, 40.0] {
        let earlier = clipped(leaf(5, 10.0, vec![fill(BLACK)]), square(clip_x), FillRule::NonZero);
        let outlined = leaf(6, 0.0, vec![stroke(WHITE)]);
        assert_eq!(kept(vec![earlier, outlined]), (1, 0));
    }
}

#[test]
fn a_shaped_image_row_keeps_its_white_stroke() {
    let mut image = Node::new(
        NodeId(5),
        NodeKind::Image(Box::new(ImageObject {
            key: "image".into(),
            width: 20,
            height: 20,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    let mut white = stroke(WHITE);
    white.effects_mut().push(crate::new_effect("path.outlineObject", &json!({})).unwrap());
    image.appearance.items.push(white);
    let out = apart(vec![image]);
    assert_eq!(out.below.len() + out.above.len(), 1);
    assert!(out.art[0].children().unwrap().iter().any(|n| matches!(n.kind, NodeKind::Image(_))));
}

#[test]
fn earlier_art_away_from_a_white_stroke_leaves_it_below_the_dots() {
    let outlined = leaf(6, 0.0, vec![stroke(WHITE), fill(Color::gray(0.5))]);
    assert_eq!(kept(vec![leaf(5, 60.0, vec![fill(BLACK)]), outlined]), (1, 0));
}

#[test]
fn only_the_blended_symbol_moves_a_distant_white_stroke_above_the_dots() {
    let mut doc = Document::new(100.0, 100.0);
    for (blend, kept) in [(BlendMode::Normal, (1, 0)), (BlendMode::Screen, (0, 1))] {
        let mut paint = FillLayer::new(Paint::solid(BLACK));
        paint.blend = blend;
        doc.symbols = vec![Symbol { name: "Mark".into(), art: Arc::new(leaf(5, 0.0, vec![AppearanceItem::Fill(paint)])), dynamic: false }];
        let placed = Node::new(NodeId(8), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::translate((60.0, 0.0)) });
        let outlined = leaf(6, 0.0, vec![stroke(WHITE), fill(Color::gray(0.5))]);
        let out = without_white_strokes(&doc, vec![placed, outlined], &RULES);
        assert_eq!((out.below.len(), out.above.len()), kept);
    }
}

#[test]
fn earlier_art_overlapping_a_white_stroke_puts_it_above_the_dots() {
    let outlined = leaf(6, 0.0, vec![stroke(WHITE), fill(Color::gray(0.5))]);
    assert_eq!(kept(vec![leaf(5, 10.0, vec![fill(BLACK)]), outlined]), (0, 1));
}

#[test]
fn dots_reaching_past_earlier_art_put_a_nearby_white_stroke_above_them() {
    let nodes = vec![leaf(5, 0.0, vec![fill(BLACK)]), leaf(6, 23.0, vec![stroke(WHITE)])];
    assert_eq!(kept(nodes.clone()), (1, 0));
    let out = without_white_strokes(&Document::new(100.0, 100.0), nodes, &Rules { dot_reach: 4.0, ..RULES });
    assert_eq!((out.below.len(), out.above.len()), (0, 1));
}

/// Inverted dots fill the strokes that their outline holds, so an earlier white stroke that only meets
/// one of those goes above them. The stroke of a square with a fill is not in the outline, also when
/// the fill has an effect.
#[test]
fn only_strokes_in_the_outline_of_inverted_dots_put_a_white_stroke_above_them() {
    let wide = |width: f64| AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(BLACK), width));
    let mut hidden = crate::new_effect("path.offsetPath", &json!({"offset": 5.0})).unwrap();
    hidden.visible = false;
    let mut with_effect = FillLayer::new(Paint::solid(BLACK));
    with_effect.effects.push(hidden);
    let with_effect = AppearanceItem::Fill(with_effect);
    // These strokes reach the white one, and the paths do not.
    let square = |items| leaf(6, 50.0, items);
    let line = |items| {
        let path = shapes::line(Point::new(0.0, 60.0), Point::new(20.0, 60.0));
        Node::path(NodeId(6), path, Appearance { items, ..Default::default() })
    };
    let rules = Rules { fills_clips: true, ..RULES };
    for (what, over, kept) in [
        ("a filled square", square(vec![fill(BLACK), wide(62.0)]), (1, 0)),
        ("a square whose fill has an effect", square(vec![with_effect, wide(62.0)]), (1, 0)),
        ("a square without a fill", square(vec![wide(62.0)]), (0, 1)),
        ("a line without a fill", line(vec![wide(82.0)]), (0, 1)),
        ("a line with a fill", line(vec![fill(BLACK), wide(82.0)]), (0, 1)),
    ] {
        let out = without_white_strokes(&Document::new(100.0, 100.0), vec![leaf(5, 0.0, vec![stroke(WHITE)]), over], &rules);
        assert_eq!((out.below.len(), out.above.len()), kept, "{what}");
    }
    // An open curve has a fill until its document leaves open paths without one. The stroke stops square
    // at the ends of the curve, so it reaches the white one from the middle, at a height of 75.
    let mut curve = BezPath::new();
    curve.move_to((0.0, 60.0));
    curve.curve_to((0.0, 80.0), (20.0, 80.0), (20.0, 60.0));
    let curve = Node::path(NodeId(6), PathData::from_bezpath(&curve), Appearance { items: vec![fill(BLACK), wide(120.0)], ..Default::default() });
    for (unfilled, kept) in [(false, (1, 0)), (true, (0, 1))] {
        let mut doc = Document::new(100.0, 100.0);
        doc.setup.dont_fill_open_paths = unfilled;
        let out = without_white_strokes(&doc, vec![leaf(5, 0.0, vec![stroke(WHITE)]), curve.clone()], &rules);
        assert_eq!((out.below.len(), out.above.len()), kept, "open paths without a fill: {unfilled}");
    }
}

#[test]
fn white_is_white_in_every_color_mode() {
    for white in [WHITE, Color::cmyk(0.0, 0.0, 0.0, 0.0), Color::gray(0.0), Color::lab(100.0, 0.0, 0.0)] {
        assert_eq!(kept(vec![leaf(5, 0.0, vec![fill(BLACK), stroke(white)])]), (0, 1), "{white:?}");
    }
    for other in [BLACK, Color::rgb(0.98, 1.0, 1.0), Color::cmyk(0.0, 0.0, 0.02, 0.0), Color::gray(1.0), Color::lab(97.0, 0.0, 0.0)] {
        assert_eq!(kept(vec![leaf(5, 0.0, vec![fill(BLACK), stroke(other)])]), (0, 0), "{other:?}");
    }
}

#[test]
fn a_stroke_that_shows_what_is_under_it_is_halftoned() {
    let changed = |change: &dyn Fn(&mut StrokeLayer)| {
        let mut s = StrokeLayer::new(Paint::solid(WHITE), 2.0);
        change(&mut s);
        vec![leaf(5, 0.0, vec![fill(BLACK), AppearanceItem::Stroke(s)])]
    };
    assert_eq!(kept(changed(&|_| ())), (0, 1));
    assert_eq!(kept(changed(&|s| s.opacity = 0.5)), (0, 0));
    assert_eq!(kept(changed(&|s| s.blend = BlendMode::Multiply)), (0, 0));
    assert_eq!(kept(changed(&|s| s.visible = false)), (0, 0));
    assert_eq!(kept(changed(&|s| s.effects.push(crate::new_effect("blur.gaussian", &json!({})).unwrap()))), (0, 0));

    let art = || leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE)]);
    let mut faint = group(6, vec![art()]);
    faint.opacity = 0.5;
    assert_eq!(kept(vec![faint]), (0, 0));
    let mut masked = art();
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(leaf(7, 0.0, vec![fill(WHITE)]), true)));
    assert_eq!(kept(vec![masked]), (0, 0));
}

#[test]
fn art_painted_over_a_white_stroke_cuts_it() {
    // The second square covers the right part of the first and of its stroke.
    let out = apart(vec![group(9, vec![leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE)]), leaf(6, 10.0, vec![fill(BLACK)])])]);
    assert_eq!((out.below.len(), out.above.len()), (0, 1));
    let cut = &out.above[0];
    assert!(shows(cut, (5.0, 0.0)) && !shows(cut, (15.0, 0.5)), "only the covered part is cut");
    assert_eq!(stroke_of(cut).paint, Paint::solid(WHITE));
    assert_eq!(out.art[0].children().unwrap().len(), 2, "both squares stay in the art");
    // Art away from the stroke does not cut it.
    let out = apart(vec![leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE)]), leaf(6, 60.0, vec![fill(BLACK)])]);
    assert!(out.above[0].children().is_none());
}

#[test]
fn a_nested_template_layer_neither_keeps_nor_cuts_white_strokes() {
    let mut template = Node::layer(NodeId(7), "Template", LayerColor::Preset(0));
    let NodeKind::Layer { template: flag, children, .. } = &mut template.kind else { panic!("a layer") };
    *flag = true;
    children.push(Arc::new(leaf(6, 10.0, vec![fill(BLACK), stroke(WHITE)])));

    let mut layer = Node::layer(NodeId(8), "Artwork", LayerColor::Preset(0));
    layer.children_mut().unwrap().push(Arc::new(template));
    assert!(!draws(&layer));
    assert_eq!(kept(vec![layer.clone()]), (0, 0));

    layer.children_mut().unwrap().insert(0, Arc::new(leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE)])));
    let out = apart(vec![layer]);
    assert_eq!((out.below.len(), out.above.len()), (0, 1));
    assert_eq!(out.above[0].path_data(), Some(&square(0.0)));
    assert_eq!(out.above[0].appearance.items, [stroke(WHITE)]);
}

#[test]
fn see_through_art_samples_only_the_covered_part_of_a_top_white_stroke() {
    let under_fill = |opacity: f32, rules: &Rules| {
        let mut over = FillLayer::new(Paint::solid(BLACK));
        over.opacity = opacity;
        let nodes = vec![leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE)]), leaf(6, 10.0, vec![AppearanceItem::Fill(over)])];
        without_white_strokes(&Document::new(100.0, 100.0), nodes, rules)
    };
    for rules in [RULES, Rules { below: false, ..RULES }] {
        let half = under_fill(0.5, &rules);
        assert_eq!((half.below.len(), half.above.len()), (1, 1));
        assert_samples_through(&half);
        assert!(!shows(&half.above[0], (15.0, 0.5)) && shows(&half.above[0], (5.0, 0.0)));
        assert!(shows(&half.below[0], (15.0, 0.5)) && !shows(&half.below[0], (5.0, 0.0)), "the part that shows through is under the dots");
    }
    let (clear, solid) = (under_fill(0.0, &RULES), under_fill(1.0, &RULES));
    assert!(solid.below.is_empty());
    assert_eq!(solid.art[0].appearance.items, [fill(BLACK)]);
    assert!(clear.above[0].children().is_none(), "art at 0% covers nothing");
    assert_eq!(clear.art[0].appearance.items, [fill(BLACK)]);
}

#[test]
fn only_the_top_painted_row_can_be_sampled_as_a_clipped_stroke() {
    let mut half = FillLayer::new(Paint::solid(BLACK));
    half.opacity = 0.5;
    let over = leaf(6, 10.0, vec![AppearanceItem::Fill(half.clone())]);
    let under = |last| leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE), last]);
    let mut hidden = half.clone();
    hidden.visible = false;
    let out = apart(vec![under(AppearanceItem::Fill(hidden)), over.clone()]);
    assert_samples_through(&out);
    let under = under(AppearanceItem::Fill(half));
    let out = apart(vec![under.clone(), over]);
    assert_eq!(out.art[0], under);
    assert_eq!(out.below.len(), 1);
}

#[test]
fn a_knockout_group_can_show_the_white_stroke_under_it() {
    let under = leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE)]);
    let mut translucent = leaf(7, 10.0, vec![fill(BLACK)]);
    translucent.opacity = 0.5;
    for (knockout, knockout_shape) in [(Knockout::On, false), (Knockout::Neutral, true)] {
        let mut over = group(9, vec![leaf(6, 10.0, vec![fill(BLACK)]), translucent.clone()]);
        over.knockout = knockout;
        over.knockout_shape = knockout_shape;
        let out = apart(vec![under.clone(), over]);
        assert_eq!(out.below.len(), 1);
        assert_samples_through(&out);
        assert!(shows(&out.below[0], (15.0, 0.5)));
    }
}

/// The stroke goes above the dots of its own fill. With a see-through object over it in the same group,
/// which removes the art under it there, the stroke stays in the sample.
#[test]
fn a_knockout_group_keeps_its_white_strokes_unless_it_removes_art() {
    let framed = || leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE)]);
    let translucent = |x| {
        let mut n = leaf(7, x, vec![fill(BLACK)]);
        n.opacity = 0.5;
        n
    };
    let knocking = |members: Vec<Node>| {
        let mut n = group(9, members);
        n.knockout = Knockout::On;
        n
    };
    assert_eq!(kept(vec![knocking(vec![framed(), leaf(6, 10.0, vec![fill(BLACK)])])]), (0, 1), "opaque art over it");
    assert_eq!(kept(vec![knocking(vec![framed(), translucent(60.0)])]), (0, 1), "see-through art beside it");
    let over = vec![knocking(vec![framed(), translucent(10.0)])];
    let out = apart(over.clone());
    assert_eq!((out.art, out.below.len(), out.above.len()), (over, 0, 0), "see-through art over it");
    // A group inside it takes its knockout, but for one that is off.
    for (knockout, strokes) in [(Knockout::Neutral, (0, 0)), (Knockout::Off, (1, 1))] {
        let mut inner = group(8, vec![framed(), translucent(10.0)]);
        inner.isolate = true;
        inner.knockout = knockout;
        assert_eq!(kept(vec![knocking(vec![inner])]), strokes, "in a group with {knockout:?}");
    }
    let opaque = knocking(vec![leaf(6, 10.0, vec![fill(BLACK)]), leaf(7, 12.0, vec![fill(BLACK)])]);
    assert_eq!(kept(vec![framed(), opaque]), (0, 1), "opaque members hide the stroke below the group");
}

#[test]
fn a_translucent_freeform_point_leaves_part_of_the_white_stroke_in_the_sample() {
    let under = leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE)]);
    let mut paint = GradientPaint::new(Gradient::new(GradientKind::Freeform, Gradient::default().stops));
    for opacity in [1.0, 0.5] {
        paint.freeform = Some(Freeform {
            points: vec![
                FreeformPoint { opacity, ..FreeformPoint::new(Point::new(12.0, 4.0), BLACK) },
                FreeformPoint::new(Point::new(28.0, 16.0), BLACK),
            ],
            ..Default::default()
        });
        let over = leaf(6, 10.0, vec![AppearanceItem::Fill(FillLayer::new(Paint::Gradient(Box::new(paint.clone()))))]);
        let out = apart(vec![under.clone(), over]);
        assert!(!out.uncut);
        if opacity < 1.0 {
            assert_samples_through(&out);
        } else {
            assert_eq!(out.art[0].appearance.items, [fill(BLACK)]);
        }
    }
}

#[test]
fn blurred_art_over_a_white_stroke_is_sampled_with_the_stroke() {
    for on_object in [true, false] {
        let blur = crate::new_effect("blur.gaussian", &json!({"radius": 4})).unwrap();
        let mut over = leaf(6, 10.0, vec![fill(BLACK)]);
        if on_object {
            over.appearance.effects.push(blur);
        } else {
            over.appearance.items[0].effects_mut().push(blur);
        }
        let out = apart(vec![leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE)]), over]);
        assert_eq!((out.below.len(), out.above.len()), (1, 1));
        assert_samples_through(&out);
        // The dots' outline does not take in the area the blur may reach.
        let shape = out.shape.as_ref().unwrap();
        assert_eq!(shape.len(), 2);
        assert_eq!(shape[0].appearance.items, [fill(BLACK)]);
        assert!(shows(&out.below[0], (8.0, 0.5)) && !shows(&out.below[0], (2.0, 0.5)));
        assert!(shows(&out.above[0], (2.0, 0.5)) && !shows(&out.above[0], (8.0, 0.5)));
    }
}

#[test]
fn live_halftone_covers_strokes_through_gaps_and_past_its_path() {
    for grouped in [false, true] {
        let path = leaf(6, 14.0, vec![fill(BLACK)]);
        let mut dots = if grouped { group(7, vec![path]) } else { path };
        dots.appearance.effects.push(crate::new_effect(super::super::HALFTONE, &json!({"clip": false, "frequency": 20})).unwrap());

        let under = leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE)]);
        let out = apart(vec![under, dots.clone()]);
        assert_eq!((out.below.len(), out.above.len()), (1, 1));
        assert_samples_through(&out);
        assert!(shows(&out.below[0], (10.0, 0.5)) && shows(&out.below[0], (18.0, 0.5)));
        assert!(shows(&out.above[0], (2.0, 0.5)) && !shows(&out.above[0], (10.0, 0.5)));

        assert_eq!(kept(vec![dots, leaf(5, -10.0, vec![stroke(WHITE)])]), (0, 1));
    }
}

#[test]
fn outward_contour_paint_reaches_a_white_stroke_past_the_path() {
    let gradient = GradientPaint {
        contour: Some(ContourGradient { distance: 8.0, direction: ContourDirection::Outward, ..Default::default() }),
        ..GradientPaint::new(Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, BLACK), GradientStop::new(1.0, WHITE)]))
    };
    let paint = Paint::Gradient(Box::new(gradient));
    for (item, covered) in
        [(AppearanceItem::Fill(FillLayer::new(paint.clone())), (19.5, 0.5)), (AppearanceItem::Stroke(StrokeLayer::new(paint, 2.0)), (17.5, 0.5))]
    {
        let under = leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE)]);
        let out = apart(vec![under, leaf(6, 26.0, vec![item])]);
        assert_eq!((out.below.len(), out.above.len()), (1, 1));
        assert_samples_through(&out);
        assert!(shows(&out.below[0], covered) && !shows(&out.above[0], covered));
        assert!(shows(&out.above[0], (0.5, 10.0)) && !shows(&out.below[0], (0.5, 10.0)));
    }
}

#[test]
fn a_shadow_reaches_a_white_stroke_past_the_objects_path() {
    let shadow = crate::new_effect("stylize.dropShadow", &json!({"x": -10, "y": 0, "blur": 0})).unwrap();
    let mut object = leaf(6, 28.0, vec![fill(BLACK)]);
    object.appearance.effects.push(shadow.clone());
    let mut row = leaf(6, 28.0, vec![fill(BLACK)]);
    row.appearance.items[0].effects_mut().push(shadow.clone());
    let mut container = group(7, vec![leaf(6, 28.0, vec![fill(BLACK)])]);
    container.appearance.effects.push(shadow);
    for over in [object, row, container] {
        let under = leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE)]);
        let out = apart(vec![under, over]);
        assert_eq!((out.below.len(), out.above.len()), (1, 1));
        assert_samples_through(&out);
        assert!(shows(&out.below[0], (19.0, 0.5)) && !shows(&out.above[0], (19.0, 0.5)));
        assert!(shows(&out.above[0], (2.0, 0.5)) && !shows(&out.below[0], (2.0, 0.5)));
    }
}

#[test]
fn a_later_fills_shadow_covers_the_same_paths_white_stroke() {
    let mut top = fill(BLACK);
    top.effects_mut().push(crate::new_effect("stylize.dropShadow", &json!({"x": 5, "y": 0, "blur": 0})).unwrap());
    let n = leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE), top]);
    let out = apart(vec![n.clone()]);
    assert_eq!(out.art, [n]);
    assert_eq!((out.below.len(), out.above.len()), (1, 1));
    assert!(shows(&out.below[0], (20.5, 10.0)) && !shows(&out.above[0], (20.5, 10.0)));
    assert!(shows(&out.above[0], (-0.5, 10.0)) && !shows(&out.below[0], (-0.5, 10.0)));
}

#[test]
fn a_shadow_cuts_only_the_earlier_objects_white_stroke() {
    let shadow = crate::new_effect("stylize.dropShadow", &json!({"x": -10, "y": 0, "blur": 0})).unwrap();
    let later = leaf(6, 28.0, vec![fill(BLACK), stroke(WHITE)]);
    let mut object = later.clone();
    object.appearance.effects.push(shadow.clone());
    let mut row = later.clone();
    row.appearance.items[1].effects_mut().push(shadow.clone());
    let mut container = group(7, vec![later]);
    container.appearance.effects.push(shadow);
    for over in [object, row, container] {
        let under = leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE)]);
        let out = apart(vec![under, over]);
        assert_eq!((out.below.len(), out.above.len()), (1, 2));
        assert!(shows(&out.below[0], (19.0, 0.5)));
        assert_eq!(out.above[1].path_data(), Some(&square(28.0)));
    }
}

#[test]
fn a_clip_limits_the_shadow_over_an_earlier_white_stroke() {
    let under = leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE)]);
    let mut over = leaf(6, 28.0, vec![fill(BLACK)]);
    over.appearance.effects.push(crate::new_effect("stylize.dropShadow", &json!({"x": -10, "y": 0, "blur": 0})).unwrap());
    let out = apart(vec![under, clipped(over, square(28.0), FillRule::NonZero)]);
    assert!(out.below.is_empty());
    assert_eq!(out.art[0].appearance.items, [fill(BLACK)]);
    assert_eq!(out.above[0].path_data(), Some(&square(0.0)));
}

#[test]
fn too_many_overlaps_leave_white_strokes_in_the_art() {
    let under = leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE)]);
    let over = leaf(6, 10.0, vec![fill(BLACK); MOST_CUTS + 1]);
    let nodes = vec![under, over];
    let out = apart(nodes.clone());
    assert!(out.uncut);
    assert_eq!(out.art, nodes);
    assert!(out.below.is_empty() && out.above.is_empty());
}

#[test]
fn an_unclipped_shadow_keeps_the_white_stroke() {
    let mut n = leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE)]);
    n.appearance.effects.push(crate::new_effect("stylize.dropShadow", &json!({})).unwrap());
    let out = without_white_strokes(&Document::new(100.0, 100.0), vec![n.clone()], &Rules { shadows: true, ..RULES });
    assert_eq!(out.art, [n]);
    assert_eq!(out.above.len(), 1);
}

#[test]
fn a_clipped_shadow_beside_later_see_through_art_keeps_the_white_stroke() {
    let mut n = leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE)]);
    n.appearance.effects.push(crate::new_effect("stylize.dropShadow", &json!({"x": 10, "y": 0, "blur": 0})).unwrap());
    let mut later = leaf(6, 25.0, vec![fill(BLACK)]);
    later.opacity = 0.5;

    let alone = apart(vec![n.clone()]);
    assert_eq!(alone.art[0].appearance.items, [fill(BLACK)]);
    assert_eq!(alone.above.len(), 1);

    let together = apart(vec![n.clone(), group(7, vec![later.clone()])]);
    assert_eq!(together.art[0], n);
    assert_eq!(together.above.len(), 1);

    // The same in a symbol: alone, and with the later object.
    for (members, sampled) in [(vec![n.clone()], 0), (vec![n, later], 1)] {
        let mut d = Document::new(100.0, 100.0);
        d.symbols.push(Symbol { name: "Mark".into(), art: Arc::new(group(7, members)), dynamic: false });
        let placed = Node::new(NodeId(8), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
        let out = without_white_strokes(&d, vec![placed], &RULES);
        let mut stroked = 0;
        out.art.iter().for_each(|n| n.walk(&mut |n| stroked += usize::from(n.appearance.stroke().is_some())));
        assert_eq!((stroked, out.above.len()), (sampled, 1));
    }
}

#[test]
fn a_clipped_shadow_over_the_fill_of_a_group_keeps_the_white_stroke() {
    let mut n = leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE)]);
    n.appearance.effects.push(crate::new_effect("stylize.dropShadow", &json!({"x": 10, "y": 0, "blur": 0})).unwrap());
    for (rows, sampled) in [(vec![], false), (vec![fill(BLACK)], true)] {
        let mut g = group(7, vec![n.clone()]);
        g.appearance.items = rows;
        let mut white = false;
        apart(vec![g]).art.iter().for_each(|n| n.walk(&mut |n| white |= n.appearance.stroke().is_some_and(|s| is_white_paint(&s.paint))));
        assert_eq!(white, sampled);
    }
}

#[test]
fn a_clipped_shadow_on_transform_copies_keeps_their_white_strokes() {
    let mut n = leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE)]);
    n.appearance.effects.push(crate::new_effect("stylize.dropShadow", &json!({"x": 10, "y": 0, "blur": 0})).unwrap());
    let sampled = |n: Node| {
        let mut stroked = 0;
        apart(vec![n]).art.iter().for_each(|n| n.walk(&mut |n| stroked += usize::from(n.appearance.stroke().is_some())));
        stroked
    };
    assert_eq!(sampled(n.clone()), 0);
    n.appearance.effects.push(crate::new_effect("distort.transform", &json!({"copies": 1, "moveH": 10, "moveV": 5})).unwrap());
    assert_ne!(sampled(n), 0);
}

#[test]
fn a_clipped_shadow_on_the_objects_of_a_blend_keeps_their_white_strokes() {
    let mut key = leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE)]);
    key.appearance.effects.push(crate::new_effect("stylize.dropShadow", &json!({"x": 10, "y": 0, "blur": 0})).unwrap());
    let mut last = leaf(6, 75.0, key.appearance.items.clone());
    last.appearance.effects = key.appearance.effects.clone();
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(2), ..Default::default() });
    let out = apart(vec![Node::new(NodeId(7), NodeKind::Blend { children: vec![Arc::new(key), Arc::new(last)], spec })]);
    let mut stroked = 0;
    out.art.iter().for_each(|n| n.walk(&mut |n| stroked += usize::from(n.appearance.stroke().is_some())));
    assert_ne!(stroked, 0);
    assert!(!out.above.is_empty());
}

#[test]
fn a_clipped_shadow_keeps_the_white_stroke_under_a_half_opacity_fill() {
    let mut half = FillLayer::new(Paint::solid(BLACK));
    half.opacity = 0.5;
    let n = leaf(5, 0.0, vec![AppearanceItem::Fill(half), stroke(WHITE)]);
    let shadow = crate::new_effect("stylize.dropShadow", &json!({})).unwrap();
    for mut art in [n.clone(), group(6, vec![n])] {
        art.appearance.effects.push(shadow.clone());
        let out = apart(vec![art.clone()]);
        assert_eq!(out.art, [art]);
        assert_eq!(out.above.len(), 1);
    }
}

#[test]
fn a_clipped_shadow_over_earlier_art_is_made_with_the_white_stroke() {
    let mut n = leaf(6, 10.0, vec![fill(BLACK), stroke(WHITE)]);
    n.appearance.effects.push(crate::new_effect("stylize.dropShadow", &json!({"x": -5, "y": 0, "blur": 0})).unwrap());
    let out = apart(vec![leaf(5, 0.0, vec![fill(BLACK)]), n]);
    assert_eq!(out.art[1].appearance.items, [fill(BLACK), stroke(WHITE)]);
    assert_eq!(out.above.len(), 1);
}

#[test]
fn a_clip_group_still_clips_the_stroke_taken_out_of_it() {
    let mut clip = leaf(5, 0.0, vec![]);
    clip.set_clipping_path(true);
    let members = vec![Arc::new(clip), Arc::new(leaf(6, 10.0, vec![fill(BLACK), stroke(WHITE)]))];
    let out = apart(vec![Node::new(NodeId(9), NodeKind::Group { children: members, clip: true })]);
    assert_eq!((out.below.len(), out.above.len()), (0, 1));
    assert!(shows(&out.above[0], (15.0, 0.5)) && !shows(&out.above[0], (25.0, 0.5)));
}

#[test]
fn a_sampled_stroke_part_is_clipped_once() {
    let mut half = FillLayer::new(Paint::solid(BLACK));
    half.opacity = 0.5;
    let under = clipped(leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE)]), square(5.0), FillRule::NonZero);
    let out = apart(vec![under, leaf(6, 10.0, vec![AppearanceItem::Fill(half)])]);
    let sampled = &out.art[0].children().unwrap()[1].children().unwrap()[1];
    assert!(sampled.clips() && sampled.children().unwrap()[1].appearance.stroke().is_some());
    // The part drawn below the dots keeps the clip.
    assert!(out.below[0].children().unwrap()[1].clips());
}

#[test]
fn a_white_stroke_outside_its_clip_is_dropped() {
    let node = clipped(leaf(6, 30.0, vec![stroke(WHITE)]), square(0.0), FillRule::NonZero);
    for rules in [RULES, Rules { below: false, ..RULES }] {
        let out = without_white_strokes(&Document::new(100.0, 100.0), vec![node.clone()], &rules);
        assert!(out.below.is_empty() && out.above.is_empty() && !out.uncut);
        assert_eq!(out.art, std::slice::from_ref(&node));
    }
}

#[test]
fn a_clipping_paths_own_white_stroke_is_kept() {
    let mut clip = leaf(5, 0.0, vec![stroke(WHITE)]);
    clip.set_clipping_path(true);
    let members = vec![Arc::new(clip), Arc::new(leaf(6, 10.0, vec![fill(BLACK)]))];
    let out = apart(vec![Node::new(NodeId(9), NodeKind::Group { children: members, clip: true })]);
    assert_eq!((out.below.len(), out.above.len()), (0, 1));
}

#[test]
fn art_of_white_strokes_alone_leaves_nothing_for_the_dots() {
    let out = apart(vec![group(9, vec![leaf(5, 0.0, vec![stroke(WHITE)]), leaf(6, 30.0, vec![fill(BLACK), stroke(WHITE)])])]);
    assert_eq!(out.art[0].children().unwrap().len(), 1);
    let out = apart(vec![group(9, vec![leaf(5, 0.0, vec![stroke(WHITE)])])]);
    assert!(out.art.is_empty() && out.below.len() == 1);
    // A hidden object next to it is no art either.
    let mut hidden = leaf(6, 30.0, vec![fill(BLACK)]);
    hidden.visible = false;
    assert!(apart(vec![group(9, vec![leaf(5, 0.0, vec![stroke(WHITE)]), hidden])]).art.is_empty());
    // Its shadow is art, drawn from the stroke and below it.
    let mut shadowed = leaf(5, 0.0, vec![stroke(WHITE)]);
    shadowed.appearance.effects.push(crate::new_effect("stylize.dropShadow", &json!({})).unwrap());
    let out = apart(vec![shadowed]);
    assert_eq!((out.art.len(), out.below.len(), out.above.len()), (1, 0, 1));
}

#[test]
fn crop_marks_draw_without_paint_rows() {
    let mut n = leaf(5, 0.0, vec![]);
    n.appearance.effects.push(crate::new_effect(crate::CROP_MARKS, &json!({})).unwrap());
    assert!(draws(&n));
    let mut guide_path = n.clone();
    let NodeKind::Path { guide, .. } = &mut guide_path.kind else { panic!("a path") };
    *guide = true;
    assert!(!draws(&guide_path), "a guide draws no marks");
    n.appearance.effects[0].visible = false;
    assert!(!draws(&n));
}

/// Art of a brush takes the color of the stroke whole only when it, its fill and its stroke blend normally.
#[test]
fn art_with_a_blend_mode_does_not_take_the_strokes_color_whole() {
    use BlendMode::{Multiply, Normal};
    let blends = [(Normal, Normal, Normal), (Multiply, Normal, Normal), (Normal, Multiply, Normal), (Normal, Normal, Multiply)];
    for (node, fill_mode, stroke_mode) in blends {
        let fill = FillLayer { blend: fill_mode, ..FillLayer::new(Paint::solid(BLACK)) };
        let stroke = StrokeLayer { blend: stroke_mode, ..StrokeLayer::new(Paint::solid(BLACK), 1.0) };
        let mut patch = leaf(1, 0.0, vec![AppearanceItem::Fill(fill), AppearanceItem::Stroke(stroke)]);
        patch.blend = node;
        assert_eq!(tints_art(&patch), (node, fill_mode, stroke_mode) == (Normal, Normal, Normal), "{node:?}, {fill_mode:?}, {stroke_mode:?}");
    }
}

#[test]
fn art_at_zero_opacity_leaves_nothing_for_the_dots() {
    let mut clear = FillLayer::new(Paint::solid(BLACK));
    clear.opacity = 0.0;
    let mut hidden = leaf(6, 30.0, vec![fill(BLACK)]);
    hidden.opacity = 0.0;
    let out = apart(vec![leaf(5, 0.0, vec![AppearanceItem::Fill(clear), stroke(WHITE)]), hidden]);
    assert!(out.art.is_empty());
    assert_eq!((out.below.len(), out.above.len()), (1, 0));
}

#[test]
fn strokes_in_type_and_symbols_are_kept() {
    let style = CharStyle { stroke: Paint::solid(WHITE), stroke_width: 1.0, ..Default::default() };
    let text = Node::new(NodeId(5), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 40.0), "H", style))));
    assert_eq!(kept(vec![text]), (0, 1));

    let mut d = Document::new(100.0, 100.0);
    d.symbols.push(Symbol { name: "Mark".into(), art: Arc::new(leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE)])), dynamic: false });
    let placed = Node::new(NodeId(8), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::translate((30.0, 0.0)) });
    let out = without_white_strokes(&d, vec![placed.clone()], &RULES);
    assert_eq!((out.below.len(), out.above.len()), (0, 1));
    let bounds = out.above[0].geometric_bounds().unwrap();
    assert!(bounds.x0 > 20.0 && bounds.x1 < 60.0, "{bounds:?}");
    // Over a stroke, an instance hides it only where its art is.
    let out = without_white_strokes(&d, vec![leaf(6, 20.0, vec![fill(BLACK), stroke(WHITE)]), placed], &RULES);
    assert!(shows(&out.above[0], (25.0, 0.5)) && !shows(&out.above[0], (35.0, 0.5)));
}

/// A Pathfinder effect on a symbol instance does nothing: the white strokes of its art are kept,
/// and its opaque art still hides the strokes under it.
#[test]
fn a_pathfinder_effect_on_an_instance_changes_no_white_stroke() {
    let mut d = Document::new(100.0, 100.0);
    d.symbols.push(Symbol { name: "Mark".into(), art: Arc::new(leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE)])), dynamic: false });
    d.symbols.push(Symbol { name: "Solid".into(), art: Arc::new(leaf(6, 0.0, vec![fill(BLACK)])), dynamic: false });
    let placed = |symbol: &str| {
        let mut n = Node::new(NodeId(8), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::translate((30.0, 0.0)) });
        n.appearance.effects.push(crate::new_effect("pathfinder.add", &json!({})).unwrap());
        n
    };
    let out = without_white_strokes(&d, vec![placed("Mark")], &RULES);
    assert_eq!((out.below.len(), out.above.len()), (0, 1), "the stroke of the instance's art");
    let out = without_white_strokes(&d, vec![leaf(7, 20.0, vec![fill(BLACK), stroke(WHITE)]), placed("Solid")], &RULES);
    assert_eq!((out.below.len(), out.above.len()), (0, 1), "no part of the stroke shows through the instance");
    assert!(shows(&out.above[0], (25.0, 0.5)) && !shows(&out.above[0], (35.0, 0.5)));
}

#[test]
fn branching_symbols_share_the_evaluation_budget() {
    let mut doc = Document::new(300.0, 100.0);
    let instance =
        |id, level: u32, x| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: format!("Mark {level}"), xf: Affine::translate((x, 0.0)) });
    let mut art = leaf(1, 0.0, vec![fill(BLACK), stroke(WHITE)]);
    for level in 0..3 {
        doc.symbols.push(Symbol { name: format!("Mark {level}"), art: Arc::new(art), dynamic: false });
        art = group(2, vec![instance(3, level, 0.0), instance(4, level, 30.0 * f64::from(1_u32 << level))]);
    }
    let nodes = vec![art];
    let out = without_white_strokes_bounded(&doc, nodes.clone(), &RULES, 16);
    assert!(out.uncut);
    assert_eq!(out.art, nodes);
    assert!(out.below.is_empty() && out.above.is_empty());
    let full = without_white_strokes(&doc, nodes, &RULES);
    assert!(!full.uncut && full.above.len() > 1);
}

#[test]
fn a_white_stroke_nested_too_deep_is_reported() {
    let mut doc = Document::new(100.0, 100.0);
    let instance = |level: usize| Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: format!("Mark {level}"), xf: Affine::IDENTITY });
    for level in 0..=DEEPEST {
        let art = if level == 0 { leaf(1, 0.0, vec![fill(BLACK), stroke(WHITE)]) } else { instance(level - 1) };
        doc.symbols.push(Symbol { name: format!("Mark {level}"), art: Arc::new(art), dynamic: false });
    }
    let deep = vec![instance(DEEPEST)];
    let out = without_white_strokes(&doc, deep.clone(), &RULES);
    assert!(out.uncut);
    assert_eq!(out.art, deep);
    // A stroke beside it is still separated.
    let out = without_white_strokes(&doc, vec![instance(DEEPEST), leaf(5, 40.0, vec![fill(BLACK), stroke(WHITE)])], &RULES);
    assert!(out.uncut && out.above.len() == 1);
    let out = without_white_strokes(&doc, vec![instance(2)], &RULES);
    assert!(!out.uncut && out.above.len() == 1);
}

#[test]
fn strokes_in_blend_steps_from_hidden_keys_are_kept() {
    let children = [(5, 0.0), (6, 75.0)]
        .into_iter()
        .map(|(id, x)| {
            let mut key = leaf(id, x, vec![fill(BLACK), stroke(WHITE)]);
            key.visible = false;
            Arc::new(key)
        })
        .collect();
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(2), ..Default::default() });
    let mut blend = Node::new(NodeId(7), NodeKind::Blend { children, spec });
    assert_eq!(kept(vec![blend.clone()]), (0, 2));
    // Steps past the budget leave the blend as it is.
    let out = without_white_strokes_bounded(&Document::new(100.0, 100.0), vec![blend.clone()], &RULES, 1);
    assert!(out.uncut);
    assert_eq!(out.art, std::slice::from_ref(&blend));
    blend.visible = false;
    assert_eq!(kept(vec![blend]), (0, 0));
}

/// Copies that the search for white strokes has no room for do not count as an effect that could not
/// be applied. Separation returns the original object with its effect.
#[test]
fn copies_past_the_search_budget_are_no_incomplete_effect() {
    let mut n = leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE)]);
    n.appearance.effects.push(crate::new_effect("distort.transform", &json!({"copies": 3, "moveH": 30})).unwrap());
    let doc = Document::new(200.0, 100.0);
    let out = crate::try_whole_effects(|| without_white_strokes_bounded(&doc, vec![n.clone()], &RULES, 1)).unwrap();
    assert!(out.uncut);
    assert_eq!(out.art, std::slice::from_ref(&n));
}

#[test]
fn a_geometry_effect_moves_the_kept_stroke() {
    let mut n = leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE)]);
    n.appearance.effects.push(crate::new_effect("path.offsetPath", &json!({"offset": 5.0})).unwrap());
    let out = apart(vec![n]);
    let b = out.above[0].geometric_bounds().unwrap();
    assert!((b.x0 + 5.0).abs() < 0.1 && (b.x1 - 25.0).abs() < 0.1, "{b:?}");
}

#[test]
fn a_brushed_stroke_can_cover_a_white_stroke_past_its_nominal_line() {
    let mut brush = StrokeLayer::new(Paint::solid(BLACK), 2.0);
    brush.brush = Some("Wide".into());
    let under = leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE)]);
    let over = leaf(6, 29.0, vec![AppearanceItem::Stroke(brush)]);
    // The live effects in the art and the rest of it both count from the path, so the farther one is the reach.
    for (plain, live) in [(12.0, 0.0), (4.0, 12.0), (12.0, 12.0)] {
        let rules = Rules { brush_reach: &|_, _| plain, live_brush_reach: &|_, _| live, ..RULES };
        let out = without_white_strokes(&Document::new(100.0, 100.0), vec![under.clone(), over.clone()], &rules);
        assert_eq!((out.below.len(), out.above.len()), (1, 1), "{plain}, {live}");
        assert_samples_through(&out);
        assert!(shows(&out.below[0], (19.5, 10.0)) && !shows(&out.above[0], (19.5, 10.0)), "{plain}, {live}");
        for kept in [(0.5, 10.0), (10.0, 0.5)] {
            assert!(shows(&out.above[0], kept) && !shows(&out.below[0], kept), "{plain}, {live}: {kept:?}");
        }
    }
}

#[test]
fn a_kept_brushed_stroke_is_cut_past_its_nominal_line() {
    let mut brush = StrokeLayer::new(Paint::solid(WHITE), 2.0);
    brush.brush = Some("Wide".into());
    let under = leaf(5, 0.0, vec![fill(BLACK), AppearanceItem::Stroke(brush)]);
    let over = leaf(6, 50.0, vec![fill(BLACK)]);
    let rules = Rules { brush_reach: &|_, _| 40.0, ..RULES };
    let out = without_white_strokes(&Document::new(100.0, 100.0), vec![under, over], &rules);
    assert_eq!((out.below.len(), out.above.len()), (0, 1));
    assert!(shows(&out.above[0], (48.0, 10.0)) && !shows(&out.above[0], (51.0, 10.0)));
}

#[test]
fn a_brush_with_colors_of_its_own_is_halftoned() {
    let nodes = || vec![leaf(5, 0.0, vec![fill(BLACK), stroke(WHITE)])];
    let out = without_white_strokes(&Document::new(100.0, 100.0), nodes(), &Rules { whole: &|_| false, ..RULES });
    assert!(out.above.is_empty() && out.art == nodes());
}
