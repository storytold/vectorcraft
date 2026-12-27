//! `text.setStyle {justify, keepPosition}`: point type keeps its longest line where it is.

use craft_geom::{Affine, Point};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::{Justify, NodeId, NodeKind, TextObject};

use crate::{EngineError, Session};

include!("../../../tests/support/cmd/typecmd/realign/tests.rs");

/// Change the type object `id` without an undo step.
fn change(s: &mut Session, id: NodeId, f: impl FnOnce(&mut TextObject)) {
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { panic!("not text") };
    f(t);
    crate::cmd::typecmd::refresh_bounds(t);
}

/// The move follows the type's own axes, its writing direction and its paragraphs' direction.
#[test]
fn turned_vertical_and_right_to_left_type_stays_in_place() {
    let turned = Affine::translate((80.0, 90.0)) * Affine::rotate(0.6) * Affine::scale_non_uniform(1.5, -0.7);
    for (text, vertical, xf) in [("Turned", false, turned), ("Down", true, turned), ("שלום", false, Affine::translate((90.0, 90.0)))] {
        let mut s = session();
        let id = create(&mut s, json!({"x": 100, "y": 60, "text": text, "size": 20, "vertical": vertical}));
        change(&mut s, id, |t| t.xf = xf);
        let start = line_start(&s, id, 0);
        // A justified alignment aligns point type to its side.
        for (justify, set) in [("center", Justify::Center), ("justifyRight", Justify::JustifyRight), ("left", Justify::Left), ("auto", Justify::Auto)]
        {
            align(&mut s, id, justify, true);
            assert_eq!(obj(&s, id).para.justify, set);
            assert!(near(line_start(&s, id, 0), start), "{text} {justify}");
        }
    }
}

/// Each paragraph's pinned gradient keeps its offset from its own line when either paragraph
/// is aligned, including when the shorter paragraph moves without moving the object's anchor.
#[test]
fn paragraph_runs_keep_their_gradients_on_their_own_lines() {
    for start in [6, 0] {
        let mut s = session();
        let text = "Short\nThe longest line";
        let id = create(&mut s, json!({"x": 60, "y": 60, "text": text, "size": 12, "justify": "left"}));
        s.execute("text.setRangeStyle", &json!({"id": id.0, "start": 6, "end": text.len(), "size": 14})).unwrap();
        change(&mut s, id, |t| {
            for run in &mut t.runs {
                let stops = vec![GradientStop::new(0.0, Color::WHITE), GradientStop::new(1.0, Color::BLACK)];
                let mut gradient = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
                gradient.pin(craft_geom::Rect::new(0.0, -10.0, 70.0, 0.0));
                run.style.fill = Paint::Gradient(Box::new(gradient));
                run.style.stroke = run.style.fill.clone();
            }
        });
        // Of the fill and the stroke of each run, which is one line.
        let offsets = |s: &Session| {
            let t = obj(s, id);
            assert_eq!(t.runs.len(), 2);
            let mut out = vec![];
            for (line, run) in t.runs.iter().enumerate() {
                for paint in [&run.style.fill, &run.style.stroke] {
                    let Paint::Gradient(g) = paint else { panic!("gradient") };
                    out.push(t.xf * g.geom.unwrap().start - line_start(s, id, line));
                }
            }
            out
        };
        let before = offsets(&s);
        s.execute("text.setStyle", &json!({"id": id.0, "start": start, "end": start, "justify": "center", "keepPosition": true})).unwrap();
        for (before, after) in before.into_iter().zip(offsets(&s)) {
            assert!((after - before).hypot() < 1e-6, "paragraph at {start}");
        }
    }
}

/// The alignment the type already has is no undo step, and `keepPosition` is a switch. Empty type
/// takes the alignment where it is.
#[test]
fn the_same_alignment_a_bad_switch_and_empty_type() {
    let mut s = session();
    let id = create(&mut s, json!({"x": 100, "y": 60, "text": "Same", "justify": "center"}));
    let steps = undo_steps(&s);
    align(&mut s, id, "center", true);
    assert_eq!(undo_steps(&s), steps);
    let r = s.execute("text.setStyle", &json!({"id": id.0, "justify": "left", "keepPosition": "yes"}));
    assert!(matches!(r, Err(EngineError::BadParams { .. })), "{r:?}");
    assert_eq!(undo_steps(&s), steps);
    change(&mut s, id, |t| t.runs[0].text.clear());
    let xf = obj(&s, id).xf;
    align(&mut s, id, "right", true);
    assert_eq!((obj(&s, id).xf, obj(&s, id).para.justify), (xf, Justify::Right));
}

/// The page, drawn at four pixels a point.
fn render(s: &Session) -> vectorcraft_render::Rendered {
    vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 800, 800, Affine::scale(4.0), &Default::default())
}

/// Characters painted with a placed gradient or a pattern look the same after the change.
#[test]
fn gradients_and_patterns_of_the_characters_stay_with_them() {
    let mut s = session();
    let dot = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 6, "height": 6})).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"ids": [dot], "color": "#ff0000"})).unwrap();
    s.execute("select.set", &json!({"ids": [dot]})).unwrap();
    s.execute("object.pattern.make", &json!({"name": "Dots", "width": 12, "height": 12})).unwrap();
    s.execute("object.pattern.done", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [dot]})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    let id = create(&mut s, json!({"x": 20, "y": 120, "text": "MMM", "size": 60, "justify": "left"}));
    let stops = vec![GradientStop::new(0.0, Color::WHITE), GradientStop::new(1.0, Color::BLACK)];
    let mut gradient = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    gradient.pin(craft_geom::Rect::new(0.0, -40.0, 70.0, 0.0));
    // Colors that only the paint itself draws: both ends of the gradient, and the pattern's dots.
    type Shown = &'static [fn(&[u8]) -> bool];
    let ends: Shown = &[|p| p[3] == 255 && p[0] > 200, |p| p[3] == 255 && p[0] < 50];
    let dots: Shown = &[|p| p[3] == 255 && p[0] > 200 && p[1] < 50];
    for (paint, shown) in [(Paint::Gradient(Box::new(gradient)), ends), (vectorcraft_doc::pattern::pattern_paint("Dots"), dots)] {
        align(&mut s, id, "left", true);
        change(&mut s, id, |t| t.runs[0].style.fill = paint);
        let was = render(&s);
        assert!(shown.iter().all(|color| was.pixels.as_chunks::<4>().0.iter().any(|p| color(p))), "the paint is drawn");
        align(&mut s, id, "center", true);
        let now = render(&s);
        let far = was.pixels.iter().zip(&now.pixels).filter(|(a, b)| a.abs_diff(**b) > 24).count();
        assert!(far * 10_000 < was.pixels.len(), "{far} of {} values differ", was.pixels.len());
    }
}
