//! `text.setStyle {justify, keepPosition}`: point type keeps its longest line where it is.

use craft_geom::{Affine, Point};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::{Justify, NodeId, NodeKind, TextObject};

use crate::{EngineError, Session};

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s
}

fn create(s: &mut Session, p: Value) -> NodeId {
    NodeId(s.execute("text.create", &p).unwrap()["id"].as_u64().unwrap())
}

fn obj(s: &Session, id: NodeId) -> TextObject {
    match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        k => panic!("not text: {k:?}"),
    }
}

/// Change the type object `id` without an undo step.
fn change(s: &mut Session, id: NodeId, f: impl FnOnce(&mut TextObject)) {
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { panic!("not text") };
    f(t);
    crate::cmd::typecmd::refresh_bounds(t);
}

/// Where line `line` of `id` starts on the page.
fn line_start(s: &Session, id: NodeId, line: usize) -> Point {
    let t = obj(s, id);
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    t.xf * lay.line_xf * Point::new(lay.lines[line].x0, lay.lines[line].baseline)
}

fn near(a: Point, b: Point) -> bool {
    (a - b).hypot() < 1e-6
}

fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

fn align(s: &mut Session, id: NodeId, justify: &str, keep: bool) {
    s.execute("text.setStyle", &json!({"id": id.0, "justify": justify, "keepPosition": keep})).unwrap();
}

/// Each alignment leaves one line where it is with `keepPosition`, and the anchor where it is
/// without it. Each is one undo step, which restores the alignment and the position together.
#[test]
fn keep_position_holds_the_text_and_without_it_the_anchor_stays() {
    let mut s = session();
    let id = create(&mut s, json!({"x": 100, "y": 60, "text": "Stay put", "size": 20, "justify": "left"}));
    let start = line_start(&s, id, 0);
    for justify in ["center", "right", "left"] {
        let before = obj(&s, id);
        let steps = undo_steps(&s);
        align(&mut s, id, justify, true);
        assert!(near(line_start(&s, id, 0), start), "{justify}");
        let after = obj(&s, id);
        assert_ne!(after.para.justify, before.para.justify);
        assert_eq!(undo_steps(&s), steps + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(obj(&s, id), before);
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(obj(&s, id), after);
    }
    let anchor = obj(&s, id).xf;
    s.execute("text.setStyle", &json!({"id": id.0, "justify": "center"})).unwrap();
    assert_eq!(obj(&s, id).xf, anchor);
    assert!(line_start(&s, id, 0).x < start.x - 1.0, "the text moves about its anchor");
}

/// Strong negative tracking makes lines end before they start; the start of the one that runs farthest stays in place.
#[test]
fn negative_width_line_stays_in_place() {
    let mut s = session();
    let id = create(&mut s, json!({"x": 100, "y": 60, "text": "illill\nil", "size": 20, "justify": "left"}));
    s.execute("text.setStyle", &json!({"id": id.0, "tracking": -1000})).unwrap();
    let t = obj(&s, id);
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    let [long, short] = [0, 1].map(|i| lay.lines[i].x1 - lay.lines[i].x0);
    assert!(long < short && short < 0.0, "tracking makes the widths negative");
    let start = line_start(&s, id, 0);
    for (justify, set) in [("center", Justify::Center), ("right", Justify::Right)] {
        let before = obj(&s, id).xf;
        align(&mut s, id, justify, true);
        let after = obj(&s, id);
        assert_eq!(after.para.justify, set);
        assert_ne!(after.xf, before, "{justify}");
        assert!(near(line_start(&s, id, 0), start), "{justify}");
    }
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

/// Aligning some of the paragraphs keeps the longest line of them all: the object moves when that
/// line is in one of them, and stays when it is not.
#[test]
fn some_paragraphs_keep_the_longest_line_of_the_whole_object() {
    let mut s = session();
    let id = create(&mut s, json!({"x": 60, "y": 60, "text": "Short\nThe longest line", "size": 12, "justify": "left"}));
    let (short, long, xf) = (line_start(&s, id, 0), line_start(&s, id, 1), obj(&s, id).xf);
    s.execute("text.setStyle", &json!({"id": id.0, "start": 1, "end": 1, "justify": "center", "keepPosition": true})).unwrap();
    assert_eq!(obj(&s, id).xf, xf);
    assert!(near(line_start(&s, id, 1), long) && line_start(&s, id, 0).x < short.x - 1.0);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("text.setStyle", &json!({"id": id.0, "start": 8, "end": 8, "justify": "center", "keepPosition": true})).unwrap();
    let t = obj(&s, id);
    assert_eq!((t.para_at(0).justify, t.para_at(1).justify), (Justify::Left, Justify::Center));
    assert!(near(line_start(&s, id, 1), long) && line_start(&s, id, 0).x > short.x + 1.0);
}

/// Of lines that are equally long, the last one stays where it is.
#[test]
fn the_last_of_equally_long_lines_stays() {
    let mut s = session();
    let id = create(&mut s, json!({"x": 100, "y": 60, "text": "Same\nSame", "size": 12, "justify": "left"}));
    let (first, last) = (line_start(&s, id, 0), line_start(&s, id, 1));
    for paragraph in [1, 6] {
        s.execute("text.setStyle", &json!({"id": id.0, "start": paragraph, "end": paragraph, "justify": "center", "keepPosition": true})).unwrap();
        assert!(near(line_start(&s, id, 1), last));
        assert_eq!(near(line_start(&s, id, 0), first), paragraph == 6, "both lines are centered at the end");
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

/// Another attribute in the same call changes the type about its anchor, and the alignment then keeps the line that
/// gives: one call does what two do.
#[test]
fn a_size_in_the_same_call_is_set_before_the_alignment() {
    let make = |calls: &[Value]| {
        let mut s = session();
        let id = create(&mut s, json!({"x": 150, "y": 60, "text": "Grow", "size": 12, "justify": "right"}));
        for p in calls {
            s.execute("text.setStyle", p).unwrap();
        }
        (line_start(&s, id, 0), obj(&s, id))
    };
    let was = make(&[]).0;
    let one = make(&[json!({"size": 24, "justify": "left", "keepPosition": true})]);
    let two = make(&[json!({"size": 24}), json!({"justify": "left", "keepPosition": true})]);
    assert_eq!(one, two);
    assert!(one.0.x < was.x - 1.0, "the larger type grows from its right edge");
}

/// Of point type, area type and type on a path aligned together, only the point type moves.
#[test]
fn only_point_type_of_a_mixed_selection_moves() {
    let mut s = session();
    let point = create(&mut s, json!({"x": 20, "y": 30, "text": "Point", "size": 12, "justify": "left"}));
    let area = create(&mut s, json!({"x": 20, "y": 60, "text": "Area", "size": 12, "justify": "left", "area": {"width": 100, "height": 40}}));
    let path = s.execute("path.create", &json!({"d": "M20 150 L180 150"})).unwrap()["id"].clone();
    let on_path = s.execute("text.createInPath", &json!({"path": path, "mode": "onPath", "text": "Path", "size": 12, "justify": "left"})).unwrap();
    let on_path = NodeId(on_path["id"].as_u64().unwrap());
    let (start, inside) = (line_start(&s, point, 0), line_start(&s, area, 0));
    let before = [obj(&s, area).xf, obj(&s, on_path).xf];
    let steps = undo_steps(&s);
    s.execute("text.setStyle", &json!({"ids": [point.0, area.0, on_path.0], "justify": "right", "keepPosition": true})).unwrap();
    assert_eq!(undo_steps(&s), steps + 1);
    assert!(near(line_start(&s, point, 0), start));
    assert_eq!([obj(&s, area).xf, obj(&s, on_path).xf], before);
    assert!(line_start(&s, area, 0).x > inside.x + 1.0, "area type aligns in its frame");
    for id in [point, area, on_path] {
        assert_eq!(obj(&s, id).para.justify, Justify::Right);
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

/// Keep Point Type in Place When Changing Alignment: `prefs.set` turns it on in the saved preferences, and saved
/// preferences without it open with it off.
#[test]
fn saved_preferences_without_the_setting_open_with_it_off() {
    let mut s = Session::new();
    s.execute("prefs.set", &json!({"key": "keepPointTypeInPlace", "value": true})).unwrap();
    let mut saved = s.prefs.to_json();
    let opened = |v: &Value| serde_json::from_value::<crate::Prefs>(v.clone()).unwrap().keep_point_type_in_place;
    assert!(opened(&saved));
    saved.as_object_mut().unwrap().remove("keepPointTypeInPlace");
    assert!(!opened(&saved));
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
