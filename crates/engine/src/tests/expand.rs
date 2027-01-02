//! Object → Expand Appearance: fills and strokes as objects, baked geometry effects, raster
//! effects as images, brushes as art, and the enable rule.

use serde_json::{Value, json};
use vectorcraft_doc::Node;

use crate::*;

include!("support/expand.rs");

/// Object Expand reaches the fill and stroke made from a directly selected clipping path.
#[test]
fn object_expand_direct_clipping_path_paint() {
    use vectorcraft_color::{Gradient, GradientPaint, Paint};

    for fill_effect in [true, false] {
        let mut s = session();
        let (art, a, b) = (square(&mut s), square(&mut s), small_square(&mut s, 70.0));
        let appearance = node(&s, a).appearance;
        run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
        let mask = NodeId(run(&mut s, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap());
        let g = clip(&mut s, mask, art);
        s.edit("Add clipping paint effect", |d, _| {
            let n = d.node_mut(mask).unwrap();
            n.appearance = appearance;
            n.appearance.fill_mut().unwrap().paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
            let item = n.appearance.items.iter_mut().find(|item| item.is_fill() == fill_effect).unwrap();
            item.effects_mut().push(vectorcraft_render::effects::new_effect(OFFSET, &json!({"offset": 3})).unwrap());
            Ok(())
        })
        .unwrap();
        apply(&mut s, art, OFFSET);
        let before = node(&s, art);
        let want = region(&node(&s, g));
        run(&mut s, "select.set", json!({"ids": [mask.0]}));
        let info = run(&mut s, "object.expand.info", json!({}));
        assert_eq!(info["object"], json!(true));
        assert_eq!(info["appearance"], json!(true));
        let result = run(&mut s, "object.expand", json!({"steps": 8}));
        let group = node(&s, g);
        assert_same_region("direct clipping paint", region(&first_clip(&group).unwrap()), want);
        assert_eq!(node(&s, art), before);
        let mut stroke = false;
        let mut gradient = false;
        let mut leaves = vec![];
        crate::cmd::pathops::leaves(&group, &mut leaves);
        for n in leaves.iter().filter(|n| n.id != art) {
            assert!(n.appearance.effects.is_empty());
            for item in &n.appearance.items {
                assert!(item.effects().is_empty());
                stroke |= !item.is_fill() && !item.paint().is_none();
                gradient |= matches!(item.paint(), Paint::Gradient(_));
            }
        }
        assert!(!stroke, "the separated stroke must be outlined");
        assert!(!gradient, "the separated gradient must be expanded");
        let ids = result["ids"].as_array().unwrap();
        assert!(!ids.contains(&json!(art.0)));
        let outer_stroke = group.children().unwrap().iter().find(|c| !c.clips()).unwrap();
        assert!(ids.contains(&json!(outer_stroke.id.0)), "the outlined stroke stays selected");
    }
}

fn gradient_paint(kind: vectorcraft_color::GradientKind) -> vectorcraft_color::Paint {
    use vectorcraft_color::{Gradient, GradientPaint, Paint};

    Paint::Gradient(Box::new(GradientPaint::new(Gradient { kind, ..Default::default() })))
}

/// A session with two selected stroked squares. The first has a gradient fill of `kind`.
fn gradient_and_solid(kind: vectorcraft_color::GradientKind) -> (Session, [NodeId; 2]) {
    let mut s = session();
    let ids = [square(&mut s), square(&mut s)];
    s.edit("Paint", |d, _| {
        d.node_mut(ids[0]).unwrap().appearance.fill_mut().unwrap().paint = gradient_paint(kind);
        Ok(())
    })
    .unwrap();
    run(&mut s, "select.set", json!({"ids": ids.map(|i| i.0)}));
    (s, ids)
}

/// How many times `f` counts the memory of an undo step.
fn step_costs(f: impl FnOnce()) -> usize {
    let before = crate::history::STEP_COSTS.get();
    f();
    crate::history::STEP_COSTS.get() - before
}

/// Expand outlines the strokes, expands the gradient and names its step in separate edits. The memory of the
/// step that they join is counted once, and is that of the whole step.
#[test]
fn expand_counts_the_memory_of_its_undo_step_once() {
    let (mut s, _) = gradient_and_solid(vectorcraft_color::GradientKind::Linear);
    let (before, steps) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let costs = step_costs(|| {
        run(&mut s, "object.expand", json!({"steps": 8}));
    });
    assert_eq!(costs, 1);
    let st = s.doc().unwrap();
    assert_eq!(st.history.undo.len(), steps + 1);
    let step = st.history.undo.last().unwrap();
    assert_eq!(step.label, "Expand");
    assert!(step.bytes > 0);
    assert_eq!(step.bytes, before.retained_bytes_each(&st.doc).0);
    let mut leaves = vec![];
    for root in &st.doc.layers {
        crate::cmd::pathops::leaves(root, &mut leaves);
    }
    assert!(leaves.len() > 4, "the gradient becomes several objects");
    assert!(leaves.iter().all(|l| l.appearance.stroke_paint().is_none()), "each stroke is outlined");

    // The next edit counts its own step again.
    let costs = step_costs(|| {
        s.edit("Rename", |d, _| {
            std::sync::Arc::make_mut(&mut d.layers[0]).name = Some("Art".into());
            Ok(())
        })
        .unwrap();
    });
    assert_eq!(costs, 1);
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().doc.layers, before.layers);
}

/// Patterns, gradients and a stroke with a gradient expand together in one undo step, whose memory is counted once.
#[test]
fn expand_of_mixed_paints_is_one_step_counted_once() {
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};

    // The fill of the first square is green, that of the second one magenta, and the stroke of the second one red.
    let gradient = |kind, from: Color, to: Color| {
        let stops = vec![GradientStop::new(0.0, from), GradientStop::new(1.0, to)];
        Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(kind, stops))))
    };
    let (mut s, ids) = gradient_and_solid(GradientKind::Radial);
    let tile = small_square(&mut s, 0.0);
    run(&mut s, "paint.setFill", json!({"color": "#ff00ff"}));
    s.edit("Paint", |d, _| {
        let tile = d.remove(tile).unwrap();
        d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![tile]));
        let green = gradient(GradientKind::Radial, Color::rgb8(0, 120, 0), Color::rgb8(0, 255, 0));
        d.node_mut(ids[0]).unwrap().appearance.fill_mut().unwrap().paint = green;
        let look = &mut d.node_mut(ids[1]).unwrap().appearance;
        look.fill_mut().unwrap().paint = Paint::Pattern { pattern: "Tile".into(), xf: Default::default() };
        look.stroke_mut().unwrap().paint = gradient(GradientKind::Linear, Color::rgb8(120, 0, 0), Color::rgb8(255, 0, 0));
        Ok(())
    })
    .unwrap();
    run(&mut s, "select.set", json!({"ids": ids.map(|i| i.0)}));
    let (before, steps) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let costs = step_costs(|| {
        run(&mut s, "object.expand", json!({"steps": 8}));
    });
    assert_eq!(costs, 1);
    let st = s.doc().unwrap();
    assert_eq!(st.history.undo.len(), steps + 1);
    assert_eq!(st.history.undo.last().unwrap().bytes, before.retained_bytes_each(&st.doc).0);
    let mut leaves = vec![];
    for root in &st.doc.layers {
        crate::cmd::pathops::leaves(root, &mut leaves);
    }
    let count = |is: fn([f32; 3]) -> bool| leaves.iter().filter_map(|l| l.appearance.fill_paint().color()).filter(|c| is(c.to_rgb())).count();
    let (green, red) = (count(|[r, g, b]| g > 2.0 * r.max(b)), count(|[r, g, b]| r > 2.0 * g.max(b)));
    assert!(green > 2 && red > 2, "{green} green objects and {red} red ones from the gradients");
    assert!(count(|[r, g, b]| r.min(b) > 2.0 * g) > 1, "the tiles of the pattern");
    let plain = |p: &Paint| !matches!(p, Paint::Gradient(_) | Paint::Pattern { .. });
    assert!(leaves.iter().all(|l| l.appearance.items.iter().all(|i| plain(i.paint()))));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().doc.layers, before.layers);
}

/// An Expand that fails after it outlined the strokes leaves the art, the undo and the redo steps as they were, also
/// with no room for another undo step, and the next edit counts the memory of its step.
#[test]
fn expand_that_fails_part_way_keeps_the_history() {
    let (mut s, ids) = gradient_and_solid(vectorcraft_color::GradientKind::Contour);
    run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "select.set", json!({"ids": ids.map(|i| i.0)}));
    let steps = |s: &Session| {
        let h = &s.doc().unwrap().history;
        let of = |steps: &[crate::history::HistoryEntry]| steps.iter().map(|e| (e.label.clone(), e.bytes)).collect::<Vec<_>>();
        (of(&h.undo), of(&h.redo), h.limit, h.byte_budget)
    };
    let undo = s.doc().unwrap().history.undo.len();
    assert!(undo > 0);
    s.docs[0].history.limit = undo;
    let (art, before) = (s.doc().unwrap().doc.clone(), steps(&s));
    assert_eq!(before.1.len(), 1);

    assert!(s.execute("object.expand", &json!({})).is_err());

    assert_eq!(s.doc().unwrap().doc.layers, art.layers);
    assert_eq!(steps(&s), before);
    let costs = step_costs(|| {
        run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}));
    });
    assert!(costs > 0);
    assert!(s.doc().unwrap().history.undo.last().unwrap().bytes > 0);
}
