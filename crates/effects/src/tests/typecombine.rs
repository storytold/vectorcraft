//! Pathfinder effects on type, which combine its letters.

use std::cell::Cell;
use std::sync::Arc;

use craft_geom::{Affine, FillRule, PathData, Point, Rect, Shape, shapes as geom};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, CharStyle, Document, Effect, FillLayer, Node, NodeId, NodeKind, TextRun};
use vectorcraft_text::test_fonts::wedge_type;

use crate::{
    InstanceRowEffects, bake_document, combined_type_outline, combined_type_pieces, expand_outlined, member_shapes, outline_text,
    outline_text_with_inlines, reshape,
};

/// The area of one wedge, 70 pt long and 20 pt high.
const WEDGE: f64 = 700.0;
/// The area that two wedges 20 pt apart both cover: the 50 pt long tip of the left one, which is
/// 100 / 7 pt high where the right one starts.
const SHARED: f64 = 2500.0 / 7.0;

fn fx(id: &str, params: Value) -> Effect {
    Effect { id: id.into(), params, visible: true }
}

fn blue() -> Color {
    Color::rgb(0.0, 0.0, 1.0)
}

fn red() -> Color {
    Color::rgb(1.0, 0.0, 0.0)
}

/// A blue wedge at (10, 100) and a red one over it, 20 pt to the right, as two runs of one type object
/// placed by `xf`. With `stroke`, each has a black stroke of that weight.
fn wedges(xf: Affine, stroke: f64) -> Node {
    let style = |color: Color| {
        let ink = if stroke > 0.0 { Paint::solid(Color::BLACK) } else { Paint::None };
        CharStyle { fill: Paint::solid(color), stroke: ink, stroke_width: stroke, tracking: -500.0, ..CharStyle::default() }
    };
    let mut t = wedge_type(Point::new(10.0, 100.0), style(blue())).expect("the test font builds");
    let front = CharStyle { fill: Paint::solid(red()), ..t.runs[0].style.clone() };
    t.runs.push(TextRun::new("V", front));
    t.xf = xf * t.xf;
    t.cached_bounds = None;
    Node::new(NodeId(20), NodeKind::Text(Box::new(t)))
}

fn with_effects(mut n: Node, effects: &[Effect]) -> Node {
    n.appearance.effects = effects.to_vec();
    n
}

/// A group that holds only `n`.
fn around(n: &Node) -> Node {
    Node::group(NodeId(30), vec![Arc::new(n.clone())])
}

/// The painted paths in `art`: the area, the bounds and the fill of each.
fn shapes(art: &Node) -> Vec<(f64, Rect, Option<Color>)> {
    let mut out = vec![];
    art.walk(&mut |n| {
        if let Some((path, rule)) = crate::reshape::leaf_geometry(n).filter(|_| n.appearance.items.iter().any(crate::paints)) {
            let bounds = n.geometric_bounds().expect("a shape");
            out.push((craft_pathops::area(&path, rule).abs(), bounds, n.appearance.fill_paint().color()));
        }
    });
    out
}

fn total(shapes: &[(f64, Rect, Option<Color>)]) -> f64 {
    shapes.iter().map(|(area, ..)| area).sum()
}

/// `n` as an export writes it.
fn baked(n: &Node) -> Node {
    let mut doc = Document::new(400.0, 400.0);
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, n.clone()).unwrap();
    Node::clone(&bake_document(&doc).expect("the type is written as outlines").layers[0])
}

/// The canvas, an export and Expand Appearance have the shapes that each operation leaves of the two
/// letters, in the paint that a group of them would give, and no group in that art combines them again.
#[test]
fn a_pathfinder_effect_combines_the_letters_of_type() {
    let cases = [
        ("pathfinder.add", 2.0 * WEDGE - SHARED, red()),
        ("pathfinder.intersect", SHARED, red()),
        ("pathfinder.exclude", 2.0 * (WEDGE - SHARED), red()),
        ("pathfinder.subtract", WEDGE - SHARED, blue()),
        ("pathfinder.minusBack", WEDGE - SHARED, red()),
    ];
    for (op, area, color) in cases {
        let n = with_effects(wedges(Affine::IDENTITY, 0.0), &[fx(op, json!({}))]);
        let drawn = reshape(None, &n, None).expect("drawn as its outlines");
        let expanded = expand_outlined(None, &n, None).expect("expanded");
        for (what, art) in [("drawn", drawn), ("exported", baked(&n)), ("expanded", expanded)] {
            let got = shapes(&art);
            assert!((total(&got) - area).abs() < 1.0, "{op}, {what}: {got:?}, not {area}");
            let fills: Vec<Option<Color>> = got.iter().map(|(.., fill)| *fill).collect();
            assert_eq!(fills, vec![Some(color); got.len()], "{op}, {what}");
            art.walk(&mut |m| assert!(!crate::has_pathfinder(m), "{op}, {what}: {:?}", m.appearance.effects));
        }
    }
}

/// Add leaves one path of the two letters, which a Pathfinder effect on a group around the type and
/// Create Outlines take too. A hidden effect combines nothing.
#[test]
fn the_letters_that_add_unites_are_one_path() {
    let add = fx("pathfinder.add", json!({}));
    let n = with_effects(wedges(Affine::IDENTITY, 0.0), std::slice::from_ref(&add));
    let united = shapes(&outline_text(&n).unwrap());
    assert_eq!(united.len(), 1, "{united:?}");
    let b = united[0].1;
    let edges = [b.x0 - 10.0, b.y0 - 80.0, b.x1 - 100.0, b.y1 - 100.0];
    assert!(edges.iter().all(|e| e.abs() < 0.05), "{b:?}");
    let members = member_shapes(None, &around(&n));
    assert_eq!(members.len(), 1);
    assert!((craft_pathops::area(&members[0].0, members[0].1).abs() - united[0].0).abs() < 1.0);

    let hidden = with_effects(n, &[Effect { visible: false, ..add }]);
    assert_eq!(shapes(&outline_text(&hidden).unwrap()).len(), 2, "a path for each run");
    assert!(reshape(None, &hidden, None).is_none(), "drawn as type");
}

/// Outlining two overlapping letters with Add reserves one path for their union, plus its enclosing group.
#[test]
fn outlining_combined_letters_reserves_one_path() {
    let n = with_effects(wedges(Affine::IDENTITY, 0.0), &[fx("pathfinder.add", json!({}))]);
    let doc = Document::new(400.0, 400.0);
    let reserved = Cell::new(0);
    let art = outline_text_with_inlines(
        &doc.symbol_boxes().quick(),
        &doc.inline_bounds(),
        &n,
        &InstanceRowEffects::default(),
        |count| -> Result<(), ()> {
            reserved.set(reserved.get() + count);
            Ok(())
        },
        |_, _| Ok(None),
    )
    .unwrap()
    .unwrap();
    assert_eq!(shapes(&art).len(), 1);
    assert_eq!(reserved.get(), 2, "one group and one path");
}

/// A fill of the type's own paints the shape that its letters leave.
#[test]
fn an_own_fill_of_type_paints_the_combined_letters() {
    let yellow = Color::rgb(1.0, 1.0, 0.0);
    let mut n = with_effects(wedges(Affine::IDENTITY, 0.0), &[fx("pathfinder.intersect", json!({}))]);
    n.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(yellow)))];
    let art = reshape(None, &n, None).unwrap();
    let own: Vec<_> = shapes(&art).into_iter().filter(|(.., fill)| *fill == Some(yellow)).collect();
    assert_eq!(own.len(), 1, "{own:?}");
    assert!((own[0].0 - SHARED).abs() < 1.0, "{own:?}");
}

/// The character stroke of type that is stretched stays the width it has in the type: the outline of
/// the united letters is as wide across as that of the letters apart, and it is one shape, not two.
#[test]
fn the_stroke_of_stretched_type_surrounds_the_united_letters() {
    let stretched = Affine::scale_non_uniform(2.0, 1.0);
    let plain = wedges(stretched, 2.0);
    let n = with_effects(plain.clone(), &[fx("pathfinder.add", json!({}))]);
    let strokes = |n: &Node| -> Vec<Rect> {
        let art = outline_text(n).unwrap();
        shapes(&art).into_iter().filter(|(.., fill)| *fill == Some(Color::BLACK)).map(|(_, bounds, _)| bounds).collect()
    };
    let (united, apart) = (strokes(&n), strokes(&plain));
    assert_eq!((united.len(), apart.len()), (1, 2), "{united:?} and {apart:?}");
    let around = apart[0].union(apart[1]);
    let edges = [united[0].x0 - around.x0, united[0].y0 - around.y0, united[0].x1 - around.x1, united[0].y1 - around.y1];
    assert!(edges.iter().all(|e| e.abs() < 0.1), "{united:?} and {around:?}");
}

/// The Pathfinder panel gets one piece from Add on stretched type, with the character stroke at its run weight.
#[test]
fn the_combined_piece_of_stretched_type_keeps_its_stroke_row() {
    let weight = 2.0;
    let n = with_effects(wedges(Affine::scale_non_uniform(2.0, 1.0), weight), &[fx("pathfinder.add", json!({}))]);
    let pieces = combined_type_pieces(None, &n).unwrap();
    let [piece] = pieces.as_slice() else { panic!("expected one combined piece") };
    assert!(piece.appearance.items.iter().any(|item| {
        matches!(item, AppearanceItem::Stroke(stroke) if stroke.paint.color() == Some(Color::BLACK) && (stroke.width - weight).abs() < 1e-9)
    }));
}

/// Each copy of a Transform effect is the combined shape, with the Pathfinder effect listed before or
/// after it, and beside a shadow that the copies carry.
#[test]
fn each_copy_of_type_is_the_combined_letters() {
    let (add, copy) = (fx("pathfinder.add", json!({})), fx("distort.transform", json!({"moveH": 200, "copies": 1})));
    let shadow = fx("stylize.dropShadow", json!({"x": 5, "y": 5, "blur": 0}));
    for effects in [vec![add.clone(), copy.clone()], vec![copy.clone(), add.clone()], vec![shadow, copy, add]] {
        let ids: Vec<&str> = effects.iter().map(|e| e.id.as_str()).collect();
        let n = with_effects(wedges(Affine::IDENTITY, 0.0), &effects);
        for (what, art) in [("drawn", reshape(None, &n, None).unwrap()), ("exported", baked(&n))] {
            let got = shapes(&art);
            assert!((total(&got) - 2.0 * (2.0 * WEDGE - SHARED)).abs() < 1.0, "{ids:?}, {what}: {got:?}");
            let around = got.iter().map(|(_, bounds, _)| *bounds).reduce(|a, b| a.union(b)).unwrap();
            assert!((around.x0 - 10.0).abs() < 0.05 && (around.x1 - 300.0).abs() < 0.05, "{ids:?}, {what}: {around:?}");
        }
    }
}

/// Each copy carries its own Drop Shadow, with its offset turned along with the copy.
/// Add combines the letters before copying whether listed first or last.
#[test]
fn each_copy_of_combined_type_carries_its_own_shadow() {
    let add = fx("pathfinder.add", json!({}));
    let shadow = fx("stylize.dropShadow", json!({"x": 10, "y": 0, "blur": 0}));
    let turn = fx("distort.transform", json!({"rotate": 90, "copies": 1}));
    for effects in [[add.clone(), shadow.clone(), turn.clone()], [shadow, turn, add]] {
        let n = with_effects(wedges(Affine::IDENTITY, 0.0), &effects);
        let art = reshape(None, &n, None).unwrap();
        assert!(crate::raster_effects_of(&crate::drawn_outer_effects(&n, &art), n.id.0).is_empty());
        assert!(crate::raster_effects_of(&art.appearance.effects, art.id.0).is_empty());
        let [copy, original] = art.children().unwrap().as_slice() else { panic!("expected two copies") };
        for (piece, (x, y)) in [(copy, (0.0, -10.0)), (original, (10.0, 0.0))] {
            assert_eq!(shapes(piece).len(), 1);
            let mut offsets = vec![];
            piece.walk(&mut |m| {
                for effect in crate::raster_effects_of(&m.appearance.effects, m.id.0) {
                    if let crate::RasterFx::DropShadow { dx, dy, .. } = effect {
                        offsets.push((dx, dy));
                    }
                }
            });
            let [(dx, dy)] = offsets.as_slice() else { panic!("expected one shadow per copy: {offsets:?}") };
            assert!((*dx - x).abs() < 1e-9 && (*dy - y).abs() < 1e-9, "{offsets:?}");
        }
    }
}

/// Vector Bevel shades the combined letters, with the Pathfinder effect listed before or after it: the
/// canvas and an export have the facets that the bevel gives the outlines of the type, none of them of
/// the blue letter, and the group of the facets does not combine them.
#[test]
fn a_vector_bevel_shades_the_combined_letters() {
    let doc = Document::new(400.0, 400.0);
    let add = fx("pathfinder.add", json!({}));
    let bevel = fx("stylize.vectorBevel", json!({"size": 2.0}));
    let bevel_shapes = |n: &Node| shapes(&crate::vector_bevel_art(&doc, n).expect("a bevel"));
    let blue_flats = |shapes: &[(f64, Rect, Option<Color>)]| shapes.iter().filter(|(.., fill)| *fill == Some(blue())).count();

    let hidden = Effect { visible: false, ..add.clone() };
    let apart = bevel_shapes(&with_effects(wedges(Affine::IDENTITY, 0.0), &[hidden, bevel.clone()]));
    assert!(blue_flats(&apart) > 0, "the blue letter has a bevel of its own: {apart:?}");

    for effects in [[add.clone(), bevel.clone()], [bevel.clone(), add]] {
        let first = effects[0].id.clone();
        let n = with_effects(wedges(Affine::IDENTITY, 0.0), &effects);
        let outlined = bevel_shapes(&with_effects(outline_text(&n).unwrap(), std::slice::from_ref(&bevel)));
        assert!(outlined.len() > 2, "{first} first: {outlined:?}");
        assert_eq!(blue_flats(&outlined), 0, "{first} first: {outlined:?}");

        let art = crate::vector_bevel_art(&doc, &n).expect("a bevel");
        assert!(art.appearance.effects.is_empty(), "{first} first: {:?}", art.appearance.effects);
        assert_eq!(shapes(&art), outlined, "{first} first, drawn");
        let exported = shapes(&baked(&n));
        assert_eq!((exported.len(), blue_flats(&exported)), (outlined.len(), 0), "{first} first, exported");
        assert!((total(&exported) - total(&outlined)).abs() < 1.0, "{first} first, exported: {exported:?}");
    }
}

/// A Warp with `strokeBounds` before a Vector Bevel measures type with the strokes of its letters, also
/// when the type has the id 0, as in a step of a blend.
#[test]
fn a_warp_before_a_vector_bevel_measures_the_strokes_of_the_letters() {
    let doc = Document::new(400.0, 400.0);
    let bent = |id: u64, measured: bool| {
        let warp = fx("warp.arc", json!({"bend": 50, "version": 1, "strokeBounds": measured}));
        let mut n = with_effects(wedges(Affine::IDENTITY, 6.0), &[warp, fx("stylize.vectorBevel", json!({"size": 2.0}))]);
        n.id = NodeId(id);
        crate::vector_bevel_art(&doc, &n).expect("a bevel").geometric_bounds().expect("bounds")
    };
    let with_strokes = bent(20, true);
    assert_eq!(bent(0, true), with_strokes);
    assert_ne!(bent(20, false), with_strokes);
}

/// Past the limit on overlapping shapes the letters stay as they are. Ten letters on one another are
/// combined, and 200, which overlap in 19,900 pairs, are not.
#[test]
fn letters_past_the_limits_of_an_operation_stay_apart() {
    let stacked = |count: usize| {
        let mut n = wedges(Affine::IDENTITY, 0.0);
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        t.runs.truncate(1);
        t.runs[0].text = "V".repeat(count);
        t.runs[0].style.tracking = -700.0;
        n
    };
    let add = [fx("pathfinder.add", json!({}))];
    let united = combined_type_outline(None, &with_effects(stacked(10), &add)).expect("within the limits");
    assert!((craft_pathops::area(&united, FillRule::NonZero).abs() - WEDGE).abs() < 1.0);

    let plain = stacked(200);
    let many = with_effects(plain.clone(), &add);
    assert!(combined_type_outline(None, &many).is_none());
    let paths = |n: &Node| {
        let mut out: Vec<PathData> = vec![];
        n.walk(&mut |m| out.extend(m.path_data().cloned()));
        out
    };
    let (kept, letters) = (paths(&reshape(None, &many, None).unwrap()), paths(&outline_text(&plain).unwrap()));
    assert_eq!(letters.len(), 1);
    assert_eq!(kept, letters);
    // An export asks which type draws its letters apart.
    let apart = [many, plain, with_effects(stacked(10), &add)].map(|n| crate::leaves_members_apart(None, &n, None));
    assert_eq!(apart, [true, false, false]);
}

/// Type whose letters the effect leaves nothing of draws nothing, and takes part in the effect of the
/// group around it as a shape without area: Subtract takes the squares in front from it, not one square
/// from the other.
#[test]
fn letters_that_the_effect_removes_take_part_as_an_empty_shape() {
    let mut apart = with_effects(wedges(Affine::IDENTITY, 0.0), &[fx("pathfinder.intersect", json!({}))]);
    let NodeKind::Text(t) = &mut apart.kind else { panic!("type") };
    t.runs[0].style.tracking = 500.0;
    assert_eq!(shapes(&reshape(None, &apart, None).expect("drawn as what is left")).len(), 0);
    assert_eq!(member_shapes(None, &around(&apart)).len(), 0);
    let plain = with_effects(apart.clone(), &[]);
    assert_eq!(member_shapes(None, &around(&plain)).len(), 1, "the letters without the effect");

    let square = |id: u64, x: f64| {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        Arc::new(Node::path(NodeId(id), geom::rectangle(Rect::new(x, 0.0, x + 50.0, 50.0)), look))
    };
    let mut group = Node::group(NodeId(30), vec![Arc::new(apart), square(31, 0.0), square(32, 25.0)]);
    group.appearance.effects.push(fx("pathfinder.subtract", json!({})));
    let art = crate::evaluate_container(None, &group).expect("combined");
    assert_eq!(total(&shapes(&art)), 0.0, "{:?}", shapes(&art));
}

/// Trap draws its strips over the letters of type, but they are no part of the shapes that an operation
/// around the type takes.
#[test]
fn the_traps_of_type_are_not_among_its_letters() {
    let mut plain = wedges(Affine::IDENTITY, 0.0);
    let NodeKind::Text(t) = &mut plain.kind else { panic!("type") };
    t.runs[0].style.fill = Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0));
    t.runs[1].style.fill = Paint::solid(Color::cmyk(1.0, 0.6, 0.0, 0.0));
    let trapped = with_effects(
        plain.clone(),
        &[fx("pathfinder.trap", json!({"thickness": 1.0, "tintReduction": 100})), Effect { visible: false, ..fx("pathfinder.add", json!({})) }],
    );
    let drawn = shapes(&reshape(None, &trapped, None).unwrap());
    assert!(drawn.len() > 2, "the letters and a trap: {drawn:?}");
    assert_eq!(combined_type_outline(None, &trapped).unwrap().subpaths.len(), 2);

    let group = Node::group(NodeId(40), vec![Arc::new(trapped)]);
    let leaves = crate::member_leaves(None, &group, Some(&outline_text));
    assert_eq!(leaves.len(), 2, "{leaves:?}");
}

/// Overlapping letters in one run with the same fill produce no trap and keep their shared run path.
#[test]
fn trap_without_overlays_keeps_one_path_for_the_run() {
    let mut plain = wedges(Affine::IDENTITY, 0.0);
    let NodeKind::Text(t) = &mut plain.kind else { panic!("type") };
    t.runs.truncate(1);
    t.runs[0].text = "VV".into();
    let trapped = with_effects(plain.clone(), &[fx("pathfinder.trap", json!({"thickness": 1.0, "tintReduction": 100}))]);
    let normal = outline_text(&plain).unwrap();
    let art = outline_text(&trapped).unwrap();
    let [path] = art.children().unwrap().as_slice() else { panic!("expected one run path") };
    assert_eq!(path.path_data().unwrap(), normal.children().unwrap()[0].path_data().unwrap());
}

/// A Subtract that applies after the paint leaves the letters, so Trap beside it draws as Trap alone does.
#[test]
fn trap_beside_a_subtract_after_the_paint_keeps_the_run_paths() {
    let mut plain = wedges(Affine::IDENTITY, 0.0);
    let NodeKind::Text(t) = &mut plain.kind else { panic!("type") };
    t.runs.truncate(1);
    t.runs[0].text = "VV".into();
    let trap = fx("pathfinder.trap", json!({"thickness": 1.0, "tintReduction": 100}));
    let paths = |effects: &[Effect]| {
        let art = outline_text(&with_effects(plain.clone(), effects)).unwrap();
        art.children().unwrap().iter().map(|c| c.path_data().unwrap().clone()).collect::<Vec<_>>()
    };
    let alone = paths(std::slice::from_ref(&trap));
    assert_eq!(alone.len(), 1);
    assert_eq!(paths(&[trap, fx("pathfinder.subtract", json!({"afterPaint": true}))]), alone);
}

/// Subtract cuts away a preceding Trap strip along with the front letter. The operand and outline areas match the drawn result.
#[test]
fn subtract_takes_the_preceding_traps_as_operands() {
    let mut n = with_effects(
        wedges(Affine::IDENTITY, 0.0),
        &[fx("pathfinder.trap", json!({"thickness": 1.0, "tintReduction": 100})), fx("pathfinder.subtract", json!({}))],
    );
    let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
    t.runs[0].style.fill = Paint::solid(Color::cmyk(1.0, 0.6, 0.0, 0.0));
    t.runs[1].style.fill = Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0));
    let drawn = total(&shapes(&reshape(None, &n, None).unwrap()));
    assert!(drawn > 0.0 && drawn < WEDGE - SHARED - 1.0, "Subtract cuts away the strip too: {drawn}");

    let outline = combined_type_outline(None, &n).unwrap();
    let area = craft_pathops::area(&outline, FillRule::NonZero).abs();
    assert!((area - drawn).abs() < 0.05, "{area} and {drawn}");

    let leaves = crate::member_leaves(None, &n, Some(&outline_text));
    let operand_area: f64 = leaves.iter().map(|leaf| total(&shapes(leaf))).sum();
    assert!((operand_area - drawn).abs() < 0.05, "{operand_area} and {drawn}");
}

/// Moving gradient-filled type moves its Trap strips with it and preserves their bounds and area relative to the letters.
#[test]
fn moving_gradient_filled_type_keeps_its_trap_strips() {
    use crate::trap::{TrapOptions, TrapSource, traps};

    let mut plain = wedges(Affine::IDENTITY, 0.0);
    let NodeKind::Text(t) = &mut plain.kind else { panic!("type") };
    let stops = vec![GradientStop::new(0.0, Color::cmyk(0.0, 0.0, 1.0, 0.0)), GradientStop::new(1.0, Color::BLACK)];
    t.runs[0].style.fill = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    t.runs[1].style.fill = Paint::solid(Color::cmyk(1.0, 0.6, 0.0, 0.0));
    let params = json!({"thickness": 1.0, "tintReduction": 100});
    let mut sources = vec![];
    outline_text(&plain).unwrap().walk(&mut |leaf| {
        if let Some((path, rule)) = crate::reshape::leaf_geometry(leaf) {
            sources.push(TrapSource::of(path, rule, leaf, &leaf.appearance, None));
        }
    });
    let expected = traps(&sources, &TrapOptions::from_params(&params));
    assert!(!expected.is_empty(), "the original letters share a trap");

    let NodeKind::Text(t) = &mut plain.kind else { panic!("type") };
    t.xf = Affine::translate((300.0, 0.0)) * t.xf;
    t.cached_bounds = None;
    let moved = with_effects(plain, &[fx("pathfinder.trap", params)]);
    let mut strips = vec![];
    reshape(None, &moved, None).unwrap().walk(&mut |leaf| {
        if let Some(path) = leaf.path_data()
            && leaf.appearance.items.iter().any(|item| matches!(item, AppearanceItem::Fill(fill) if fill.overprint))
        {
            strips.push(path.transformed(Affine::translate((-300.0, 0.0))));
        }
    });
    assert_eq!(strips.len(), expected.len());
    for (strip, expected) in strips.iter().zip(expected) {
        let (got, want) = (strip.bounds().unwrap(), expected.path.bounds().unwrap());
        let edges = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1];
        assert!(edges.iter().all(|e| e.abs() < 0.05), "{got:?} and {want:?}");
        let area = |path| craft_pathops::area(path, FillRule::NonZero).abs();
        assert!((area(strip) - area(&expected.path)).abs() < 0.05);
    }
}

/// The inline graphics of type whose letters pass the limits of its Pathfinder effect are as complete as those of
/// the type without the effect, with and without another effect of the type.
#[test]
fn letters_past_the_limits_of_an_operation_keep_the_inline_graphics_of_their_type() {
    use vectorcraft_doc::{InlineArt, Symbol};

    let mut doc = Document::new(400.0, 400.0);
    let dot = Node::path(doc.alloc_id(), geom::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    doc.symbols.push(Symbol { name: "Dot".into(), art: Arc::new(dot), dynamic: false });
    let mut n = wedges(Affine::IDENTITY, 0.0);
    let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
    t.runs.truncate(1);
    t.runs[0].text = "V".repeat(200);
    t.runs[0].style.tracking = -700.0;
    t.runs.push(TextRun::inline(InlineArt::new("Dot"), CharStyle::default()));
    let bounds = |effects: &[Effect]| {
        let graphics = crate::drawn_inline_graphics_art(&doc, &with_effects(n.clone(), effects)).expect("complete graphics");
        graphics.iter().map(|g| g.geometric_bounds().expect("art")).collect::<Vec<_>>()
    };
    let (add, moved) = (fx("pathfinder.add", json!({})), fx("distort.transform", json!({"moveH": 25})));
    assert!(combined_type_outline(Some(&doc), &with_effects(n.clone(), std::slice::from_ref(&add))).is_none());
    assert_eq!(bounds(&[]).len(), 1);
    assert_eq!(bounds(std::slice::from_ref(&add)), bounds(&[]));
    assert_eq!(bounds(&[add, moved.clone()]), bounds(&[moved]));
}

/// Type that is a clipping path clips by all its letters.
#[test]
fn a_clipping_path_of_type_keeps_all_its_letters() {
    let mut n = with_effects(wedges(Affine::IDENTITY, 0.0), &[fx("pathfinder.intersect", json!({}))]);
    assert!(combined_type_outline(None, &n).is_some());
    n.set_clipping_path(true);
    assert!(combined_type_outline(None, &n).is_none());
    let square = Node::path(NodeId(21), geom::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), Appearance::default_art());
    let clip = Node::new(NodeId(22), NodeKind::Group { children: vec![Arc::new(n), Arc::new(square)], clip: true });
    let clipping = crate::clip_outline(&clip.children().unwrap()[0]).expect("a region").0;
    let b = clipping.bounding_box();
    assert!((b.x0 - 10.0).abs() < 0.05 && (b.x1 - 100.0).abs() < 0.05, "{b:?}");
}
