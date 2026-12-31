//! Align panel menu › Align to Glyph Bounds (#4231): with Point Text or Area Text on, Align and
//! Distribute measure that kind of type by the ink of its glyphs instead of its em box or frame.

use std::sync::Arc;

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeId, NodeKind};

use crate::*;

include!("support/glyphbounds.rs");

#[test]
fn optical_center_skips_glyphs_without_paint() {
    use vectorcraft_color::{Color, Freeform, FreeformPoint, Gradient, GradientKind, GradientPaint, Paint};

    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    let letter = id(run(&mut s, "text.create", json!({"x": 100, "y": 300, "size": 120, "text": "L"})));
    let text = id(run(&mut s, "text.create", json!({"x": 100, "y": 300, "size": 120, "text": "L"})));
    let node = node_mut(&mut s, text);
    let NodeKind::Text(t) = &mut node.kind else { panic!("expected text") };
    let mut unpainted = t.runs[0].clone();
    unpainted.text = "WWW".into();
    let mut fill = GradientPaint::new(Gradient::new(GradientKind::Freeform, Gradient::default().stops));
    // Placed freeform gradients use their points' opacity, independently of the stored stops.
    let point = FreeformPoint { opacity: 0.0, ..FreeformPoint::new(craft_geom::Point::new(100.0, 300.0), Color::BLACK) };
    fill.freeform = Some(Freeform { points: vec![point], ..Freeform::default() });
    unpainted.style.fill = Paint::Gradient(Box::new(fill));
    unpainted.style.stroke = Paint::None;
    t.runs.push(unpainted);
    crate::cmd::typecmd::refresh_bounds(t);
    let left_before = em(&s, text).x0;
    let letter_before = em(&s, letter).x0;
    for object in [letter, text] {
        run(&mut s, "select.set", json!({"ids": [object.0]}));
        run(&mut s, "object.align", json!({"horizontal": "center", "to": "artboard"}));
    }
    let text_move = em(&s, text).x0 - left_before;
    let letter_move = em(&s, letter).x0 - letter_before;
    assert!(close(text_move, letter_move), "{text_move} vs {letter_move}");

    run(&mut s, "paint.setFill", json!({"none": true}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "object.align", json!({"horizontal": "center", "to": "artboard"}));
    assert!(close(em(&s, text).center().x, 300.0));

    let whole = id(run(&mut s, "text.create", json!({"x": 100, "y": 300, "size": 120, "text": "LWWW", "color": "#000000"})));
    run(&mut s, "object.align", json!({"horizontal": "center", "to": "artboard"}));
    run(&mut s, "select.set", json!({"ids": [text.0]}));
    node_mut(&mut s, text).appearance.set_fill(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK));
    run(&mut s, "object.align", json!({"horizontal": "center", "to": "artboard"}));
    assert!(close(em(&s, text).x0, em(&s, whole).x0));
}

#[test]
fn optical_center_uses_alignment_bounds_for_text_with_inline_graphics() {
    use craft_geom::shapes;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::text::{InlineArt, TextRun};
    use vectorcraft_doc::{Appearance, Symbol};

    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let rect = shapes::rectangle(Rect::new(0.0, 0.0, 120.0, 60.0));
    let art = Node::path(doc.alloc_id(), rect, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    doc.symbols.push(Symbol { name: "Inline block".into(), art: Arc::new(art), dynamic: false });
    let align = json!({"horizontal": "center", "vertical": "center", "to": "artboard"});
    for (inline_only, painted) in [(true, true), (false, true), (true, false), (false, false)] {
        let text = id(run(&mut s, "text.create", json!({"x": 100, "y": 300, "size": 120, "text": "A", "color": "#000000"})));
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let NodeKind::Text(t) = &doc.node(text).unwrap().kind else { panic!("expected text") };
        let mut t = t.as_ref().clone();
        let mut inline = TextRun::inline(InlineArt::new("Inline block"), t.runs[0].style.clone());
        if !painted {
            // The inline graphic draws with its own paint.
            (inline.style.fill, inline.style.stroke) = (Paint::None, Paint::None);
        }
        if inline_only {
            t.runs.clear();
        }
        t.runs.push(inline);
        let mut t = doc.inline_resolved(&t).into_owned();
        crate::cmd::typecmd::refresh_bounds(&mut t);
        doc.node_mut(text).unwrap().kind = NodeKind::Text(Box::new(t));

        s.prefs.align_optical_centers = false;
        run(&mut s, "object.align", align.clone());
        let expected = em(&s, text).center();
        run(&mut s, "edit.undo", json!({}));
        s.prefs.align_optical_centers = true;
        run(&mut s, "object.align", align.clone());
        let center = em(&s, text).center();
        assert!(center.distance(expected) < 1e-6, "inline_only={inline_only} painted={painted}: {center:?} vs {expected:?}");
    }
}
